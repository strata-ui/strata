//! Windows in the kernel (spec 16.1, 06.6): the window model per `window` node, turning window
//! properties and `WINDOW_ACTION` into platform operations and platform reports into events.

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::Event;
use crate::nodes::{Destroyed, IdMap, Slot};
use crate::parser::Record;
use crate::platform::{PlatformEvent, WindowOp, WindowRequest, WindowSpec, field};
use crate::schema::enums::window_action as action;
use crate::schema::{DefaultValue, NodeId, NodeType, PropertyInfo, event_type, prop};
use crate::style::{Resolved, Value};

/// Window state the kernel tracks beyond its properties.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about one native window"
)]
pub(super) struct WindowModel {
    /// The native window exists (after the first show, until close).
    pub(super) open: bool,
    /// Shown or hidden while open.
    pub(super) visible: bool,
    /// The platform was told that a window modal for this one blocks it (spec 16.6).
    pub(super) blocked: bool,
    /// The `modal_for` the native window was created with: on Windows it belongs to that
    /// window and goes with it (spec 16.6).
    pub(super) native_owner: Option<u32>,
    /// [`field`] bits of the properties changed since the last sync.
    pub(super) changed: u32,
    /// Covered or minimized: not drawn (spec 10.3).
    occluded: bool,
    /// The state the platform reported last (enum `WindowState`); `None` before a report.
    pub(super) state: Option<u32>,
    /// `titlebar` and `caption_buttons system` when the native window was created; macOS
    /// keeps that style for the window's life.
    pub(super) created_titlebar: Option<(u32, bool)>,
    /// Position and content size the platform reported last while the window was in its
    /// normal state (spec 09.3 `window_geometry`).
    pub(super) position: Option<[f32; 2]>,
    pub(super) size: Option<[f32; 2]>,
    /// The display of the normal geometry above: the one the platform reported the window
    /// on while it was normal; `None` before a report or when the platform does not know it.
    pub(super) display: Option<u32>,
    /// The display the platform reported the window on last, in any state.
    pub(super) on_display: Option<u32>,
    /// A geometry `WINDOW_RESTORE_GEOMETRY` set, for the next sync, with the [`field`] bits
    /// of it that no later property change replaced.
    pub(super) restore: Option<(super::displays::Geometry, u32)>,
}

/// `spec` with a restored geometry in place of the properties (spec 06).
fn restored(mut spec: WindowSpec, restore: Option<(super::displays::Geometry, u32)>) -> WindowSpec {
    if let Some((g, fields)) = restore {
        if fields & field::POSITION != 0 {
            spec.position = g.position;
            spec.position_scale = g.target_scale;
        }
        if fields & field::SIZE != 0 {
            spec.size = g.size;
        }
        if fields & field::STATE != 0 {
            spec.state = g.state;
        }
    }
    spec
}

/// The [`field`] bits in which two specs differ; lengths compare bit for bit (NaN = NaN).
fn changed_fields(a: &WindowSpec, b: &WindowSpec) -> u32 {
    let v = |x: [f32; 2]| x.map(f32::to_bits);
    [
        (a.title != b.title, field::TITLE),
        (v(a.size) != v(b.size), field::SIZE),
        (v(a.min_size) != v(b.min_size), field::MIN_SIZE),
        (v(a.max_size) != v(b.max_size), field::MAX_SIZE),
        (v(a.position) != v(b.position), field::POSITION),
        (a.resizable != b.resizable, field::RESIZABLE),
        (a.always_on_top != b.always_on_top, field::ALWAYS_ON_TOP),
        (a.kind != b.kind, field::KIND),
        (a.theme != b.theme, field::THEME),
        (a.state != b.state, field::STATE),
        (a.transparent != b.transparent, field::TRANSPARENT),
        (
            a.titlebar != b.titlebar || a.caption_system != b.caption_system,
            field::TITLEBAR,
        ),
    ]
    .into_iter()
    .filter(|(differs, _)| *differs)
    .fold(0, |acc, (_, bit)| acc | bit)
}

