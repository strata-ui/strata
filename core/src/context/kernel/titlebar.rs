//! Title bar modes and window roles (spec 16.3, 16.4): the insets a window reports with
//! `titlebar extended` or `hidden`, the window buttons the core draws itself, the resize borders
//! of a window without a frame, and what a press on a node with a `window_role` does.

use super::Kernel;
use super::input::PointerInput;
use crate::context::events::{Event, Payload};
use crate::layout::Rect;
use crate::nodes::IdMap;
use crate::platform::{PlatformEvent, ResizeEdge, WindowOp, WindowRequest};
use crate::scene::{Color, Item, Shape};
use crate::schema::enums::{
    caption_buttons, cursor, focusable, host_pointer_kind, layout_direction, mouse_button,
    platform, pointer_events, titlebar, window_kind, window_role, window_state, window_theme,
};
use crate::schema::{NodeId, event_type, prop};

/// Title bar height with `titlebar_height` 0 (spec 07, Window group): macOS and the rest.
const HEIGHT_MACOS: f32 = 28.0;
const HEIGHT_DEFAULT: f32 = 32.0;

/// Width of one window button the core draws (Windows 11 style).
const BUTTON_WIDTH: f32 = 46.0;

/// Space the macOS traffic lights take on the left.
const TRAFFIC_LIGHTS: f32 = 78.0;

/// Resize borders inside a window without a system frame (spec 16.3).
const RESIZE_BORDER: f32 = 8.0;

/// Two presses on a drag area this close in time and place maximize (spec 16.4).
const DOUBLE_CLICK_MS: f64 = 500.0;
const DOUBLE_CLICK_PX: f32 = 4.0;

/// The red of a hovered close button.
const CLOSE_RED: Color = [0.769, 0.169, 0.110, 1.0];

/// A window button the core draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Caption {
    Minimize,
    Maximize,
    Close,
}

/// The title bar of one window, in window coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Bar {
    height: f32,
    inset_left: f32,
    inset_right: f32,
    /// The rectangle of the system buttons (spec 04.4 `Insets`), drawn by the system or the core.
    caption: Option<Rect>,
    /// The buttons the core draws.
    buttons: Vec<(Caption, Rect)>,
}

/// Pointer and report state of one window's title bar.
#[derive(Clone, Debug, Default)]
pub(super) struct Chrome {
    hovered: Option<Caption>,
    pressed: Option<Caption>,
    /// The insets reported last, as their 12 words.
    reported: Option<[u32; 12]>,
    /// The last primary press on a drag area: time and place.
    last_drag: Option<(f64, [f32; 2])>,
}

fn contains(r: Rect, p: [f32; 2]) -> bool {
    p[0] >= r.x && p[0] < r.x + r.width && p[1] >= r.y && p[1] < r.y + r.height
}

fn square(x: f32, y: f32, width: f32, height: f32) -> Shape {
    Shape {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        radii: [[0.0; 2]; 4],
        smoothing: 0.0,
    }
}

/// Rotation by 45 degrees (`turn` +1 or -1) around a point.
fn rotate45(center: [f32; 2], turn: f64) -> crate::scene::Affine {
    let (c, s) = (
        std::f64::consts::FRAC_1_SQRT_2,
        std::f64::consts::FRAC_1_SQRT_2 * turn,
    );
    let (x, y) = (f64::from(center[0]), f64::from(center[1]));
    [c, s, -s, c, x - c * x + s * y, y - s * x - c * y]
}

impl Kernel {
    /// The window's size in logical px.
    fn window_size(&self, window: u32) -> [f32; 2] {
        self.window_metrics.get(&window).map_or_else(
            || {
                self.nodes.slot(NodeId(window)).map_or([0.0; 2], |s| {
                    let w = self.words(s, prop::WINDOW_SIZE);
                    [f32::from_bits(w[0]), f32::from_bits(w[1])]
                })
            },
            |(size, _)| *size,
        )
    }

