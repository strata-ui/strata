//! Embedded mode (spec 19): windows that show on a surface of a host (`host_surface`), the
//! commands the host reports with (`HOST_RESIZE`, `HOST_VISIBILITY`, `HOST_FOCUS`) and the
//! events that hand things back to it (`FOCUS_EXIT`, `KEY_UNHANDLED`, `CURSOR_CHANGED`,
//! `IME_CARET_RECT`, `REDRAW_REQUESTED`).

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::Event;
use crate::nodes::IdMap;
use crate::parser::Record;
use crate::platform::{PlatformEvent, WindowOp, WindowRequest};
use crate::schema::enums::{focus_exit_direction, focus_reason, host_focus};
use crate::schema::{NodeId, NodeType, PropertyId, StateMask, event_type, prop};
use crate::style::Value;

/// `input_mode` of a `SurfaceHandle` (spec 04.4): the host forwards the input.
const FORWARDED: u32 = 0;

/// The host surface a window shows on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Surface {
    /// `SurfaceKind`.
    pub(super) kind: u32,
    /// 0 forwarded, 1 direct.
    pub(super) input_mode: u32,
    /// The handle words (`HWND`, `NSView*`, X11 `Window`, ...).
    pub(super) handles: [u64; 2],
}

/// Embedding state of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct Embedding {
    /// The surfaces of embedded windows, from their first show.
    pub(super) surfaces: IdMap<u32, Surface>,
    /// The caret rectangle last reported per window (`IME_CARET_RECT`).
    carets: IdMap<u32, [u32; 4]>,
}

impl Kernel {
    /// The surface a window shows on, if it is embedded.
    pub(super) fn surface(&self, window: u32) -> Option<Surface> {
        self.embedding.surfaces.get(&window).copied()
    }

    /// Whether the host forwards the input of a window (spec 19.2).
    pub(super) fn forwarded(&self, window: u32) -> bool {
        self.surface(window)
            .is_some_and(|s| s.input_mode == FORWARDED)
    }

    /// At the first show: a window with `host_surface` connects to that surface instead of a
    /// window of its own (spec 19.1).
    pub(super) fn connect_surface(&mut self, window: u32) {
        let Some(slot) = self.nodes.slot(NodeId(window)) else {
            return;
        };
        // a window without a surface is no embedded one, whatever came before
        if self.embedding.surfaces.remove(&window).is_some() {
            self.ops.push(WindowOp::Detach(window));
        }
        let Some(Value::Data(d)) =
            self.store
                .own(slot, PropertyId(prop::HOST_SURFACE), StateMask::BASE)
        else {
            return;
        };
        // SET_DATA checked the 24 bytes of a SurfaceHandle (spec 04.4)
        let word = |at: usize| {
            d.get(at..at + 4)
                .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let long = |at: usize| u64::from(word(at)) | (u64::from(word(at + 4)) << 32);
        if d.len() == 24 {
            let surface = Surface {
                kind: word(0),
                input_mode: word(4),
                handles: [long(8), long(16)],
            };
            self.embedding.surfaces.insert(window, surface);
            // spec 17: kinds this core does not draw on yet stay data only, and say so; a
            // headless context draws on no surface anyway (tests)
            let platform = self.info.platform;
            let drawn = surface.kind == crate::schema::enums::surface_kind::WIN32_HWND
                && platform == crate::schema::enums::platform::WINDOWS;
            if !drawn && platform != crate::schema::enums::platform::HEADLESS {
                self.instance_diag(
                    D::UnsupportedOnPlatform,
                    window,
                    format!(
                        "node {window}: this core does not draw on host surfaces of kind {} \
                         here yet; the window stays data only",
                        surface.kind
                    ),
                );
            }
            // spec 19.4: the platform draws the window's frames on that surface
            self.ops.push(WindowOp::Attach(
                window,
                surface.kind,
                surface.handles[0],
                surface.handles[1],
            ));
        }
    }

    /// `HOST_*` commands need a window on a host surface, or a headless one (spec 06.11).
    fn embedded_window(&self, r: Record, what: &str) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        let hosted = self.surface(r.node).is_some()
            || self.info.platform == crate::schema::enums::platform::HEADLESS;
        if self.nodes.node_type(slot) == Some(NodeType::Window) && hosted {
            Ok(())
        } else {
            Err(diag(
                D::WrongNodeType,
                r.node,
                format!(
                    "node {}: {what} needs an embedded or headless window",
                    r.node
                ),
            ))
        }
    }