/// The [`field`] bit a window property feeds; `None` for properties the platform ignores.
fn field_of(prop_id: u16) -> Option<u32> {
    Some(match prop_id {
        prop::TITLE => field::TITLE,
        prop::WINDOW_SIZE => field::SIZE,
        prop::WINDOW_MIN_SIZE => field::MIN_SIZE,
        prop::WINDOW_MAX_SIZE => field::MAX_SIZE,
        prop::WINDOW_POSITION => field::POSITION,
        prop::RESIZABLE => field::RESIZABLE,
        prop::ALWAYS_ON_TOP => field::ALWAYS_ON_TOP,
        prop::WINDOW_KIND => field::KIND,
        prop::WINDOW_THEME => field::THEME,
        prop::WINDOW_STATE => field::STATE,
        prop::TRANSPARENT => field::TRANSPARENT,
        prop::TITLEBAR | prop::CAPTION_BUTTONS => field::TITLEBAR,
        _ => return None,
    })
}

impl Kernel {
    /// Records that the app set property `prop_id` of a window. Setting the current value
    /// again counts too: it re-applies a size or state the user changed.
    pub(super) fn touch(&mut self, slot: Slot, prop_id: u16) {
        if let Some(bit) = field_of(prop_id) {
            self.mark(slot, bit);
        }
    }

    fn mark(&mut self, slot: Slot, bits: u32) {
        if self.nodes.node_type(slot) == Some(NodeType::Window)
            && let Some(model) = self.windows.get_mut(&self.nodes.id(slot).0)
        {
            model.changed |= bits;
            // a property set after WINDOW_RESTORE_GEOMETRY wins (spec 03.6: record order)
            if let Some((_, fields)) = &mut model.restore {
                *fields &= !bits;
            }
        }
    }

    /// The spec of a window node from its properties, for [`Kernel::touch_changed`].
    pub(super) fn window_spec(&self, slot: Slot) -> Option<WindowSpec> {
        (self.nodes.node_type(slot) == Some(NodeType::Window)).then(|| self.spec(slot, false))
    }

    /// Marks the fields whose effective value differs from `before`.
    pub(super) fn touch_changed(&mut self, slot: Slot, before: Option<&WindowSpec>) {
        if let Some(before) = before {
            let bits = changed_fields(before, &self.spec(slot, false));
            self.mark(slot, bits);
        }
    }

    /// spec 06.1: destroying a window closes it and still reports `WINDOW_CLOSED`.
    pub(super) fn forget_window(&mut self, d: &Destroyed) {
        if d.node_type != NodeType::Window {
            return;
        }
        self.debug_window_closed(d.id.0);
        // a close earlier in this batch already queued WINDOW_CLOSED; it must outlive the node
        self.events.unbind(d.id.0, event_type::WINDOW_CLOSED);
        self.frames.remove(&d.id.0);
        self.cursors.remove(&d.id.0);
        self.cursor_at.remove(&d.id.0);
        if self.windows.remove(&d.id.0).is_some_and(|m| m.open) {
            // spec 16.6: the windows created modal for it go first
            self.close_owned(d.id.0);
            // spec 16.6: the owner takes input again before its modal window goes
            self.sync_modality(true);
            if self.surface(d.id.0).is_none() {
                self.ops.push(WindowOp::Close(d.id.0));
            }
            let mut e = Event::new(event_type::WINDOW_CLOSED);
            e.node = d.id.0;
            self.events.push(e);
        }
    }

    pub(super) fn words(&self, slot: Slot, id: u16) -> [u32; 4] {
        match PropertyInfo::get(id).map(|info| self.effective(slot, info)) {
            Some(Resolved::Set(Value::Fixed(w))) => *w,
            Some(Resolved::Default(DefaultValue::Fixed(w))) => w,
            _ => [0; 4],
        }
    }

    fn vec2(&self, slot: Slot, id: u16) -> [f32; 2] {
        let w = self.words(slot, id);
        [f32::from_bits(w[0]), f32::from_bits(w[1])]
    }

