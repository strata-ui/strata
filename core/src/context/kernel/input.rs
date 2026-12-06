//! Pointer input (spec 13.1, 13.2, 08.4, 07.2): hit test, the states `hover` and `pressed`,
//! pointer events to the deepest node that asks for them, clicks and `ACTIVATE`.
//!
//! Input arrives as `HOST_POINTER` (headless and embedded, spec 27.1) or from the platform.

use std::collections::HashMap;

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::Event;
use crate::layout::Layout;
use crate::nodes::Slot;
use crate::parser::Record;
use crate::scene::{Shape, apply, fit_radii, inner, invert, transform};
use crate::schema::enums::{
    activate_source, cursor, event_mask, host_pointer_kind, mouse_button, overflow, pointer_events,
    pointer_type, state_mask, wheel_delta_mode,
};
use crate::schema::{NodeId, StateMask, event_type, prop};

/// One pointer event, from `HOST_POINTER` or the platform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerInput {
    /// The window.
    pub window: u32,
    /// Enum `HostPointerKind`.
    pub kind: u32,
    /// Enum `PointerType`.
    pub pointer_type: u32,
    /// Enum `MouseButton`.
    pub button: u32,
    /// Flags `Modifiers`.
    pub modifiers: u32,
    /// Position in window coordinates, logical px.
    pub position: [f32; 2],
    /// Wheel delta in the unit of `wheel_mode`.
    pub wheel: [f32; 2],
    /// Enum `WheelDeltaMode` (spec 08.6 `WHEEL` sub).
    pub wheel_mode: u32,
}

/// A pressed button.
#[derive(Clone, Debug)]
struct Down {
    button: u32,
    position: [f32; 2],
    /// Largest distance from `position` while pressed (spec 13.2: movement in between).
    moved: f32,
    /// Path from the hit node to the root at the press.
    path: Vec<u32>,
    /// The window of the press.
    window: u32,
    /// Kernel clock time of the press, ms.
    at_ms: f64,
    /// A primary touch or pen press on an enabled node, which may become a long press.
    long_press: bool,
    /// The long press asked for a context menu: the release is no click (spec 13.2).
    long_pressed: bool,
}

/// A completed click, for the click count.
#[derive(Clone, Copy, Debug)]
struct LastClick {
    node: u32,
    time_ms: f64,
    position: [f32; 2],
    count: u32,
}

/// State of one pointer.
#[derive(Clone, Debug, Default)]
pub(super) struct PointerState {
    /// Path from the hovered node to the root.
    hovered: Vec<u32>,
    /// Nodes with `pressed` set by this pointer.
    pub(super) pressed: Vec<u32>,
    down: Option<Down>,
    last_click: Option<LastClick>,
    pub(super) capture: Option<u32>,
}

impl PointerState {
    /// Drops a destroyed node from the paths; its states go with its slot.
    pub(super) fn forget(&mut self, node: u32) {
        self.hovered.retain(|n| *n != node);
        self.pressed.retain(|n| *n != node);
        if let Some(down) = &mut self.down {
            down.path.retain(|n| *n != node);
        }
        if self.capture == Some(node) {
            self.capture = None;
        }
        if self.last_click.is_some_and(|c| c.node == node) {
            self.last_click = None;
        }
    }
}

/// Pointer state per pointer ID (spec 13.2: the mouse is always 1).
pub(super) type Pointers = HashMap<u32, PointerState>;

/// Spec 13.2: a touch or pen held longer than this is a long press.
const LONG_PRESS_MS: f64 = 500.0;

/// One wheel line in logical px.
const LINE_PX: f32 = 40.0;