    /// The title bar of a window with `titlebar extended` or `hidden`; `None` with `native`.
    pub(super) fn bar(&self, window: u32) -> Option<Bar> {
        let slot = self.nodes.slot(NodeId(window))?;
        let macos = self.info.platform == platform::MACOS;
        // macOS takes the title bar style only when it creates the window
        let created = self.windows.get(&window).and_then(|m| m.created_titlebar);
        let (mode, system) = match created {
            Some(c) if macos => c,
            _ => (
                self.words(slot, prop::TITLEBAR)[0],
                self.words(slot, prop::CAPTION_BUTTONS)[0] == caption_buttons::SYSTEM,
            ),
        };
        // a splash window has no frame and no buttons (spec 16.6)
        if mode == titlebar::NATIVE || self.words(slot, prop::WINDOW_KIND)[0] == window_kind::SPLASH
        {
            return None;
        }
        let state = self.window_state(window);
        // spec 16.3: in full screen the title bar disappears
        if state == window_state::FULLSCREEN {
            return Some(Bar::default());
        }
        let set = f32::from_bits(self.words(slot, prop::TITLEBAR_HEIGHT)[0]);
        let height = if set.is_finite() && set > 0.0 {
            set.min(1.0e4)
        } else if macos {
            HEIGHT_MACOS
        } else {
            HEIGHT_DEFAULT
        };
        let mut bar = Bar {
            height,
            ..Bar::default()
        };
        if !system {
            return Some(bar);
        }
        if macos {
            // the native traffic lights stay (spec 16.3)
            bar.inset_left = TRAFFIC_LIGHTS;
            bar.caption = Some(Rect {
                x: 0.0,
                y: 0.0,
                width: TRAFFIC_LIGHTS,
                height,
            });
            return Some(bar);
        }
        // the core draws the buttons; they switch sides with the writing direction
        let width = self.window_size(window)[0];
        let all = BUTTON_WIDTH * 3.0;
        let rtl = self.words(slot, prop::LAYOUT_DIRECTION)[0] == layout_direction::RTL;
        let start = if rtl { 0.0 } else { (width - all).max(0.0) };
        let order = if rtl {
            [Caption::Close, Caption::Maximize, Caption::Minimize]
        } else {
            [Caption::Minimize, Caption::Maximize, Caption::Close]
        };
        let mut x = start;
        for c in order {
            bar.buttons.push((
                c,
                Rect {
                    x,
                    y: 0.0,
                    width: BUTTON_WIDTH,
                    height,
                },
            ));
            x += BUTTON_WIDTH;
        }
        if rtl {
            bar.inset_left = all;
        } else {
            bar.inset_right = all;
        }
        bar.caption = Some(Rect {
            x: start,
            y: 0.0,
            width: all,
            height,
        });
        Some(bar)
    }

    fn window_state(&self, window: u32) -> u32 {
        self.windows.get(&window).map_or_else(
            || {
                self.nodes
                    .slot(NodeId(window))
                    .map_or(window_state::NORMAL, |s| {
                        self.words(s, prop::WINDOW_STATE)[0]
                    })
            },
            |m| {
                m.state.unwrap_or_else(|| {
                    self.nodes
                        .slot(NodeId(window))
                        .map_or(window_state::NORMAL, |s| {
                            self.words(s, prop::WINDOW_STATE)[0]
                        })
                })
            },
        )
    }