    pub(super) fn text(&self, slot: Slot, id: u16) -> String {
        match PropertyInfo::get(id).map(|info| self.effective(slot, info)) {
            Some(Resolved::Set(Value::Data(d))) => String::from_utf8_lossy(d).into_owned(),
            Some(Resolved::Default(DefaultValue::Text(t))) => t.to_owned(),
            _ => String::new(),
        }
    }

    pub(super) fn spec(&self, slot: Slot, visible: bool) -> WindowSpec {
        WindowSpec {
            title: self.text(slot, prop::TITLE),
            size: self.vec2(slot, prop::WINDOW_SIZE),
            min_size: self.vec2(slot, prop::WINDOW_MIN_SIZE),
            max_size: self.vec2(slot, prop::WINDOW_MAX_SIZE),
            position: self.vec2(slot, prop::WINDOW_POSITION),
            position_scale: None,
            resizable: self.words(slot, prop::RESIZABLE)[0] != 0,
            always_on_top: self.words(slot, prop::ALWAYS_ON_TOP)[0] != 0,
            kind: self.words(slot, prop::WINDOW_KIND)[0],
            theme: self.words(slot, prop::WINDOW_THEME)[0],
            state: self.words(slot, prop::WINDOW_STATE)[0],
            transparent: self.words(slot, prop::TRANSPARENT)[0] != 0,
            visible,
            titlebar: self.words(slot, prop::TITLEBAR)[0],
            caption_system: self.words(slot, prop::CAPTION_BUTTONS)[0]
                == crate::schema::enums::caption_buttons::SYSTEM,
            owner: self.words(slot, prop::MODAL_FOR)[0],
        }
    }

    /// Turns changed windows into `Sync` operations; called after every batch.
    pub(super) fn sync_windows(&mut self) {
        // spec 16.6: owners are enabled before their modal windows go and disabled after
        // these exist
        self.sync_modality(true);
        let mut changed: Vec<(u32, bool, u32)> = self
            .windows
            .iter()
            .filter(|(_, m)| m.changed != 0 && m.open)
            .map(|(id, m)| (*id, m.visible, m.changed))
            .collect();
        // a window that belongs to another one is created after it, also along a chain
        // (spec 16.6)
        changed.sort_by_key(|(id, ..)| self.modal_depth(*id));
        for (id, visible, fields) in changed {
            // an embedded window has no native window of its own (spec 19.1)
            if self.surface(id).is_some() {
                continue;
            }
            if let Some(slot) = self.nodes.slot(NodeId(id)) {
                let restore = self.windows.get_mut(&id).and_then(|m| m.restore.take());
                let spec = restored(self.spec(slot, visible), restore);
                if let Some(m) = self.windows.get_mut(&id)
                    && m.native_owner.is_none()
                {
                    m.native_owner = Some(spec.owner);
                }
                self.ops.push(WindowOp::Sync(id, spec, fields));
            }
        }
        for m in self.windows.values_mut() {
            m.changed = 0;
        }
        self.sync_modality(false);
        self.end_blocked_presses();
    }

    pub(super) fn close_window(&mut self, id: u32) {
        let Some(m) = self.windows.get_mut(&id) else {
            return;
        };
        if !m.open {
            return;
        }
        // the geometry stays for `window_geometry` (spec 09.3) after the close
        *m = WindowModel {
            position: m.position,
            size: m.size,
            display: m.display,
            ..WindowModel::default()
        };
        self.frames.remove(&id);
        // a window opened again reports its insets again
        self.chrome_removed(id);
        // spec 16.6: the windows created modal for it go first
        self.close_owned(id);
        // spec 16.6: the owner takes input again before its modal window goes
        self.sync_modality(true);
        if self.surface(id).is_none() {
            self.ops.push(WindowOp::Close(id));
        } else {
            // a closed embedded window leaves its surface (and assistive technology) alone; a
            // new show attaches again
            self.ops.push(WindowOp::Detach(id));
        }
        // reopened, it reports its cursor, caret and semantics again
        self.cursors.remove(&id);
        self.semantics_removed(id);
        self.embed_closed(id);
        let mut e = Event::new(event_type::WINDOW_CLOSED);
        e.node = id;
        e.node_bound = true;
        self.events.push(e);
    }