/// Click distance limits of spec 13.2 in logical px.
const CLICK_SLOP_MOUSE: f32 = 4.0;
const CLICK_SLOP_TOUCH: f32 = 10.0;
/// System settings for the click count (headless values of `SYSTEM_SETTINGS`).
const DOUBLE_CLICK_MS: f64 = 500.0;
const DOUBLE_CLICK_DISTANCE: f32 = 4.0;

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Whether `p` lies in `shape` grown by `slop` (top, right, bottom, left), respecting its
/// elliptical corners (spec 13.1).
fn inside(p: [f32; 2], shape: Shape, slop: [f32; 4]) -> bool {
    let r = shape.rect;
    let x0 = r.x - slop[3];
    let y0 = r.y - slop[0];
    let x1 = r.x + r.width + slop[1];
    let y1 = r.y + r.height + slop[2];
    if p[0] < x0 || p[0] >= x1 || p[1] < y0 || p[1] >= y1 {
        return false;
    }
    let [tl, tr, br, bl] = shape.radii;
    // corner: radii, center, and whether p lies in the corner's square
    let corners = [
        (
            tl,
            [x0 + tl[0], y0 + tl[1]],
            p[0] < x0 + tl[0] && p[1] < y0 + tl[1],
        ),
        (
            tr,
            [x1 - tr[0], y0 + tr[1]],
            p[0] > x1 - tr[0] && p[1] < y0 + tr[1],
        ),
        (
            br,
            [x1 - br[0], y1 - br[1]],
            p[0] > x1 - br[0] && p[1] > y1 - br[1],
        ),
        (
            bl,
            [x0 + bl[0], y1 - bl[1]],
            p[0] < x0 + bl[0] && p[1] > y1 - bl[1],
        ),
    ];
    corners.iter().all(|&([rx, ry], c, in_corner)| {
        if !in_corner || rx <= 0.0 || ry <= 0.0 {
            return true;
        }
        let (dx, dy) = ((p[0] - c[0]) / rx, (p[1] - c[1]) / ry);
        dx * dx + dy * dy <= 1.0
    })
}

fn non_negative(w: [u32; 4]) -> [f32; 4] {
    w.map(|v| {
        let v = f32::from_bits(v);
        if v.is_finite() { v.max(0.0) } else { 0.0 }
    })
}

impl Kernel {
    /// The topmost node under `p` in window `window` (spec 13.1): reverse paint order, visible,
    /// not clipped away, `pointer_events` not `none` or `children_only`.
    pub(super) fn hit_test(&self, window: u32, p: [f32; 2]) -> Option<u32> {
        if self
            .nodes
            .slot(NodeId(window))
            .and_then(|s| self.nodes.node_type(s))
            != Some(crate::schema::NodeType::Window)
        {
            return None;
        }
        // spec 16.5: overlays lie above the window, the last opened on top; tooltips take no
        // pointer events; a modal overlay blocks everything below it (spec 13.1)
        for o in self.overlays_of(window).into_iter().rev() {
            let tooltip = self.nodes.slot(NodeId(o)).is_some_and(|s| {
                self.words(s, prop::OVERLAY_KIND)[0] == crate::schema::enums::overlay_kind::TOOLTIP
            });
            if !tooltip && let Some(hit) = self.hit_in(o, p) {
                return Some(hit);
            }
            if self.overlay_modal(o) {
                return None;
            }
        }
        self.hit_in(window, p)
    }

    /// The topmost node under `p` in the tree of `root`.
    pub(super) fn hit_in(&self, root: u32, p: [f32; 2]) -> Option<u32> {
        let layout = self.layout.get()?.as_ref()?;
        let window = root;
        let mut hit = None;
        let mut kids: Vec<(i32, u32)> = Vec::new();
        // walked in paint order, the last hit is topmost; each node gets the point in the
        // coordinates of its parent, before its own transform
        let mut stack = vec![(window, p)];
        while let Some((id, p)) = stack.pop() {
            let Some(slot) = self.nodes.slot(NodeId(id)) else {
                continue;
            };
            let Some(rect) = layout.rect(id) else {
                continue;
            };
            if self.words(slot, prop::VISIBLE)[0] == 0 {
                continue;
            }
            // spec 13.1: the transformed border box; a collapsed transform hits nothing
            let matrix = if self.may_transform(id) {
                transform(rect, |q| self.words(slot, q))
            } else {
                None
            };
            let p = match matrix {
                None => p,
                Some(m) => match invert(m) {
                    Some(inverse) => apply(inverse, p),
                    None => continue,
                },
            };
            let mode = self.words(slot, prop::POINTER_EVENTS)[0];
            if mode == pointer_events::NONE {
                continue;
            }
            // the same shape the renderer draws: radii limited by the CSS overlap rule
            let shape = Shape {
                rect,
                radii: fit_radii(rect, non_negative(self.words(slot, prop::CORNER_RADIUS)))
                    .map(|r| [r, r]),
            };
            if mode != pointer_events::CHILDREN_ONLY
                && inside(p, shape, non_negative(self.words(slot, prop::HIT_SLOP)))
            {
                hit = Some(id);
            }
            // spec 14.1 step 9: `overflow clip` cuts children at the inner border edge, with
            // radii; a point outside it cannot hit any descendant
            // a scroll node always clips its content
            if self.words(slot, prop::OVERFLOW)[0] == overflow::CLIP
                || self.nodes.node_type(slot) == Some(crate::schema::NodeType::Scroll)
            {
                let widths = non_negative(self.words(slot, prop::BORDER_WIDTH));
                if !inside(p, inner(shape, widths), [0.0; 4]) {
                    continue;
                }
            }
            // spec 11.8: paint order is tree order, stably reordered by z_index
            kids.clear();
            kids.extend(self.nodes.children(slot).map(|c| {
                let z = self.words(c, prop::Z_INDEX)[0];
                (i32::from_ne_bytes(z.to_ne_bytes()), self.nodes.id(c).0)
            }));
            kids.sort_by_key(|(z, _)| *z);
            stack.extend(kids.iter().rev().map(|(_, c)| (*c, p)));
        }
        hit
    }

