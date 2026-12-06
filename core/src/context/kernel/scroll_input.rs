//! Direct scrolling input (spec 11, 13.2): dragging the scrollbar thumbs, touch panning with
//! inertia, overscroll per platform and `scroll_snap`. The position itself lives in
//! [`super::scroll`]; this module decides where it goes.

use super::Kernel;
use super::input::PointerInput;
use crate::nodes::{IdMap, Slot};
use crate::scene;
use crate::schema::enums::{
    host_pointer_kind, mouse_button, overscroll, platform, pointer_type, scroll_behavior,
    scroll_snap,
};
use crate::schema::{NodeId, prop};

/// How far a touch moves before it pans instead of pressing (spec 13.2: the click slop).
const PAN_SLOP: f32 = 10.0;

/// Touch samples older than this do not count for the fling velocity.
const VELOCITY_MS: f64 = 100.0;

/// Slower releases do not fling, and a fling ends below this speed (px per second).
const FLING_MIN: f32 = 50.0;
const FLING_STOP: f32 = 15.0;

/// The fastest fling in px per second.
const MAX_SPEED: f32 = 50_000.0;

/// Time constant of the fling's slowdown in ms (close to the platforms' default friction).
const FLING_DECAY_MS: f64 = 325.0;

/// How a stretched edge springs back: time constant in ms, and when it counts as back.
const STRETCH_DECAY_MS: f64 = 80.0;
const STRETCH_REST: f32 = 0.5;

/// Pulling past the edge moves the content by this share of the finger, at most a quarter of
/// the view.
const RUBBER: f32 = 0.5;

/// A drag of a scrollbar thumb.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ThumbDrag {
    pointer: u32,
    node: u32,
    axis: usize,
    /// The pointer coordinate along the axis at the press, and the position then.
    from: f32,
    pos: f32,
    /// Scroll px per thumb px; negative with right to left on the horizontal axis.
    ratio: f32,
}

/// A touch that may become a pan.
#[derive(Clone, Debug, PartialEq)]
struct Pan {
    start: [f32; 2],
    last: [f32; 2],
    /// The scroll node it pans, once it moved past the slop.
    node: Option<u32>,
    /// Recent positions with their time, for the fling velocity.
    samples: Vec<(f64, [f32; 2])>,
    /// The path under the press, deepest first.
    path: Vec<u32>,
}

/// Direct scrolling state of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct ScrollInput {
    thumb: Option<ThumbDrag>,
    pans: IdMap<u32, Pan>,
    /// Flinging scroll nodes and their velocity in px per second (in position terms).
    flings: IdMap<u32, [f32; 2]>,
    /// How far content is pulled past its edges (bounce), in px of position.
    stretch: IdMap<u32, [f32; 2]>,
    /// A wheel gesture on a snapping node and when it last moved: it snaps when it ends.
    snap_after_wheel: Option<(u32, f64)>,
    /// The time of the last tick.
    last_tick: Option<f64>,
}

impl ScrollInput {
    /// Whether frames must keep coming.
    pub(super) fn active(&self) -> bool {
        !self.flings.is_empty() || !self.stretch.is_empty() || self.snap_after_wheel.is_some()
    }
}

fn contains(r: crate::layout::Rect, p: [f32; 2]) -> bool {
    p[0] >= r.x && p[0] < r.x + r.width && p[1] >= r.y && p[1] < r.y + r.height
}

impl Kernel {
    /// Whether pulling a scroll node past its edge stretches it (spec 13.2: `overscroll auto`
    /// bounces on Apple platforms and stretches on Android, stops hard elsewhere).
    fn bounces(&self, slot: Slot) -> bool {
        match self.words(slot, prop::OVERSCROLL)[0] {
            overscroll::BOUNCE => true,
            overscroll::NONE => false,
            _ => matches!(
                self.info.platform,
                platform::MACOS | platform::IOS | platform::ANDROID
            ),
        }
    }