    /// `WINDOW_INSETS_CHANGED` for every open window whose insets changed (spec 16.3); a
    /// window back to `native` reports zeros once.
    pub(super) fn report_insets(&mut self) {
        let open: Vec<u32> = self
            .windows
            .iter()
            .filter(|(_, m)| m.open)
            .map(|(id, _)| *id)
            .collect();
        for window in open {
            let bar = self.bar(window);
            let chrome = self.chrome.get(&window);
            if bar.is_none() && chrome.is_none_or(|c| c.reported.is_none()) {
                continue;
            }
            let bar = bar.unwrap_or_default();
            let caption = bar.caption.unwrap_or_default();
            // spec 04.4 Insets: title bar, safe areas (none on the desktop), keyboard, buttons
            let words = [
                bar.height,
                bar.inset_left,
                bar.inset_right,
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                caption.x,
                caption.y,
                caption.width,
                caption.height,
            ]
            .map(f32::to_bits);
            let chrome = self.chrome.entry(window).or_default();
            if chrome.reported == Some(words) {
                continue;
            }
            chrome.reported = Some(words);
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            let mut e = Event::new(event_type::WINDOW_INSETS_CHANGED);
            e.node = window;
            e.node_bound = true;
            e.data = Some(Payload::plain(&bytes));
            self.events.push(e);
        }
    }

    /// The resize edge under `p` of a window without a system frame, if it can be resized.
    fn resize_edge(&self, window: u32, p: [f32; 2]) -> Option<ResizeEdge> {
        let slot = self.nodes.slot(NodeId(window))?;
        // macOS keeps its own borders with a full-size content view
        if self.bar(window).is_none()
            || self.info.platform == platform::MACOS
            || self.words(slot, prop::RESIZABLE)[0] == 0
            || self.window_state(window) != window_state::NORMAL
        {
            return None;
        }
        let [w, h] = self.window_size(window);
        let (left, right) = (p[0] < RESIZE_BORDER, p[0] >= w - RESIZE_BORDER);
        let (top, bottom) = (p[1] < RESIZE_BORDER, p[1] >= h - RESIZE_BORDER);
        Some(match (left, right, top, bottom) {
            (true, _, true, _) => ResizeEdge::NorthWest,
            (_, true, true, _) => ResizeEdge::NorthEast,
            (true, _, _, true) => ResizeEdge::SouthWest,
            (_, true, _, true) => ResizeEdge::SouthEast,
            (true, ..) => ResizeEdge::West,
            (_, true, ..) => ResizeEdge::East,
            (_, _, true, _) => ResizeEdge::North,
            (_, _, _, true) => ResizeEdge::South,
            _ => return None,
        })
    }

    fn chrome_repaint(&mut self, window: u32) {
        self.repaint.insert(window);
    }

    /// The pointer over the title bar: window buttons and resize borders come before the
    /// content (spec 16.3); true when the pointer event is used up.
    pub(super) fn chrome_pointer(&mut self, input: &PointerInput, busy: bool) -> bool {
        let window = input.window;
        let Some(bar) = self.bar(window) else {
            return false;
        };
        let pressed = self
            .chrome
            .get(&window)
            .is_some_and(|c| c.pressed.is_some());
        if busy && !pressed {
            return false;
        }
        let p = input.position;
        let over = bar
            .buttons
            .iter()
            .find(|(_, r)| contains(*r, p))
            .map(|(c, _)| *c);
        let leave = input.kind == host_pointer_kind::LEAVE;
        let chrome = self.chrome.entry(window).or_default();
        let hovered = if leave { None } else { over };
        if chrome.hovered != hovered {
            chrome.hovered = hovered;
            self.chrome_repaint(window);
        }
        match input.kind {
            host_pointer_kind::MOVE => {
                if over.is_some() {
                    self.send_cursor(window, cursor::DEFAULT);
                    return true;
                }
                if let Some(edge) = self.resize_edge(window, p) {
                    self.send_cursor(window, edge.cursor());
                    return true;
                }
                false
            }
            host_pointer_kind::DOWN if input.button == mouse_button::PRIMARY => {
                if over.is_some() {
                    self.chrome.entry(window).or_default().pressed = over;
                    self.chrome_repaint(window);
                    return true;
                }
                if let Some(edge) = self.resize_edge(window, p) {
                    self.ops
                        .push(WindowOp::Request(window, WindowRequest::BeginResize(edge)));
                    return true;
                }
                false
            }
            host_pointer_kind::UP | host_pointer_kind::CANCEL => {
                let Some(pressed) = self.chrome.entry(window).or_default().pressed.take() else {
                    return false;
                };
                self.chrome_repaint(window);
                if input.kind == host_pointer_kind::UP && over == Some(pressed) {
                    self.caption_action(window, pressed);
                }
                true
            }
            _ => false,
        }
    }