    /// A window point as the point before all transforms from the window down to `node`
    /// (spec 08: local coordinates are converted before the target's transform).
    fn untransform(&self, layout: &Layout, node: u32, p: [f32; 2]) -> [f32; 2] {
        let mut path = self.path(Some(node));
        path.reverse();
        path.iter().fold(p, |p, &id| {
            let (Some(slot), Some(rect)) = (self.nodes.slot(NodeId(id)), layout.rect(id)) else {
                return p;
            };
            if !self.may_transform(id) {
                return p;
            }
            transform(rect, |q| self.words(slot, q))
                .and_then(invert)
                .map_or(p, |inverse| apply(inverse, p))
        })
    }

    /// Spec 13.6: the cursor of the deepest node on `path` that sets one (`text` over an
    /// `input`); the platform hears only of changes.
    pub(super) fn update_cursor(&mut self, window: u32, path: &[u32]) {
        let wanted = path
            .iter()
            .find_map(|&n| {
                let slot = self.nodes.slot(NodeId(n))?;
                let c = self.words(slot, prop::CURSOR)[0];
                if c != cursor::DEFAULT {
                    Some(c)
                } else if self.nodes.node_type(slot) == Some(crate::schema::NodeType::Input)
                    && !self.disabled(slot)
                {
                    Some(cursor::TEXT)
                } else {
                    None
                }
            })
            .unwrap_or(cursor::DEFAULT);
        self.send_cursor(window, wanted);
    }

    /// Shows `wanted` over `window` unless it shows already.
    pub(super) fn send_cursor(&mut self, window: u32, wanted: u32) {
        if self
            .cursors
            .get(&window)
            .copied()
            .unwrap_or(cursor::DEFAULT)
            != wanted
        {
            self.cursors.insert(window, wanted);
            // a forwarded surface: the host shows the cursor (spec 19.2); a direct one has no
            // native window of the core's yet
            if self.forwarded(window) {
                self.cursor_changed(window, wanted);
                return;
            }
            if self.surface(window).is_some() {
                return;
            }
            self.ops.push(crate::platform::WindowOp::Request(
                window,
                crate::platform::WindowRequest::SetCursor(wanted),
            ));
        }
    }

    /// Finds the cursor again under a pointer that did not move when layout, the tree or a
    /// `cursor` property changed (spec 13.6).
    pub(super) fn refresh_cursors(&mut self) {
        if !std::mem::take(&mut self.cursor_dirty) || self.cursor_at.is_empty() {
            return;
        }
        let mut at: Vec<(u32, [f32; 2])> = self.cursor_at.iter().map(|(w, p)| (*w, *p)).collect();
        at.sort_unstable_by_key(|(w, _)| *w);
        for (window, p) in at {
            // a running drag shows its own cursor (spec 13.5)
            if self.dnd_window() == Some(window) {
                continue;
            }
            let path = self.path(self.hit_test(window, p));
            self.update_cursor(window, &path);
        }
    }

    /// The path from `node` to the root.
    pub(super) fn path(&self, node: Option<u32>) -> Vec<u32> {
        let mut out = Vec::new();
        let mut cur = node.and_then(|n| self.nodes.slot(NodeId(n)));
        while let Some(slot) = cur {
            out.push(self.nodes.id(slot).0);
            cur = self.nodes.parent(slot);
        }
        out
    }

    pub(super) fn disabled(&self, slot: Slot) -> bool {
        self.state(slot).0 & state_mask::DISABLED != 0
    }

    /// The deepest node on `path` with `bit` in `events` (spec 08.4).
    pub(super) fn target(&self, path: &[u32], bit: u32) -> Option<(u32, Slot)> {
        path.iter().find_map(|&id| {
            let slot = self.nodes.slot(NodeId(id))?;
            (self.words(slot, prop::EVENTS)[0] & bit != 0).then_some((id, slot))
        })
    }