    /// Shows or hides a window (`WINDOW_ACTION` show and hide, spec 06.6); the core's own
    /// windows (the Inspector) are shown this way too.
    pub(super) fn show_window(&mut self, id: u32, show: bool) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        let created_titlebar = (
            self.words(slot, prop::TITLEBAR)[0],
            self.words(slot, prop::CAPTION_BUTTONS)[0]
                == crate::schema::enums::caption_buttons::SYSTEM,
        );
        let Some(model) = self.windows.get_mut(&id) else {
            return;
        };
        // spec 16.1: the native window is created on the first show
        let first = show && !model.open;
        if first {
            // the native window is created with every property
            model.changed = field::ALL;
            model.created_titlebar = Some(created_titlebar);
        } else if model.open {
            model.changed |= field::VISIBLE;
        }
        if show || model.open {
            model.open = true;
            model.visible = show;
            self.repaint.insert(id);
        }
        // spec 19.1: `host_surface` connects the window to the host's surface
        if first {
            self.connect_surface(id);
        }
    }

    /// `WINDOW_ACTION` (spec 06.6).
    pub(super) fn window_action(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if self.nodes.node_type(slot) != Some(NodeType::Window) {
            return Err(diag(
                D::WrongNodeType,
                r.node,
                format!("node {}: WINDOW_ACTION needs a window", r.node),
            ));
        }
        if matches!(r.a, action::SHOW | action::HIDE) {
            self.show_window(r.node, r.a == action::SHOW);
            return Ok(());
        }
        let Some(model) = self.windows.get_mut(&r.node) else {
            return Ok(());
        };
        let request = match r.a {
            // spec 06.6: close behaves like a close by the user but ignores prevent_close
            action::CLOSE => {
                self.close_window(r.node);
                return Ok(());
            }
            action::BEGIN_MOVE => {
                return Err(diag(
                    D::InvalidValue,
                    r.node,
                    "begin_move is only valid during POINTER_DOWN",
                ));
            }
            action::FOCUS => WindowRequest::Focus,
            action::MINIMIZE => WindowRequest::Minimize,
            action::MAXIMIZE => WindowRequest::Maximize,
            action::RESTORE => WindowRequest::Restore,
            action::ENTER_FULLSCREEN => WindowRequest::EnterFullscreen,
            action::EXIT_FULLSCREEN => WindowRequest::ExitFullscreen,
            action::CENTER => WindowRequest::Center,
            action::REQUEST_ATTENTION => WindowRequest::RequestAttention,
            other => {
                return Err(diag(
                    D::InvalidValue,
                    r.node,
                    format!("node {}: unknown window action {other}", r.node),
                ));
            }
        };
        // actions on a window that is not open have nothing to act on; the host owns the
        // surface of an embedded one (spec 19)
        if model.open && !self.embedding.surfaces.contains_key(&r.node) {
            // earlier changes in this batch (such as the first show) must reach the platform first
            if model.changed != 0 {
                let (visible, fields) = (model.visible, model.changed);
                model.changed = 0;
                let restore = model.restore.take();
                let spec = restored(self.spec(slot, visible), restore);
                self.ops.push(WindowOp::Sync(r.node, spec, fields));
            }
            self.ops.push(WindowOp::Request(r.node, request));
        }
        Ok(())
    }

    /// Whether a window is open and shown, so that it is drawn.
    pub(super) fn is_shown(&self, id: u32) -> bool {
        self.windows
            .get(&id)
            .is_some_and(|m| m.open && m.visible && !m.occluded)
    }

    /// The window a node belongs to, walking up the tree and remembering the answer for every
    /// node on the way.
    pub(super) fn window_of_cached(
        &self,
        id: u32,
        seen: &mut IdMap<u32, Option<u32>>,
    ) -> Option<u32> {
        let mut path = Vec::new();
        let mut cur = self.nodes.slot(NodeId(id));
        let mut found = None;
        while let Some(slot) = cur {
            let node = self.nodes.id(slot).0;
            if let Some(known) = seen.get(&node) {
                found = *known;
                break;
            }
            path.push(node);
            if self.nodes.node_type(slot) == Some(NodeType::Window) {
                found = Some(node);
                break;
            }
            if self.nodes.node_type(slot) == Some(NodeType::Overlay) {
                found = self.overlay_owner(node);
                break;
            }
            cur = self.nodes.parent(slot);
        }
        for node in path {
            seen.insert(node, found);
        }
        found
    }

    /// Operations for the platform since the last call, in order.
    pub fn take_platform_ops(&mut self) -> Vec<WindowOp> {
        self.modal_update();
        std::mem::take(&mut self.ops)
    }

    /// Turns platform reports into events (spec 08, window group).
    pub fn platform_event(&mut self, ev: PlatformEvent) {
        if let PlatformEvent::Key(window, k) = ev {
            if self.windows.get(&window).is_some_and(|m| m.open) {
                self.key_input(window, k);
            }
            return;
        }
        let ev = match ev {
            // spec 16.6: a blocked owner composes nothing; the IME may still go away
            PlatformEvent::Ime(window, report) => {
                let blocked = self.window_blocked(window)
                    && !matches!(report, crate::platform::ImeReport::Disabled);
                if !blocked && self.windows.get(&window).is_some_and(|m| m.open) {
                    let focused = self.focused_in(window);
                    match report {
                        crate::platform::ImeReport::Preedit(text, cursor) => {
                            self.ime_preedit(focused, &text, cursor);
                        }
                        crate::platform::ImeReport::PreeditCleared => self.ime_cleared(focused),
                        crate::platform::ImeReport::Commit(text) => {
                            self.ime_commit(focused, &text);
                        }
                        crate::platform::ImeReport::Disabled => {
                            if let Some(node) = focused {
                                self.ime_cancel(node);
                            }
                        }
                    }
                }
                return;
            }
            PlatformEvent::A11yAction(window, node, request) => {
                if !self.window_blocked(window) && self.windows.get(&window).is_some_and(|m| m.open)
                {
                    self.a11y_action(window, node, &request);
                }
                return;
            }
            PlatformEvent::Text(window, text) => {
                if !self.window_blocked(window) && self.windows.get(&window).is_some_and(|m| m.open)
                {
                    let focused = self.focused_in(window);
                    self.text_input(focused, &text);
                }
                return;
            }
            PlatformEvent::Monitors(list) => {
                self.monitors_reported(list);
                return;
            }
            PlatformEvent::DisplayChanged(window, display) => {
                if let Some(m) = self.windows.get_mut(&window).filter(|m| m.open) {
                    m.on_display = (display != 0).then_some(display);
                    // a maximized or full-screen window moved elsewhere keeps the display
                    // of its normal geometry (spec 09.3 `window_geometry`)
                    if m.state
                        .is_none_or(|s| s == crate::schema::enums::window_state::NORMAL)
                    {
                        m.display = m.on_display;
                    }
                }
                return;
            }
            PlatformEvent::Tray {
                tray,
                kind,
                position,
            } => {
                self.tray_event(tray, kind, position);
                return;
            }
            PlatformEvent::TrayMenu { tray, item } => {
                self.tray_menu_chosen(tray, item);
                return;
            }
            PlatformEvent::DialogResult {
                request,
                status,
                button,
                paths,
                core,
            } => {
                if core {
                    self.agent_answered(request, status, button);
                } else {
                    self.dialog_result(request, status, button, &paths);
                }
                return;
            }
            other => other,
        };
        if let PlatformEvent::Pointer(window, p) = ev {
            if self.windows.get(&window).is_some_and(|m| m.open) {
                self.pointer(super::input::PointerInput {
                    window,
                    kind: p.kind,
                    pointer_type: p.pointer_type,
                    button: p.button,
                    modifiers: p.modifiers,
                    position: p.position,
                    wheel: p.wheel,
                });
            }
            return;
        }
        let (id, mut e) = match ev {
            PlatformEvent::CloseRequested(id) => {
                // spec 16.6: a blocked owner cannot be closed from its title bar (outside
                // Windows it is not disabled natively); the modal window comes forward
                if self.window_blocked(id) {
                    if let Some(modal) = self.modal_target(id)
                        && self.surface(modal).is_none()
                    {
                        self.ops
                            .push(WindowOp::Request(modal, WindowRequest::Focus));
                    }
                    return;
                }
                (id, Event::new(event_type::WINDOW_CLOSE_REQUESTED))
            }
            PlatformEvent::Resized(id, size, scale) => {
                let mut e = Event::new(event_type::WINDOW_RESIZED);
                e.v = [size[0].to_bits(), size[1].to_bits(), scale.to_bits(), 0];
                (id, e)
            }
            PlatformEvent::Moved(id, pos) => {
                // a press after moving the window is no double press on its title bar
                self.chrome_moved(id);
                let mut e = Event::new(event_type::WINDOW_MOVED);
                e.v = [pos[0].to_bits(), pos[1].to_bits(), 0, 0];
                (id, e)
            }
            PlatformEvent::StateChanged(id, state) => {
                if let Some(m) = self.windows.get_mut(&id) {
                    m.state = Some(state);
                }
                // the title bar changes in full screen, its maximize button when maximized
                self.repaint.insert(id);
                let mut e = Event::new(event_type::WINDOW_STATE_CHANGED);
                e.a = state;
                (id, e)
            }
            PlatformEvent::FocusChanged(id, active) => {
                self.window_activated(id, active);
                // spec 16.6: activating a blocked owner activates the window modal for it
                if active
                    && let Some(modal) = self.modal_target(id)
                    && self.surface(modal).is_none()
                {
                    self.ops
                        .push(WindowOp::Request(modal, WindowRequest::Focus));
                }
                let mut e = Event::new(event_type::WINDOW_FOCUS_CHANGED);
                e.a = u32::from(active);
                (id, e)
            }
            PlatformEvent::OcclusionChanged(id, visible) => {
                let mut e = Event::new(event_type::WINDOW_OCCLUSION_CHANGED);
                e.a = u32::from(visible);
                (id, e)
            }
            // handled above
            PlatformEvent::Pointer(..)
            | PlatformEvent::Key(..)
            | PlatformEvent::Text(..)
            | PlatformEvent::Ime(..)
            | PlatformEvent::A11yAction(..)
            | PlatformEvent::DialogResult { .. }
            | PlatformEvent::Monitors(_)
            | PlatformEvent::DisplayChanged(..)
            | PlatformEvent::Tray { .. }
            | PlatformEvent::TrayMenu { .. } => {
                return;
            }
        };
        // reports for windows that were closed meanwhile are stale
        if !self.windows.get(&id).is_some_and(|m| m.open) {
            return;
        }
        // spec 09.3 `window_geometry`: the window as it is when not maximized
        if let Some(m) = self.windows.get_mut(&id)
            && m.state
                .is_none_or(|s| s == crate::schema::enums::window_state::NORMAL)
        {
            match ev {
                PlatformEvent::Resized(_, size, _) => m.size = Some(size),
                PlatformEvent::Moved(_, pos) => {
                    m.position = Some(pos);
                    // a window made normal again on the display it was maximized on
                    // reports no display change
                    m.display = m.on_display;
                }
                _ => {}
            }
        }
        match ev {
            PlatformEvent::Resized(_, size, scale) => self.layout_window(id, size, scale),
            PlatformEvent::OcclusionChanged(_, visible) => {
                if let Some(m) = self.windows.get_mut(&id) {
                    m.occluded = !visible;
                }
                // nothing was drawn while covered
                if visible {
                    self.repaint.insert(id);
                }
            }
            _ => {}
        }
        e.node = id;
        e.node_bound = true;
        let close_requested = e.ty == event_type::WINDOW_CLOSE_REQUESTED;
        self.events.push(e);
        // spec 16.1 step 4: without prevent_close the core closes the window itself
        if close_requested
            && let Some(slot) = self.nodes.slot(NodeId(id))
            && self.words(slot, prop::PREVENT_CLOSE)[0] == 0
        {
            self.close_window(id);
        }
    }
}