    /// What a window button does.
    fn caption_action(&mut self, window: u32, caption: Caption) {
        let request = match caption {
            Caption::Minimize => WindowRequest::Minimize,
            Caption::Maximize if self.window_state(window) == window_state::MAXIMIZED => {
                WindowRequest::Restore
            }
            Caption::Maximize => WindowRequest::Maximize,
            // like the system's close button: WINDOW_CLOSE_REQUESTED, then prevent_close decides
            Caption::Close => {
                self.platform_event(PlatformEvent::CloseRequested(window));
                return;
            }
        };
        self.ops.push(WindowOp::Request(window, request));
    }

    /// The `window_role` that answers for the deepest node of `path` (spec 16.4): its own role;
    /// without one, `drag` when it lies in a `drag` area and has no interaction of its own,
    /// else `no_drag`.
    fn role_on(&self, path: &[u32]) -> (u32, Option<u32>) {
        for (depth, &n) in path.iter().enumerate() {
            let Some(slot) = self.nodes.slot(NodeId(n)) else {
                continue;
            };
            let role = self.words(slot, prop::WINDOW_ROLE)[0];
            if role != window_role::NONE {
                // only `drag` passes to the nodes inside
                return if depth == 0 || role == window_role::DRAG {
                    (role, Some(n))
                } else {
                    (window_role::NO_DRAG, Some(n))
                };
            }
            let interactive = self.words(slot, prop::ACTIVATABLE)[0] != 0
                || self.words(slot, prop::FOCUSABLE)[0] != focusable::NONE
                || self.words(slot, prop::DRAGGABLE)[0] != 0
                || self.words(slot, prop::EVENTS)[0] != 0
                || self.words(slot, prop::POINTER_EVENTS)[0] != pointer_events::AUTO;
            if interactive {
                return (window_role::NO_DRAG, Some(n));
            }
        }
        (window_role::NONE, None)
    }

    /// A press on the content of a window with its own title bar: `drag` moves the window,
    /// maximizes on a double press, opens the window menu with the secondary button.
    pub(super) fn role_press(&mut self, input: &PointerInput, path: &[u32]) {
        let window = input.window;
        if self.bar(window).is_none() {
            return;
        }
        let (role, _) = self.role_on(path);
        let p = input.position;
        match (role, input.button) {
            (window_role::DRAG, mouse_button::PRIMARY) => {
                let now = self.now_ms();
                let chrome = self.chrome.entry(window).or_default();
                let double = chrome.last_drag.is_some_and(|(t, q)| {
                    now - t <= DOUBLE_CLICK_MS
                        && (q[0] - p[0]).abs() <= DOUBLE_CLICK_PX
                        && (q[1] - p[1]).abs() <= DOUBLE_CLICK_PX
                });
                if double {
                    chrome.last_drag = None;
                    self.caption_action(window, Caption::Maximize);
                } else {
                    chrome.last_drag = Some((now, p));
                    self.ops
                        .push(WindowOp::Request(window, WindowRequest::BeginMove));
                }
            }
            (window_role::DRAG, mouse_button::SECONDARY)
            | (window_role::CAPTION_MENU, mouse_button::PRIMARY) => {
                self.ops
                    .push(WindowOp::Request(window, WindowRequest::ShowMenu(p)));
            }
            _ => {}
        }
    }