    /// `HOST_RESIZE` (spec 19.1): size and scale of the surface, as a platform would report
    /// them.
    pub(super) fn host_resize(&mut self, r: Record) -> Result<(), Diagnostic> {
        self.embedded_window(r, "HOST_RESIZE")?;
        let (w, h, scale) = (r.v_f32(0), r.v_f32(1), r.v_f32(2));
        // NaN is in no range
        let valid = |v: f32| (0.0..=1.0e6).contains(&v);
        if !valid(w) || !valid(h) || !(f32::MIN_POSITIVE..=16.0).contains(&scale) {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("node {}: HOST_RESIZE {w} x {h} at scale {scale}", r.node),
            ));
        }
        self.platform_event(PlatformEvent::Resized(r.node, [w, h], scale));
        Ok(())
    }

    /// `HOST_VISIBILITY` (spec 19.1): hidden surfaces are not rendered.
    pub(super) fn host_visibility(&mut self, r: Record) -> Result<(), Diagnostic> {
        self.embedded_window(r, "HOST_VISIBILITY")?;
        self.platform_event(PlatformEvent::OcclusionChanged(r.node, r.a != 0));
        Ok(())
    }

    /// `HOST_FOCUS` (spec 19.3): the host hands focus in or takes it away.
    pub(super) fn host_focus(&mut self, r: Record) -> Result<(), Diagnostic> {
        self.embedded_window(r, "HOST_FOCUS")?;
        let window = r.node;
        match r.a {
            // like a deactivated window: the focus is kept for enter_restore (spec 13.3)
            host_focus::LEAVE => self.window_activated(window, false),
            host_focus::ENTER_FIRST | host_focus::ENTER_LAST => {
                self.focus_window_only(window);
                let back = r.a == host_focus::ENTER_LAST;
                if let Some(node) = self.next_stop(window, None, back) {
                    self.set_focus(window, node, focus_reason::KEYBOARD, true);
                }
            }
            host_focus::ENTER_RESTORE => self.window_activated(window, true),
            other => {
                return Err(diag(
                    D::InvalidValue,
                    r.node,
                    format!("node {}: unknown HostFocus {other}", r.node),
                ));
            }
        }
        Ok(())
    }

    /// Tab left the end of an embedded surface's order (spec 19.3): the surface gives up
    /// focus and sends `FOCUS_EXIT`.
    pub(super) fn focus_exit(&mut self, window: u32, back: bool) {
        // the surface gives focus up first; then the host moves it on
        self.blur_window(window, true);
        let mut e = Event::new(event_type::FOCUS_EXIT);
        e.node = window;
        e.node_bound = true;
        e.a = if back {
            focus_exit_direction::PREVIOUS
        } else {
            focus_exit_direction::NEXT
        };
        self.events.push(e);
    }

    /// A key nobody took in a forwarded surface goes back to the host (spec 19.2).
    pub(super) fn key_unhandled(&mut self, window: u32, logical: u32, mods: u32, codes: [u32; 2]) {
        let mut e = Event::new(event_type::KEY_UNHANDLED);
        e.node = window;
        e.node_bound = true;
        e.a = logical;
        e.b = mods;
        e.v = [codes[0], codes[1], 0, 0];
        self.events.push(e);
    }

    /// The mouse cursor of a forwarded surface goes to the host (spec 19.2): `a` the `Cursor`
    /// (the fallback while a `cursor_image` shows), `b` the `cursor_image` resource or 0.
    pub(super) fn cursor_changed(&mut self, window: u32, cursor: u32, image: u32) {
        let mut e = Event::new(event_type::CURSOR_CHANGED);
        e.node = window;
        e.node_bound = true;
        e.a = cursor;
        e.b = image;
        self.events.push(e);
    }

    /// The caret of the focused input for the IME (spec 12.7, 19.2): a forwarded surface gets
    /// `IME_CARET_RECT`, a native window allows the IME and places its candidate window.
    pub(super) fn report_ime_carets(&mut self) {
        let windows: Vec<u32> = self
            .windows
            .iter()
            .filter(|(_, m)| m.open)
            .map(|(id, _)| *id)
            .collect();
        for window in windows {
            let embedded = self.surface(window).is_some();
            // direct input reads its IME itself
            if embedded && !self.forwarded(window) {
                continue;
            }
            let rect = self
                .focused_node(window)
                .and_then(|node| self.caret_rect(node));
            let Some(rect) = rect else {
                if self.embedding.carets.remove(&window).is_some() && !embedded {
                    self.ops
                        .push(WindowOp::Request(window, WindowRequest::ImeAllowed(false)));
                }
                continue;
            };
            let bits = rect.map(f32::to_bits);
            let first = !self.embedding.carets.contains_key(&window);
            if self.embedding.carets.get(&window) == Some(&bits) {
                continue;
            }
            self.embedding.carets.insert(window, bits);
            if embedded {
                let mut e = Event::new(event_type::IME_CARET_RECT);
                e.node = window;
                e.node_bound = true;
                e.v = bits;
                self.events.push(e);
            } else {
                if first {
                    self.ops
                        .push(WindowOp::Request(window, WindowRequest::ImeAllowed(true)));
                }
                // a password input limits the IME (the area moves with every new input)
                let password = self
                    .focused_node(window)
                    .is_some_and(|n| self.is_password(n));
                self.ops.push(WindowOp::Request(
                    window,
                    WindowRequest::ImePassword(password),
                ));
                self.ops
                    .push(WindowOp::Request(window, WindowRequest::ImeArea(rect)));
            }
        }
    }

    /// `REDRAW_REQUESTED` for every shown embedded window while something keeps moving
    /// (spec 19.1 step 4): the host calls `strata_frame` again at its next display refresh.
    pub fn request_redraws(&mut self) {
        let mut windows: Vec<u32> = self
            .embedding
            .surfaces
            .keys()
            .copied()
            .filter(|&w| self.is_shown(w))
            .collect();
        windows.sort_unstable();
        for window in windows {
            let mut e = Event::new(event_type::REDRAW_REQUESTED);
            e.node = window;
            e.node_bound = true;
            self.events.push(e);
        }
    }

    /// A closed window reports its caret again when it opens.
    pub(super) fn embed_closed(&mut self, id: u32) {
        self.embedding.carets.remove(&id);
    }

    /// Forgets a destroyed window's surface (spec 19.1 step 5).
    pub(super) fn embed_removed(&mut self, id: u32) {
        if self.embedding.surfaces.remove(&id).is_some() {
            self.ops.push(WindowOp::Detach(id));
        }
        self.embedding.carets.remove(&id);
    }
}