    /// The scrollbars of a scroll node as laid out, with `pos` from the visual start.
    fn node_thumbs(&self, slot: Slot, id: u32) -> Vec<scene::Thumb> {
        let Some((pos, max)) = self.scroll_now(id) else {
            return Vec::new();
        };
        let Some(rect) = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.rect(id))
        else {
            return Vec::new();
        };
        if self.words(slot, prop::SCROLLBAR)[0] == crate::schema::enums::scrollbar::NEVER {
            return Vec::new();
        }
        let widths = self.words(slot, prop::BORDER_WIDTH).map(|w| {
            let v = f32::from_bits(w);
            if v.is_finite() { v.max(0.0) } else { 0.0 }
        });
        let mut shown = pos;
        if self.scroll_rtl(slot) {
            shown[0] = max[0] - pos[0];
        }
        scene::thumbs(rect, widths, shown, max, self.scroll_axes(slot))
    }

    /// The pointer on scroll areas before the content sees it: thumbs and touch pans. True
    /// when the event is used up.
    pub(super) fn scroll_pointer(&mut self, input: &PointerInput, id: u32, path: &[u32]) -> bool {
        let p = input.position;
        let touch = input.pointer_type == pointer_type::TOUCH;
        match input.kind {
            host_pointer_kind::DOWN if touch => {
                // a touch catches a fling or smooth scroll under it
                for &n in path {
                    self.scroll_stop(n);
                }
                let now = self.now_ms();
                self.scroll_input.pans.insert(
                    id,
                    Pan {
                        start: p,
                        last: p,
                        node: None,
                        samples: vec![(now, p)],
                        path: path.to_vec(),
                    },
                );
                false
            }
            host_pointer_kind::DOWN if input.button == mouse_button::PRIMARY => {
                self.thumb_press(id, p, path)
            }
            host_pointer_kind::MOVE => {
                if let Some(drag) = self.scroll_input.thumb.filter(|d| d.pointer == id) {
                    let along = p[drag.axis];
                    let target = drag.pos + (along - drag.from) * drag.ratio;
                    if let Some(slot) = self.nodes.slot(NodeId(drag.node)) {
                        let mut to = self.scroll_now(drag.node).map_or([0.0; 2], |s| s.0);
                        to[drag.axis] = target.max(0.0);
                        self.scroll_stop(drag.node);
                        self.scroll_to_now(slot, drag.node, to);
                    }
                    return true;
                }
                if touch {
                    return self.pan_move(id, input.window, p);
                }
                false
            }
            host_pointer_kind::UP | host_pointer_kind::CANCEL => {
                if let Some(drag) = self.scroll_input.thumb.filter(|d| d.pointer == id) {
                    self.scroll_input.thumb = None;
                    self.snap(drag.node, None);
                    return true;
                }
                let Some(pan) = self.scroll_input.pans.remove(&id) else {
                    return false;
                };
                let Some(node) = pan.node else {
                    return false;
                };
                let now = self.now_ms();
                let v = velocity(&pan.samples, now);
                let rtl = self
                    .nodes
                    .slot(NodeId(node))
                    .is_some_and(|s| self.scroll_rtl(s));
                // the content follows the finger: the position moves the other way; axes the
                // node does not scroll keep still
                let axes = self
                    .nodes
                    .slot(NodeId(node))
                    .map_or([false; 2], |s| self.scroll_axes(s));
                let v = [if rtl { v[0] } else { -v[0] }, -v[1]];
                let v = [0, 1].map(|i| if axes[i] { v[i] } else { 0.0 });
                if input.kind == host_pointer_kind::UP && v.iter().any(|c| c.abs() > FLING_MIN) {
                    self.scroll_input.flings.insert(node, v);
                } else {
                    self.snap(node, None);
                }
                self.scroll_input.last_tick = Some(now);
                true
            }
            _ => false,
        }
    }

    /// A press of the primary button on a scrollbar: the thumb is dragged, the track pages
    /// toward the press.
    fn thumb_press(&mut self, pointer: u32, p: [f32; 2], path: &[u32]) -> bool {
        for &n in path {
            let Some(slot) = self.nodes.slot(NodeId(n)) else {
                continue;
            };
            if !self.is_scroll(slot) || self.disabled(slot) {
                continue;
            }
            let Some(t) = self
                .node_thumbs(slot, n)
                .into_iter()
                .find(|t| contains(t.track, p))
            else {
                continue;
            };
            let Some((pos, max)) = self.scroll_now(n) else {
                return false;
            };
            let rtl = t.axis == 0 && self.scroll_rtl(slot);
            let grabbed = if t.axis == 1 {
                p[1] >= t.thumb.y && p[1] < t.thumb.y + t.thumb.height
            } else {
                p[0] >= t.thumb.x && p[0] < t.thumb.x + t.thumb.width
            };
            // the track pages only where the bar is drawn; the rest of the band is content
            let on_bar = if t.axis == 1 {
                p[0] >= t.thumb.x - scene::BAR_INSET
            } else {
                p[1] >= t.thumb.y - scene::BAR_INSET
            };
            if !grabbed && !on_bar {
                continue;
            }
            if grabbed {
                self.scroll_input.thumb = Some(ThumbDrag {
                    pointer,
                    node: n,
                    axis: t.axis,
                    from: p[t.axis],
                    pos: pos[t.axis],
                    ratio: if rtl { -t.ratio } else { t.ratio },
                });
            } else {
                // a page toward the press
                let thumb_start = if t.axis == 1 { t.thumb.y } else { t.thumb.x };
                let before = p[t.axis] < thumb_start;
                let view = if t.axis == 1 {
                    t.track.height
                } else {
                    t.track.width
                };
                let step = view * 0.875 * if before == rtl { 1.0 } else { -1.0 };
                let mut to = pos;
                to[t.axis] = (pos[t.axis] + step).clamp(0.0, max[t.axis]);
                let behavior = if self.reduce_motion {
                    scroll_behavior::INSTANT
                } else {
                    scroll_behavior::SMOOTH
                };
                self.scroll_by_behavior(slot, n, to, behavior);
            }
            return true;
        }
        false
    }

    /// A touch moved: past the slop it pans the innermost scroll node that can go that way
    /// (or bounces), and the press on the content is cancelled.
    fn pan_move(&mut self, pointer: u32, window: u32, p: [f32; 2]) -> bool {
        let now = self.now_ms();
        let Some(pan) = self.scroll_input.pans.get_mut(&pointer) else {
            return false;
        };
        pan.samples.push((now, p));
        if pan.samples.len() > 16 {
            pan.samples.remove(0);
        }
        let delta = [p[0] - pan.last[0], p[1] - pan.last[1]];
        pan.last = p;
        if let Some(node) = pan.node {
            self.pan_by(node, delta);
            return true;
        }
        let moved = [p[0] - pan.start[0], p[1] - pan.start[1]];
        if moved[0].hypot(moved[1]) <= PAN_SLOP {
            return false;
        }
        let path = pan.path.clone();
        let Some(n) = self.pan_target(&path, moved) else {
            return false;
        };
        if let Some(pan) = self.scroll_input.pans.get_mut(&pointer) {
            pan.node = Some(n);
        }
        // the press becomes a pan: the content's press ends (spec 13.2)
        self.cancel_press(pointer, window, p);
        // the whole way since the press counts
        self.pan_by(n, moved);
        true
    }

    /// The scroll node a pan in direction `moved` takes: the innermost that can move that
    /// way, else the innermost that bounces on that axis.
    fn pan_target(&self, path: &[u32], moved: [f32; 2]) -> Option<u32> {
        let axis = usize::from(moved[1].abs() >= moved[0].abs());
        let mut bouncy = None;
        for &n in path {
            let Some(slot) = self.nodes.slot(NodeId(n)) else {
                continue;
            };
            if !self.is_scroll(slot) || self.disabled(slot) || !self.scroll_axes(slot)[axis] {
                continue;
            }
            let Some((pos, max)) = self.scroll_now(n) else {
                continue;
            };
            let rtl = axis == 0 && self.scroll_rtl(slot);
            // dragging toward the start scrolls toward the end
            let forward = (moved[axis] < 0.0) != rtl;
            let can = if forward {
                pos[axis] < max[axis]
            } else {
                pos[axis] > 0.0
            };
            if can {
                return Some(n);
            }
            if bouncy.is_none() && self.bounces(slot) {
                bouncy = Some(n);
            }
        }
        bouncy
    }

    /// Moves a scroll node with the finger by `delta` screen px; past an edge it stretches
    /// (bounce) or stops.
    fn pan_by(&mut self, id: u32, delta: [f32; 2]) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        let Some((pos, max)) = self.scroll_now(id) else {
            return;
        };
        let axes = self.scroll_axes(slot);
        let rtl = self.scroll_rtl(slot);
        let bounce = self.bounces(slot);
        let view = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.content(id))
            .map_or([0.0; 2], |c| [c.width, c.height]);
        let mut stretch = self
            .scroll_input
            .stretch
            .get(&id)
            .copied()
            .unwrap_or([0.0; 2]);
        let mut to = pos;
        for i in 0..2 {
            if !axes[i] || !delta[i].is_finite() {
                continue;
            }
            let d = if i == 0 && rtl { delta[i] } else { -delta[i] };
            // a stretched edge gives way first
            // the stretch shows a share of the pull: the pull itself builds up
            let want = pos[i] + stretch[i] / RUBBER + d;
            let clamped = want.clamp(0.0, max[i]);
            to[i] = clamped;
            stretch[i] = if bounce {
                let limit = view[i] / 4.0;
                ((want - clamped) * RUBBER).clamp(-limit, limit)
            } else {
                0.0
            };
        }
        self.scroll_stop(id);
        self.set_stretch(slot, id, stretch);
        self.scroll_to_now(slot, id, to);
    }

    fn set_stretch(&mut self, slot: Slot, id: u32, stretch: [f32; 2]) {
        let old = self
            .scroll_input
            .stretch
            .get(&id)
            .copied()
            .unwrap_or([0.0; 2]);
        if stretch.iter().all(|s| s.abs() < STRETCH_REST) {
            self.scroll_input.stretch.remove(&id);
        } else {
            self.scroll_input.stretch.insert(id, stretch);
        }
        if old.map(f32::to_bits) != stretch.map(f32::to_bits) {
            self.layout_paint(slot);
        }
    }

    /// How far a scroll node's content is pulled past its edge, in position px (the scene
    /// shifts the children the other way).
    pub(super) fn stretch_of(&self, id: u32) -> [f32; 2] {
        self.scroll_input
            .stretch
            .get(&id)
            .copied()
            .unwrap_or([0.0; 2])
    }

    /// Advances flings, springs stretched edges back and snaps after wheel gestures.
    pub(super) fn tick_scroll_input(&mut self) {
        if !self.scroll_input.active() {
            self.scroll_input.last_tick = None;
            return;
        }
        let now = self.now_ms();
        let dt = self
            .scroll_input
            .last_tick
            .map_or(0.0, |t| (now - t).max(0.0));
        self.scroll_input.last_tick = Some(now);
        // a wheel gesture ended: snap
        if let Some((id, at)) = self.scroll_input.snap_after_wheel
            && now - at > super::scroll::GESTURE_MS
        {
            self.scroll_input.snap_after_wheel = None;
            self.snap(id, None);
        }
        let mut flings: Vec<(u32, [f32; 2])> = self
            .scroll_input
            .flings
            .iter()
            .map(|(k, v)| (*k, *v))
            .collect();
        flings.sort_unstable_by_key(|(k, _)| *k);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a decay factor between 0 and 1"
        )]
        let decay = (-dt / FLING_DECAY_MS).exp() as f32;
        #[expect(clippy::cast_possible_truncation, reason = "frame times are small")]
        let secs = (dt / 1000.0) as f32;
        for (id, v) in flings {
            let (Some(slot), Some((pos, max))) = (self.nodes.slot(NodeId(id)), self.scroll_now(id))
            else {
                self.scroll_input.flings.remove(&id);
                continue;
            };
            let bounce = self.bounces(slot);
            let mut v = v.map(|c| c * decay);
            let mut to = pos;
            let mut stretch = self.stretch_of(id);
            let axes = self.scroll_axes(slot);
            let view = self.view_of(id);
            for i in 0..2 {
                if !axes[i] {
                    v[i] = 0.0;
                    continue;
                }
                let want = pos[i] + v[i] * secs;
                to[i] = want.clamp(0.0, max[i]);
                if to[i].to_bits() != want.to_bits() {
                    // the edge: a bouncing node takes the rest of the speed as a stretch
                    if bounce {
                        let limit = (view[i] / 4.0).min(60.0);
                        stretch[i] = (v[i] * 0.03).clamp(-limit, limit);
                    }
                    v[i] = 0.0;
                }
            }
            self.scroll_to_now(slot, id, to);
            self.set_stretch(slot, id, stretch);
            if v.iter().all(|c| c.abs() < FLING_STOP) {
                self.scroll_input.flings.remove(&id);
                self.snap(id, None);
            } else {
                self.scroll_input.flings.insert(id, v);
            }
        }
        // stretched edges spring back when no finger holds them
        let held: Vec<u32> = self
            .scroll_input
            .pans
            .values()
            .filter_map(|p| p.node)
            .collect();
        let mut stretched: Vec<(u32, [f32; 2])> = self
            .scroll_input
            .stretch
            .iter()
            .filter(|(k, _)| !held.contains(k) && !self.scroll_input.flings.contains_key(k))
            .map(|(k, v)| (*k, *v))
            .collect();
        stretched.sort_unstable_by_key(|(k, _)| *k);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a decay factor between 0 and 1"
        )]
        let back = (-dt / STRETCH_DECAY_MS).exp() as f32;
        for (id, s) in stretched {
            match self.nodes.slot(NodeId(id)) {
                Some(slot) => self.set_stretch(slot, id, s.map(|c| c * back)),
                None => {
                    self.scroll_input.stretch.remove(&id);
                }
            }
        }
    }

    /// A wheel gesture moved a scroll node: with `scroll_snap` it snaps once the gesture ends.
    pub(super) fn wheel_moved(&mut self, slot: Slot, id: u32) {
        if self.words(slot, prop::SCROLL_SNAP)[0] != scroll_snap::NONE {
            self.scroll_input.snap_after_wheel = Some((id, self.now_ms()));
        }
    }

    /// `scroll_snap` (spec 07): moves a scroll node to the snap point of the child nearest
    /// to its position (or to `aim`).
    pub(super) fn snap(&mut self, id: u32, aim: Option<[f32; 2]>) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        let mode = self.words(slot, prop::SCROLL_SNAP)[0];
        if mode == scroll_snap::NONE {
            return;
        }
        let Some(target) = self.snap_target(slot, id, mode, aim) else {
            return;
        };
        let behavior = if self.reduce_motion {
            scroll_behavior::INSTANT
        } else {
            scroll_behavior::SMOOTH
        };
        self.scroll_by_behavior(slot, id, target, behavior);
    }

    /// The snap position nearest to `aim` (default: the current position).
    pub(super) fn snap_target(
        &self,
        slot: Slot,
        id: u32,
        mode: u32,
        aim: Option<[f32; 2]>,
    ) -> Option<[f32; 2]> {
        let layout = self.layout.get().and_then(Option::as_ref)?;
        let (pos, max) = layout.scroll(id)?;
        let content = layout.content(id)?;
        // the position this batch moved to, not the one of the last layout
        let aim = aim.unwrap_or_else(|| self.scroll_now(id).map_or(pos, |(p, _)| p));
        let axes = self.scroll_axes(slot);
        let rtl = self.scroll_rtl(slot);
        let mut best = [None::<f32>; 2];
        for kid in self.nodes.children(slot) {
            let Some(r) = layout.rect(self.nodes.id(kid).0) else {
                continue;
            };
            for i in 0..2 {
                if !axes[i] {
                    continue;
                }
                // where the child starts in the content, counted along the scroll direction
                let (start, len, view) = if i == 1 {
                    (r.y - content.y + pos[1], r.height, content.height)
                } else if rtl {
                    (
                        content.x + content.width - (r.x + r.width) + pos[0],
                        r.width,
                        content.width,
                    )
                } else {
                    (r.x - content.x + pos[0], r.width, content.width)
                };
                let point = match mode {
                    scroll_snap::CENTER => start + len / 2.0 - view / 2.0,
                    scroll_snap::END => start + len - view,
                    _ => start,
                }
                .clamp(0.0, max[i]);
                if best[i].is_none_or(|b| (point - aim[i]).abs() < (b - aim[i]).abs()) {
                    best[i] = Some(point);
                }
            }
        }
        if best.iter().all(Option::is_none) {
            return None;
        }
        Some([best[0].unwrap_or(pos[0]), best[1].unwrap_or(pos[1])])
    }

    /// The pointers that drag a thumb or pan.
    pub(super) fn scroll_pointers(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.scroll_input.pans.keys().copied().collect();
        ids.extend(self.scroll_input.thumb.map(|d| d.pointer));
        ids
    }

    /// The scroll node pointer `id` drags the thumb of or pans.
    pub(super) fn scroll_held_node(&self, id: u32) -> Option<u32> {
        self.scroll_input
            .thumb
            .filter(|d| d.pointer == id)
            .map(|d| d.node)
            .or_else(|| self.scroll_input.pans.get(&id).and_then(|p| p.node))
    }

    /// Ends the thumb drag or pan of pointer `id` where it is; the node snaps (spec 16.6: its
    /// window became blocked).
    pub(super) fn scroll_release(&mut self, id: u32) {
        if let Some(drag) = self.scroll_input.thumb.filter(|d| d.pointer == id) {
            self.scroll_input.thumb = None;
            self.snap(drag.node, None);
        }
        if let Some(node) = self.scroll_input.pans.remove(&id).and_then(|p| p.node) {
            self.snap(node, None);
        }
    }

    /// Whether pointer `id` drags a thumb or pans: the title bar leaves it alone.
    pub(super) fn scroll_held(&self, id: u32) -> bool {
        self.scroll_input.thumb.is_some_and(|d| d.pointer == id)
            || self
                .scroll_input
                .pans
                .get(&id)
                .is_some_and(|p| p.node.is_some())
    }

    /// The size of a scroll node's content box.
    fn view_of(&self, id: u32) -> [f32; 2] {
        self.layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.content(id))
            .map_or([0.0; 2], |c| [c.width, c.height])
    }

    /// Stops what moves a scroll node on its own (a fling or a smooth scroll).
    fn scroll_stop(&mut self, id: u32) {
        self.scroll_input.flings.remove(&id);
        self.stop_smooth(id);
    }

    /// Forgets a destroyed node.
    /// A touch became a drag (spec 13.5): it pans no more.
    pub(super) fn scroll_pan_forget(&mut self, pointer: u32) {
        self.scroll_input.pans.remove(&pointer);
    }

    pub(super) fn scroll_input_removed(&mut self, id: u32) {
        let si = &mut self.scroll_input;
        si.flings.remove(&id);
        si.stretch.remove(&id);
        if si.thumb.is_some_and(|d| d.node == id) {
            si.thumb = None;
        }
        if si.snap_after_wheel.is_some_and(|(n, _)| n == id) {
            si.snap_after_wheel = None;
        }
        for pan in si.pans.values_mut() {
            if pan.node == Some(id) {
                pan.node = None;
            }
        }
    }
}

/// The velocity of the last `VELOCITY_MS` of samples, in px per second.
fn velocity(samples: &[(f64, [f32; 2])], now: f64) -> [f32; 2] {
    let recent: Vec<&(f64, [f32; 2])> = samples
        .iter()
        .filter(|(t, _)| now - t <= VELOCITY_MS)
        .collect();
    let (Some(first), Some(last)) = (recent.first(), recent.last()) else {
        return [0.0; 2];
    };
    let dt = last.0 - first.0;
    if dt <= 0.0 {
        return [0.0; 2];
    }
    #[expect(clippy::cast_possible_truncation, reason = "sample spans are small")]
    let secs = (dt / 1000.0) as f32;
    // far-off coordinates give no endless speed (rule N6)
    [
        (last.1[0] - first.1[0]) / secs,
        (last.1[1] - first.1[1]) / secs,
    ]
    .map(|v| {
        if v.is_finite() {
            v.clamp(-MAX_SPEED, MAX_SPEED)
        } else {
            0.0
        }
    })
}