    /// Sets or clears a state bit set by the core and lays out and draws the node again
    /// (state variants, spec 07.2).
    fn set_state_bit(&mut self, id: u32, bit: u32, on: bool) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        // several pointers can hover or press one node; the bit goes with the last of them
        let held = |p: &PointerState| {
            if bit == state_mask::HOVER {
                p.hovered.contains(&id)
            } else {
                p.pressed.contains(&id)
            }
        };
        if !on && self.pointers.values().any(held) {
            return;
        }
        let index = slot.index();
        if self.states.len() <= index {
            self.states.resize(index + 1, StateMask::BASE);
        }
        let old = self.states[index].0;
        let new = if on { old | bit } else { old & !bit };
        if new != old {
            self.states[index] = StateMask(new);
            self.layout_touch(slot, None);
        }
    }

    fn pointer_event(&mut self, ty: u16, target: (u32, Slot), input: &PointerInput, id: u32) {
        let [lx, ly] = self.local(target.0, input.position);
        let mut e = Event::new(ty);
        e.sub = u16::try_from((input.pointer_type << 8) | input.button).unwrap_or(0);
        e.node = target.0;
        e.node_bound = true;
        e.a = id;
        e.b = input.modifiers;
        let [x, y] = input.position;
        e.v = [lx, ly, x, y].map(f32::to_bits);
        self.events.push(e);
    }

    /// `p` relative to the border box of `node`, before its transform (spec 08).
    pub(super) fn local(&self, node: u32, p: [f32; 2]) -> [f32; 2] {
        let Some(layout) = self.layout.get().and_then(Option::as_ref) else {
            return p;
        };
        let rect = layout.rect(node).unwrap_or_default();
        let [x, y] = self.untransform(layout, node, p);
        [x - rect.x, y - rect.y]
    }

    /// Updates `hover` and the enter and leave events for a new hovered path.
    pub(super) fn hover(&mut self, id: u32, path: &[u32]) {
        let state = self.pointers.entry(id).or_default();
        let old = std::mem::replace(&mut state.hovered, path.to_vec());
        // innermost first for leave, outermost first for enter
        for &node in old.iter().filter(|n| !path.contains(n)) {
            self.set_state_bit(node, state_mask::HOVER, false);
            self.enter_leave(event_type::POINTER_LEAVE, node, id);
        }
        for &node in path.iter().rev().filter(|n| !old.contains(n)) {
            let enabled = self
                .nodes
                .slot(NodeId(node))
                .is_some_and(|s| !self.disabled(s));
            // spec 07.2: disabled nodes get no hover
            if enabled {
                self.set_state_bit(node, state_mask::HOVER, true);
            }
            self.enter_leave(event_type::POINTER_ENTER, node, id);
        }
    }

    fn enter_leave(&mut self, ty: u16, node: u32, id: u32) {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return;
        };
        if self.words(slot, prop::EVENTS)[0] & event_mask::HOVER != 0 {
            let mut e = Event::new(ty);
            e.node = node;
            e.node_bound = true;
            e.a = id;
            self.events.push(e);
        }
    }

    /// `pressed` is on the nodes that were pressed and are still under the pointer.
    fn update_pressed(&mut self, id: u32, path: &[u32]) {
        let Some(state) = self.pointers.get(&id) else {
            return;
        };
        let wanted: Vec<u32> = state
            .down
            .as_ref()
            .filter(|d| d.button == mouse_button::PRIMARY)
            .map(|d| {
                d.path
                    .iter()
                    .copied()
                    .filter(|n| path.contains(n))
                    .collect()
            })
            .unwrap_or_default();
        let old = std::mem::take(&mut self.pointers.entry(id).or_default().pressed);
        for &node in old.iter().filter(|n| !wanted.contains(n)) {
            self.set_state_bit(node, state_mask::PRESSED, false);
        }
        let mut kept = Vec::new();
        for &node in &wanted {
            let enabled = self
                .nodes
                .slot(NodeId(node))
                .is_some_and(|s| !self.disabled(s));
            if enabled {
                self.set_state_bit(node, state_mask::PRESSED, true);
                kept.push(node);
            }
        }
        self.pointers.entry(id).or_default().pressed = kept;
    }

    /// Handles one pointer event (spec 13.2).
    pub fn pointer(&mut self, mut input: PointerInput) {
        if input.pointer_type != pointer_type::MOUSE
            && input.button == mouse_button::NONE
            && matches!(input.kind, host_pointer_kind::DOWN | host_pointer_kind::UP)
        {
            input.button = mouse_button::PRIMARY;
        }
        // one pointer per type: the mouse is 1 (spec 13.2)
        let id = input.pointer_type + 1;
        // the window buttons and resize borders the core draws come first (spec 16.3), unless
        // the content holds this pointer: a press or a capture keeps getting its moves
        let busy = self
            .pointers
            .get(&id)
            .is_some_and(|s| s.down.is_some() || s.capture.is_some())
            || self.scroll_held(id)
            // a running drag keeps its pointer, also over the window buttons (spec 13.5)
            || self.dnd_window().is_some();
        // spec 16.5: an overlay the app closed takes no more input; overlays lie above the
        // title bar buttons the core draws, and a press outside them closes those asking for it
        self.overlays_sync();
        let covered = input.kind != host_pointer_kind::LEAVE
            && self.overlay_covers(input.window, input.position);
        if input.kind == host_pointer_kind::DOWN && !covered {
            let under = self.hit_test(input.window, input.position);
            self.overlays_pressed(input.window, under);
        }
        if !covered && self.chrome_pointer(&input, busy) {
            // the content under the title bar is no longer hovered
            if input.kind == host_pointer_kind::MOVE {
                self.hover(id, &[]);
            }
            return;
        }
        let hit = if input.kind == host_pointer_kind::LEAVE {
            None
        } else {
            self.hit_test(input.window, input.position)
        };
        // spec 16.5: a press outside closes the overlays above that ask for it
        if input.kind == host_pointer_kind::DOWN {
            self.overlays_pressed(input.window, hit);
        }
        let path = self.path(hit);
        // disabled nodes are hit but trigger nothing (spec 13.1)
        let blocked = hit
            .and_then(|h| self.nodes.slot(NodeId(h)))
            .is_some_and(|s| self.disabled(s));
        if input.pointer_type != pointer_type::TOUCH || input.kind == host_pointer_kind::LEAVE {
            self.hover(id, &path);
        }
        // a mouse or a hovering pen shows a cursor; its place is kept to find the cursor again
        // when the content under it changes (spec 13.6)
        if input.pointer_type != pointer_type::TOUCH {
            if input.kind == host_pointer_kind::LEAVE {
                self.cursor_at.remove(&input.window);
            } else {
                self.cursor_at.insert(input.window, input.position);
            }
            // a running drag shows its own cursor (spec 13.5)
            if self.dnd_window() != Some(input.window) {
                self.update_cursor(input.window, &path);
            }
        }
        // spec 13.5: a running drag takes its pointer before the scroll nodes, and so does a
        // touch that held long enough to drag
        if self.dnd_early(&input, id, &path) {
            return;
        }
        // scrollbars and touch pans come before the content (spec 13.2)
        // a disabled node under the pointer neither starts nor ends them: the scroll node
        // itself decides
        if self.scroll_pointer(&input, id, &path) {
            return;
        }
        // spec 13.5: a mouse or pen that moved far enough starts its drag
        if self.dnd_pointer(&input, id, &path) {
            return;
        }
        // `drag_value` tracks follow the pointer (spec 21.3)
        self.behavior_pointer(&input, id, &path);
        // DataGrid rows and headers (spec 21.5)
        self.grid_pointer(&input, id, &path);
        // spec 27.4: a press on an Inspector tree line selects its node
        self.inspector_pointer(input.kind, input.button, &path);
        // spec 13.5: a press a behavior did not take may become a drag
        if input.kind == host_pointer_kind::DOWN {
            self.dnd_arm(&input, id, &path, blocked);
        }
        let capture = self.pointers.get(&id).and_then(|s| s.capture);
        let target = |k: &Self, bit: u32| match capture {
            Some(c) => k.nodes.slot(NodeId(c)).map(|s| (c, s)),
            None if blocked => None,
            None => k.target(&path, bit),
        };
        match input.kind {
            host_pointer_kind::MOVE => {
                self.input_drag(input.window, input.position, host_pointer_kind::MOVE);
                if let Some(down) = self.pointers.get_mut(&id).and_then(|s| s.down.as_mut()) {
                    down.moved = down.moved.max(distance(down.position, input.position));
                }
                self.update_pressed(id, &path);
                if let Some(t) = target(self, event_mask::POINTER_MOVE) {
                    // spec 08: POINTER_MOVE sub is (PointerType << 8) only
                    let mut moving = input;
                    moving.button = mouse_button::NONE;
                    self.pointer_event(event_type::POINTER_MOVE, t, &moving, id);
                }
            }
            host_pointer_kind::DOWN => {
                let at_ms = self.now_ms();
                self.pointers.entry(id).or_default().down = Some(Down {
                    button: input.button,
                    position: input.position,
                    moved: 0.0,
                    path: path.clone(),
                    window: input.window,
                    at_ms,
                    long_press: input.pointer_type != pointer_type::MOUSE
                        && input.button == mouse_button::PRIMARY
                        && !blocked,
                    long_pressed: false,
                });
                self.update_pressed(id, &path);
                if let Some(t) = target(self, event_mask::POINTER_BUTTONS) {
                    self.pointer_event(event_type::POINTER_DOWN, t, &input, id);
                }
                // spec 13.3: a press focuses the deepest focusable node on its path
                if !blocked && input.button == mouse_button::PRIMARY {
                    self.focus_on_press(input.window, &path);
                    // spec 12.7: a press in an input places the caret or selects
                    if let Some(h) = hit {
                        let at = self.local(h, input.position);
                        let shift = input.modifiers & crate::schema::enums::modifiers::SHIFT != 0;
                        self.input_pointer(h, at, host_pointer_kind::DOWN, shift);
                    }
                }
                // spec 16.4: window roles of a window with its own title bar
                if !blocked {
                    self.role_press(&input, &path);
                }
            }
            host_pointer_kind::UP => {
                self.input_drag(input.window, input.position, host_pointer_kind::UP);
                // the secondary button asks for a context menu (spec 13.2)
                if input.button == mouse_button::SECONDARY && !blocked {
                    self.context_menu_request(input.window, &path, input.position, 0);
                }
                if let Some(t) = target(self, event_mask::POINTER_BUTTONS) {
                    self.pointer_event(event_type::POINTER_UP, t, &input, id);
                }
                let down = self.pointers.get_mut(&id).and_then(|s| s.down.take());
                if let Some(down) = down
                    && !blocked
                {
                    self.click(id, &down, &path, &input);
                    self.role_release(input.window, &down.path, &path, input.button);
                }
                self.update_pressed(id, &path);
                if let Some(s) = self.pointers.get_mut(&id) {
                    s.capture = None;
                }
            }
            host_pointer_kind::WHEEL => {
                // a scroll node that can still move that way consumes the wheel (spec 08)
                // a disabled row does not keep its list from scrolling
                let px = self.wheel_px(input.window, input.wheel, input.wheel_mode);
                if capture.is_none() && self.scroll_wheel(&path, px) {
                    return;
                }
                if let Some(t) = target(self, event_mask::WHEEL) {
                    let [lx, ly] = self.local(t.0, input.position);
                    let mut e = Event::new(event_type::WHEEL);
                    e.node = t.0;
                    e.node_bound = true;
                    // spec 08.6: sub WheelDeltaMode, the delta in its unit
                    e.sub = u16::try_from(input.wheel_mode).unwrap_or(0);
                    e.b = input.modifiers;
                    e.v = [input.wheel[0], input.wheel[1], lx, ly].map(f32::to_bits);
                    self.events.push(e);
                }
            }
            host_pointer_kind::CANCEL => {
                self.input_drag(input.window, input.position, host_pointer_kind::CANCEL);
                let down = self.pointers.get_mut(&id).and_then(|s| s.down.take());
                let to = match capture {
                    Some(c) => self.nodes.slot(NodeId(c)).map(|s| (c, s)),
                    None => down
                        .as_ref()
                        .and_then(|d| self.target(&d.path, event_mask::POINTER_BUTTONS)),
                };
                if let Some(t) = to {
                    let mut e = Event::new(event_type::POINTER_CANCEL);
                    e.node = t.0;
                    e.node_bound = true;
                    e.a = id;
                    self.events.push(e);
                }
                self.update_pressed(id, &[]);
                if let Some(s) = self.pointers.get_mut(&id) {
                    s.capture = None;
                }
            }
            _ => self.update_pressed(id, &path),
        }
    }

    /// Spec 13.2 long press: a touch or pen held for over 500 ms within the click distance
    /// asks for a context menu (`CONTEXT_MENU` a = 2); when one was asked for, the release
    /// is no click.
    pub(super) fn tick_long_press(&mut self) {
        let now = self.now_ms();
        let mut due: Vec<(u32, u32, [f32; 2], Vec<u32>)> = Vec::new();
        for (&id, state) in &mut self.pointers {
            let Some(down) = state.down.as_mut() else {
                continue;
            };
            let slop = if id == pointer_type::TOUCH + 1 {
                CLICK_SLOP_TOUCH
            } else {
                CLICK_SLOP_MOUSE
            };
            // a press that moved too far is no long press any more and wakes nothing
            if down.moved > slop {
                down.long_press = false;
            }
            if down.long_press && now - down.at_ms > LONG_PRESS_MS {
                // asked once per press
                down.long_press = false;
                due.push((id, down.window, down.position, down.path.clone()));
            }
        }
        due.sort_unstable_by_key(|d| d.0);
        for (id, window, at, path) in due {
            if self.context_menu_request(window, &path, at, 2)
                && let Some(down) = self.pointers.get_mut(&id).and_then(|s| s.down.as_mut())
            {
                down.long_pressed = true;
            }
        }
    }

    /// The press of pointer `id` becomes no long press: a second finger touched (spec 13.2).
    pub(super) fn end_long_press(&mut self, id: u32) {
        if let Some(down) = self.pointers.get_mut(&id).and_then(|s| s.down.as_mut()) {
            down.long_press = false;
        }
    }

    /// How many ms until a held touch or pen becomes a long press.
    pub(super) fn long_press_wake_in(&self) -> Option<f64> {
        let now = self.now_ms();
        self.pointers
            .values()
            .filter_map(|s| s.down.as_ref().filter(|d| d.long_press))
            // just past the limit: the press must be held for over 500 ms
            .map(|d| (d.at_ms + LONG_PRESS_MS + 1.0 - now).max(0.0))
            .reduce(f64::min)
    }

    /// A wheel delta in logical px for scrolling: a line is 40 px (as in browsers), a page the
    /// window's content size.
    fn wheel_px(&self, window: u32, delta: [f32; 2], mode: u32) -> [f32; 2] {
        match mode {
            wheel_delta_mode::LINE => delta.map(|d| d * LINE_PX),
            wheel_delta_mode::PAGE => {
                let size = self.window_metrics.get(&window).map_or([0.0; 2], |m| m.0);
                [delta[0] * size[0], delta[1] * size[1]]
            }
            _ => delta,
        }
    }

    /// Ends the press of pointer `id` as cancelled: a touch became a pan (spec 13.2).
    pub(super) fn cancel_press(&mut self, id: u32, window: u32, at: [f32; 2]) {
        // a selection drag in an input ends too
        self.input_drag(window, at, host_pointer_kind::CANCEL);
        let capture = self.pointers.get(&id).and_then(|s| s.capture);
        let down = self.pointers.get_mut(&id).and_then(|s| s.down.take());
        let to = match capture {
            Some(c) => self.nodes.slot(NodeId(c)).map(|s| (c, s)),
            None => down
                .as_ref()
                .and_then(|d| self.target(&d.path, event_mask::POINTER_BUTTONS)),
        };
        if let Some(t) = to {
            let mut e = Event::new(event_type::POINTER_CANCEL);
            e.node = t.0;
            e.node_bound = true;
            e.a = id;
            self.events.push(e);
        }
        self.update_pressed(id, &[]);
        if let Some(s) = self.pointers.get_mut(&id) {
            s.capture = None;
        }
    }

    /// A press and release on the same node is a click (spec 13.2); activatable nodes report
    /// `ACTIVATE` for the primary button.
    fn click(&mut self, id: u32, down: &Down, path: &[u32], input: &PointerInput) {
        let slop = if input.pointer_type == pointer_type::TOUCH {
            CLICK_SLOP_TOUCH
        } else {
            CLICK_SLOP_MOUSE
        };
        let moved = down.moved.max(distance(down.position, input.position));
        if moved > slop || down.button != input.button || down.long_pressed {
            return;
        }
        let same = |k: &Self, bit: u32| {
            let a = k.target(&down.path, bit).map(|t| t.0);
            a.filter(|n| Some(*n) == k.target(path, bit).map(|t| t.0))
        };
        if let Some(node) = same(self, event_mask::CLICK) {
            let now = self.now_ms();
            let state = self.pointers.entry(id).or_default();
            let count = match state.last_click {
                Some(last)
                    if last.node == node
                        && now - last.time_ms <= DOUBLE_CLICK_MS
                        && distance(last.position, input.position) <= DOUBLE_CLICK_DISTANCE =>
                {
                    last.count + 1
                }
                _ => 1,
            };
            state.last_click = Some(LastClick {
                node,
                time_ms: now,
                position: input.position,
                count,
            });
            if let Some(slot) = self.nodes.slot(NodeId(node)) {
                let mut click = *input;
                click.pointer_type = 0;
                self.pointer_event(event_type::CLICK, (node, slot), &click, count);
                // CLICK: sub MouseButton, a click count
                if let Some(e) = self.events.last_mut() {
                    e.sub = u16::try_from(input.button).unwrap_or(0);
                    e.a = count;
                }
            }
        }
        if input.button == mouse_button::PRIMARY {
            let activatable = |k: &Self, p: &[u32]| {
                p.iter().copied().find(|&n| {
                    k.nodes
                        .slot(NodeId(n))
                        .is_some_and(|s| k.words(s, prop::ACTIVATABLE)[0] != 0)
                })
            };
            let node = activatable(self, &down.path)
                // an instance whose behavior names a `part` is triggered by the pointer only
                // there (a Collapsible's header, not its content)
                .filter(|&n| self.pointer_part_hit(n, path));
            if let Some(n) = node.filter(|n| Some(*n) == activatable(self, path))
                && self.menu_row_activated(n)
            {
                return;
            }
            if node.is_some() && node == activatable(self, path) {
                let mut e = Event::new(event_type::ACTIVATE);
                e.node = node.unwrap_or_default();
                e.node_bound = true;
                e.a = activate_source::POINTER;
                self.events.push(e);
                if let Some(n) = node {
                    self.behavior_activated(n);
                }
            }
        }
    }

    /// `HOST_POINTER` (spec 06.11, 27.1): input forwarded by a host, and the input of headless
    /// windows.
    pub(super) fn host_pointer(&mut self, r: Record) -> Result<(), Diagnostic> {
        // spec 06.11: a window on a host surface, or any window headless
        self.embedded_window(r, "HOST_POINTER")?;
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        let pointer_type = (r.b >> 8) & 0xFF;
        if r.a > host_pointer_kind::CANCEL || pointer_type > pointer_type::PEN {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!(
                    "node {}: unknown pointer kind {} or type {pointer_type}",
                    r.node, r.a
                ),
            ));
        }
        self.pointer(PointerInput {
            window: r.node,
            kind: r.a,
            pointer_type,
            button: r.b & 0xFF,
            modifiers: r.b >> 16,
            position: [finite(r.v_f32(0)), finite(r.v_f32(1))],
            wheel: [finite(r.v_f32(2)), finite(r.v_f32(3))],
            // HOST_POINTER has no field for the mode: its wheel deltas are px (spec 06.11)
            wheel_mode: wheel_delta_mode::PIXEL,
        });
        Ok(())
    }

    /// `POINTER_CAPTURE` and `POINTER_RELEASE` (spec 06.7).
    pub(super) fn pointer_capture(&mut self, r: Record, capture: bool) -> Result<(), Diagnostic> {
        self.slot(r.node)?;
        let state = self.pointers.get_mut(&r.a);
        if !capture {
            if let Some(state) = state
                && state.capture == Some(r.node)
            {
                state.capture = None;
            }
            return Ok(());
        }
        let Some(state) = state.filter(|s| s.down.is_some()) else {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("pointer {}: POINTER_CAPTURE needs a pressed pointer", r.a),
            ));
        };
        state.capture = Some(r.node);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::inside;
    use crate::layout::Rect;
    use crate::scene::Shape;

    #[test]
    fn rounded_corners_and_slop() {
        let r = Rect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        };
        let round = Shape {
            rect: r,
            radii: [[10.0; 2]; 4],
        };
        let square = Shape {
            rect: r,
            radii: [[0.0; 2]; 4],
        };
        assert!(inside([10.0, 10.0], round, [0.0; 4]));
        assert!(!inside([1.0, 1.0], round, [0.0; 4]), "outside the arc");
        assert!(inside([1.0, 1.0], square, [0.0; 4]));
        assert!(!inside([-3.0, 5.0], square, [0.0; 4]));
        assert!(
            inside([-3.0, 5.0], square, [0.0, 0.0, 0.0, 4.0]),
            "hit_slop left"
        );
        assert!(
            !inside([20.0, 5.0], square, [0.0; 4]),
            "right edge is outside"
        );
        let ellipse = Shape {
            rect: r,
            radii: [[2.0, 8.0], [0.0; 2], [0.0; 2], [0.0; 2]],
        };
        assert!(!inside([0.2, 0.5], ellipse, [0.0; 4]));
        assert!(inside([1.9, 7.9], ellipse, [0.0; 4]));
    }
}