    /// A click on a node with a caption role acts like the window button (spec 16.4).
    pub(super) fn role_release(&mut self, window: u32, down: &[u32], up: &[u32], button: u32) {
        if button != mouse_button::PRIMARY || self.bar(window).is_none() {
            return;
        }
        let (role, node) = self.role_on(down);
        if node.is_none() || self.role_on(up) != (role, node) {
            return;
        }
        let caption = match role {
            window_role::CAPTION_MINIMIZE => Caption::Minimize,
            window_role::CAPTION_MAXIMIZE => Caption::Maximize,
            window_role::CAPTION_CLOSE => Caption::Close,
            _ => return,
        };
        self.caption_action(window, caption);
    }

    /// The window buttons the core draws, above the content (spec 16.3).
    pub(super) fn chrome_items(&self, window: u32) -> Vec<Item> {
        let Some(bar) = self.bar(window) else {
            return Vec::new();
        };
        let Some(slot) = self.nodes.slot(NodeId(window)) else {
            return Vec::new();
        };
        let dark = self.words(slot, prop::WINDOW_THEME)[0] == window_theme::DARK;
        let ink: Color = if dark {
            [1.0, 1.0, 1.0, 1.0]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };
        let chrome = self.chrome.get(&window);
        let maximized = self.window_state(window) == window_state::MAXIMIZED;
        let mut items = Vec::new();
        for (c, r) in bar.buttons {
            let hovered = chrome.is_some_and(|s| s.hovered == Some(c));
            let pressed = chrome.is_some_and(|s| s.pressed == Some(c));
            let mut glyph = ink;
            if c == Caption::Close && (hovered || pressed) {
                let mut red = CLOSE_RED;
                if pressed {
                    red[3] = 0.9;
                }
                items.push(Item::Fill(square(r.x, r.y, r.width, r.height), red));
                glyph = [1.0; 4];
            } else if hovered || pressed {
                let mut shade = ink;
                shade[3] = if pressed { 0.12 } else { 0.06 };
                items.push(Item::Fill(square(r.x, r.y, r.width, r.height), shade));
            }
            let (cx, cy) = (
                (r.x + r.width / 2.0).round(),
                (r.y + r.height / 2.0).round(),
            );
            match c {
                Caption::Minimize => {
                    items.push(Item::Fill(square(cx - 5.0, cy, 10.0, 1.0), glyph));
                }
                Caption::Maximize => {
                    let shape = square(cx - 5.0, cy - 5.0, 10.0, 10.0);
                    if maximized {
                        // the restore glyph: a second square behind the first
                        let back = square(cx - 3.0, cy - 7.0, 10.0, 10.0);
                        items.push(Item::Border(back, [1.0; 4], glyph));
                    }
                    items.push(Item::Border(shape, [1.0; 4], glyph));
                }
                Caption::Close => {
                    for turn in [1.0, -1.0] {
                        items.push(Item::PushTransform(rotate45([cx, cy + 0.5], turn)));
                        items.push(Item::Fill(square(cx - 7.0, cy, 14.0, 1.0), glyph));
                        items.push(Item::PopTransform);
                    }
                }
            }
        }
        items
    }

    /// The window moved: the next press on a drag area starts over.
    pub(super) fn chrome_moved(&mut self, window: u32) {
        if let Some(c) = self.chrome.get_mut(&window) {
            c.last_drag = None;
        }
    }

    /// Forgets the title bar state of a destroyed window.
    pub(super) fn chrome_removed(&mut self, id: u32) {
        self.chrome.remove(&id);
    }
}

/// Title bar state of all windows.
pub(super) type Chromes = IdMap<u32, Chrome>;

impl ResizeEdge {
    /// The cursor over this edge (spec 13.6).
    fn cursor(self) -> u32 {
        match self {
            Self::North | Self::South => cursor::NS_RESIZE,
            Self::East | Self::West => cursor::EW_RESIZE,
            Self::NorthEast | Self::SouthWest => cursor::NESW_RESIZE,
            Self::NorthWest | Self::SouthEast => cursor::NWSE_RESIZE,
        }
    }
}
