//! Scrolling of `scroll` nodes (spec 11, 13.2, 06 `SCROLL_TO` / `SCROLL_INTO_VIEW`, 08
//! `SCROLL`, 09 `scroll_state`): the position the kernel wants, wheel input, smooth scrolling
//! and the reports after layout. Layout clamps the position and moves the children.

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::Event;
use crate::nodes::{IdMap, Slot};
use crate::parser::Record;
use crate::schema::enums::{easing, event_mask, scroll_align, scroll_axis, scroll_behavior};
use crate::schema::{NodeId, NodeType, event_type, prop};
use crate::style::anim::Curve;

/// Length of a smooth scroll (`ScrollBehavior smooth`).
const SMOOTH_MS: f64 = 200.0;

/// Wheel events this close together are one gesture: it stays with the scroll node that took
/// it and is not handed outward at its edge (spec 13.2).
const GESTURE_MS: f64 = 300.0;

/// A smooth scroll in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Smooth {
    from: [f32; 2],
    to: [f32; 2],
    start_ms: f64,
}

/// Scroll state of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct ScrollState {
    /// The wanted position per scroll node, once something moved it.
    pos: IdMap<u32, [f32; 2]>,
    /// The position last reported with `SCROLL`.
    reported: IdMap<u32, [f32; 2]>,
    /// Smooth scrolls running.
    smooth: IdMap<u32, Smooth>,
    /// Whether the node sat at its end on each axis after the last layout (`stick_to_end`).
    at_end: IdMap<u32, [bool; 2]>,
    /// `SCROLL_INTO_VIEW` waiting for this frame's layout: node, behavior, align.
    into_view: Vec<(u32, u32, u32)>,
    /// The scroll node the current wheel gesture belongs to, and when it last scrolled.
    latched: Option<(u32, f64)>,
    /// The row range last reported with `VISIBLE_RANGE` per virtual list.
    ranges: IdMap<u32, (u32, u32)>,
}

impl ScrollState {
    /// Whether frames must keep coming for smooth scrolling.
    pub(super) fn active(&self) -> bool {
        !self.smooth.is_empty()
    }
}

impl Kernel {
    fn is_scroll(&self, slot: Slot) -> bool {
        self.nodes.node_type(slot) == Some(NodeType::Scroll)
    }

    /// Which axes a scroll node scrolls: `[x, y]`.
    fn scroll_axes(&self, slot: Slot) -> [bool; 2] {
        match self.words(slot, prop::SCROLL_AXIS)[0] {
            scroll_axis::HORIZONTAL => [true, false],
            scroll_axis::BOTH => [true, true],
            _ => [false, true],
        }
    }

    /// The position layout should use (spec 11): what the kernel wants, else `scroll_offset`;
    /// zero on axes the node does not scroll; infinite (the end) while `stick_to_end` holds.
    pub(super) fn scroll_wanted(&self, id: u32) -> Option<[f32; 2]> {
        let slot = self.nodes.slot(NodeId(id))?;
        if !self.is_scroll(slot) {
            return None;
        }
        let axes = self.scroll_axes(slot);
        let mut pos = self.scroll.pos.get(&id).copied().unwrap_or_else(|| {
            let w = self.words(slot, prop::SCROLL_OFFSET);
            [f32::from_bits(w[0]), f32::from_bits(w[1])]
        });
        // a smooth scroll leads; it may be leaving the end
        let stick =
            self.words(slot, prop::STICK_TO_END)[0] != 0 && !self.scroll.smooth.contains_key(&id);
        let at_end = self.scroll.at_end.get(&id).copied().unwrap_or([false; 2]);
        for i in 0..2 {
            if !axes[i] {
                pos[i] = 0.0;
            } else if stick && at_end[i] {
                pos[i] = f32::INFINITY;
            }
        }
        Some(pos)
    }

    /// Moves a scroll node to `pos` (layout clamps it) and lays it out again.
    fn scroll_to_now(&mut self, slot: Slot, id: u32, pos: [f32; 2]) {
        self.scroll.pos.insert(id, pos);
        // leaving the end by hand ends `stick_to_end` until the end is reached again
        if let Some((_, max)) = self.layout_scroll(id) {
            let at_end = [pos[0] >= max[0] - 0.5, pos[1] >= max[1] - 0.5];
            self.scroll.at_end.insert(id, at_end);
        }
        self.layout_touch(slot, Some(prop::SCROLL_OFFSET));
    }

    /// The clamped position and maximum of a scroll node from the last layout pass.
    fn layout_scroll(&self, id: u32) -> Option<([f32; 2], [f32; 2])> {
        self.layout.get()?.as_ref()?.scroll(id)
    }

    /// `SET` of `scroll_offset`: jumps at once (spec 07, Scroll group).
    pub(super) fn scroll_offset_set(&mut self, slot: Slot, value: [u32; 4]) {
        if !self.is_scroll(slot) {
            return;
        }
        let id = self.nodes.id(slot).0;
        self.scroll.smooth.remove(&id);
        self.scroll_to_now(
            slot,
            id,
            [f32::from_bits(value[0]), f32::from_bits(value[1])],
        );
    }

    /// A wheel turn over `path` (deepest first): the innermost scroll node that can still move
    /// that way consumes it (spec 08 `WHEEL`). A positive delta points to the top and left, as
    /// the platforms report it.
    pub(super) fn scroll_wheel(&mut self, path: &[u32], delta: [f32; 2]) -> bool {
        let now = self.now_ms();
        // a gesture stays with its scroll node, even at the edge (spec 13.2)
        if let Some((id, at)) = self.scroll.latched
            && now - at <= GESTURE_MS
            && path.contains(&id)
        {
            self.scroll.latched = Some((id, now));
            if let Some(slot) = self.nodes.slot(NodeId(id)) {
                self.wheel_on(slot, id, delta);
            }
            return true;
        }
        self.scroll.latched = None;
        for &id in path {
            let Some(slot) = self.nodes.slot(NodeId(id)) else {
                continue;
            };
            if !self.is_scroll(slot) || self.disabled(slot) {
                continue;
            }
            if self.wheel_on(slot, id, delta) {
                self.scroll.latched = Some((id, now));
                return true;
            }
        }
        false
    }

    /// Moves one scroll node by a wheel delta; false when it cannot move that way.
    fn wheel_on(&mut self, slot: Slot, id: u32, delta: [f32; 2]) -> bool {
        {
            let Some((pos, max)) = self.layout_scroll(id) else {
                return false;
            };
            let axes = self.scroll_axes(slot);
            let mut next = pos;
            for i in 0..2 {
                if axes[i] && delta[i].is_finite() {
                    next[i] = (pos[i] - delta[i]).clamp(0.0, max[i]);
                }
            }
            if next.map(f32::to_bits) != pos.map(f32::to_bits) {
                self.scroll.smooth.remove(&id);
                self.scroll_to_now(slot, id, next);
                return true;
            }
        }
        false
    }

    /// `SCROLL_TO` (spec 06): clamped to the valid range; smooth scrolls over 200 ms.
    pub(super) fn scroll_to(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if !self.is_scroll(slot) {
            return Err(diag(
                D::WrongNodeType,
                r.node,
                format!("node {}: SCROLL_TO needs a scroll node", r.node),
            ));
        }
        let target = [r.v_f32(0), r.v_f32(1)];
        self.scroll_by_behavior(slot, r.node, target, r.a);
        Ok(())
    }

    fn scroll_by_behavior(&mut self, slot: Slot, id: u32, target: [f32; 2], behavior: u32) {
        // layout clamps against the content of this frame (it may have just grown); only
        // what no content can make valid is dropped here
        let clamped = target.map(|v| if v.is_nan() { 0.0 } else { v.max(0.0) });
        if behavior == scroll_behavior::SMOOTH {
            let from = self.layout_scroll(id).map_or([0.0; 2], |(pos, _)| pos);
            let start_ms = self.now_ms();
            self.scroll.smooth.insert(
                id,
                Smooth {
                    from,
                    to: clamped,
                    start_ms,
                },
            );
        } else {
            self.scroll.smooth.remove(&id);
            self.scroll_to_now(slot, id, clamped);
        }
    }

    /// `SCROLL_INTO_VIEW` (spec 06): every enclosing scroll node moves so the node is visible,
    /// aligned per `ScrollAlign`.
    pub(super) fn scroll_into_view(&mut self, r: Record) -> Result<(), Diagnostic> {
        self.slot(r.node)?;
        // the node may be new in this batch: it is placed after this frame's layout
        self.scroll.into_view.push((r.node, r.a, r.b));
        Ok(())
    }

    /// Runs the `SCROLL_INTO_VIEW` commands of this frame after its layout; true when one
    /// moved something, so layout runs again.
    pub(super) fn reveal_after_layout(&mut self) -> bool {
        let pending = std::mem::take(&mut self.scroll.into_view);
        let mut moved = false;
        for (node, behavior, align) in pending {
            moved |= self.reveal_now(node, behavior, align);
        }
        moved
    }

    fn reveal_now(&mut self, node: u32, behavior: u32, align: u32) -> bool {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return false;
        };
        let Some(layout) = self.layout.get().and_then(Option::as_ref) else {
            return false;
        };
        let Some(mut target) = layout.rect(node) else {
            return false;
        };
        let mut moves = Vec::new();
        let mut cur = self.nodes.parent(slot);
        while let Some(s) = cur {
            let id = self.nodes.id(s).0;
            if self.is_scroll(s)
                && let (Some(view), Some((pos, max))) = (layout.content(id), layout.scroll(id))
            {
                let axes = self.scroll_axes(s);
                let along = |start: f32, len: f32, vstart: f32, vlen: f32| match align {
                    scroll_align::START => start - vstart,
                    scroll_align::CENTER => (start + len / 2.0) - (vstart + vlen / 2.0),
                    scroll_align::END => (start + len) - (vstart + vlen),
                    // nearest: only as far as needed, the start first when it does not fit
                    _ if start < vstart || len > vlen => start - vstart,
                    _ if start + len > vstart + vlen => (start + len) - (vstart + vlen),
                    _ => 0.0,
                };
                let delta = [
                    along(target.x, target.width, view.x, view.width),
                    along(target.y, target.height, view.y, view.height),
                ];
                let mut next = pos;
                for i in 0..2 {
                    if axes[i] {
                        next[i] = (pos[i] + delta[i]).clamp(0.0, max[i]);
                    }
                }
                // the node moves with the content of this scroll node
                target.x -= next[0] - pos[0];
                target.y -= next[1] - pos[1];
                moves.push((s, id, next));
            }
            cur = self.nodes.parent(s);
        }
        let moved = !moves.is_empty();
        for (s, id, next) in moves {
            self.scroll_by_behavior(s, id, next, behavior);
        }
        moved
    }

    /// Advances smooth scrolls to the time of this frame.
    pub fn tick_scroll(&mut self) {
        if self.scroll.smooth.is_empty() {
            return;
        }
        let now = self.now_ms();
        let curve = Curve {
            easing: easing::STANDARD,
            params: [0.0; 4],
        };
        let mut ids: Vec<u32> = self.scroll.smooth.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let (Some(s), Some(slot)) = (
                self.scroll.smooth.get(&id).copied(),
                self.nodes.slot(NodeId(id)),
            ) else {
                self.scroll.smooth.remove(&id);
                continue;
            };
            let t = ((now - s.start_ms) / SMOOTH_MS).clamp(0.0, 1.0);
            let k = curve.ease(t);
            // the target as far as the content of the last layout reaches
            let s = match self.layout_scroll(id) {
                Some((_, max)) => Smooth {
                    to: [s.to[0].min(max[0]), s.to[1].min(max[1])],
                    ..s
                },
                None => s,
            };
            #[expect(
                clippy::cast_possible_truncation,
                reason = "positions lie between two f32 values"
            )]
            let pos = [0, 1].map(|i| {
                (f64::from(s.from[i]) + (f64::from(s.to[i]) - f64::from(s.from[i])) * k) as f32
            });
            if t >= 1.0 {
                self.scroll.smooth.remove(&id);
            }
            // leaving the end ends stick_to_end, as with every other move
            if let Some((_, max)) = self.layout_scroll(id) {
                let at_end = [pos[0] >= max[0] - 0.5, pos[1] >= max[1] - 0.5];
                self.scroll.at_end.insert(id, at_end);
            }
            self.scroll.pos.insert(id, pos);
            self.layout_touch(slot, Some(prop::SCROLL_OFFSET));
        }
    }

    /// After layout: takes over the clamped positions, remembers whether each node sits at
    /// its end and reports changed positions with `SCROLL` (spec 08, at most once per frame).
    pub(super) fn scroll_after_layout(&mut self) {
        let Some(layout) = self.layout.get().and_then(Option::as_ref) else {
            return;
        };
        let mut ids: Vec<u32> = layout.scroll_nodes().collect();
        ids.sort_unstable();
        let mut reports = Vec::new();
        for id in ids {
            let Some((pos, max)) = layout.scroll(id) else {
                continue;
            };
            reports.push((id, pos, max));
        }
        for (id, pos, max) in reports {
            if let Some(s) = self.scroll.smooth.get_mut(&id) {
                // scroll anchoring moved the content: the smooth scroll moves with it
                let shift = self
                    .layout
                    .get()
                    .and_then(Option::as_ref)
                    .map_or(0.0, |l| l.anchor_shift(id));
                s.from[1] += shift;
                s.to[1] += shift;
            } else {
                self.scroll.pos.insert(id, pos);
            }
            self.scroll
                .at_end
                .insert(id, [pos[0] >= max[0] - 0.5, pos[1] >= max[1] - 0.5]);
            let before = self.scroll.reported.insert(id, pos).unwrap_or([0.0; 2]);
            let wants = self
                .nodes
                .slot(NodeId(id))
                .is_some_and(|s| self.words(s, prop::EVENTS)[0] & event_mask::SCROLL != 0);
            if before.map(f32::to_bits) != pos.map(f32::to_bits) && wants {
                let mut e = Event::new(event_type::SCROLL);
                e.node = id;
                e.node_bound = true;
                e.v = [pos[0], pos[1], max[0], max[1]].map(f32::to_bits);
                self.events.push(e);
            }
        }
        self.report_ranges();
    }

    /// The settings of a vertical virtual list (spec 11.9); horizontal ones are not virtual
    /// yet (docs/implementation-status.md).
    pub(super) fn virtual_spec(&self, id: u32) -> Option<crate::layout::VirtualSpec> {
        let slot = self.nodes.slot(NodeId(id))?;
        if !self.is_scroll(slot) || self.scroll_axes(slot) != [false, true] {
            return None;
        }
        let count = self.words(slot, prop::VIRTUAL_COUNT)[0];
        (count > 0).then(|| crate::layout::VirtualSpec {
            count,
            first: self.words(slot, prop::VIRTUAL_FIRST_INDEX)[0],
            // rows of no size would put every row at the same offset
            estimate: {
                let e = f32::from_bits(self.words(slot, prop::VIRTUAL_ESTIMATED_SIZE)[0]);
                if e.is_finite() { e.max(1.0) } else { 1.0 }
            },
            overscan: self.words(slot, prop::VIRTUAL_OVERSCAN)[0],
            anchoring: self.words(slot, prop::SCROLL_ANCHORING)[0] != 0,
        })
    }

    /// `RESET` of `virtual_count` drops the measured row sizes (spec 11.9).
    pub(super) fn virtual_reset(&mut self, id: u32) {
        if let Some(Some(layout)) = self.layout.get_mut() {
            layout.virtual_reset(id);
        }
        self.scroll.ranges.remove(&id);
    }

    /// `VISIBLE_RANGE` when the rows a virtual list needs changed (spec 08, 11.9).
    fn report_ranges(&mut self) {
        let Some(layout) = self.layout.get().and_then(Option::as_ref) else {
            return;
        };
        let mut ranges: Vec<(u32, (u32, u32))> = layout
            .virtual_nodes()
            .filter_map(|id| layout.visible_range(id).map(|r| (id, r)))
            .collect();
        ranges.sort_unstable();
        for (id, range) in ranges {
            if self.scroll.ranges.insert(id, range) != Some(range) {
                let mut e = Event::new(event_type::VISIBLE_RANGE);
                e.node = id;
                e.node_bound = true;
                e.a = range.0;
                e.b = range.1;
                self.events.push(e);
            }
        }
    }

    /// `scroll_state` (spec 09.3): position and maximum.
    pub(super) fn scroll_state_of(&self, id: u32) -> Option<[u32; 4]> {
        let (pos, max) = self.layout_scroll(id)?;
        Some([pos[0], pos[1], max[0], max[1]].map(f32::to_bits))
    }

    /// Forgets a destroyed node.
    pub(super) fn scroll_removed(&mut self, id: u32) {
        self.scroll.pos.remove(&id);
        self.scroll.reported.remove(&id);
        self.scroll.smooth.remove(&id);
        self.scroll.at_end.remove(&id);
        self.scroll.ranges.remove(&id);
    }

    /// The scroll state, for a `STRICT` snapshot.
    pub(super) fn scroll_snapshot(&self) -> ScrollState {
        self.scroll.clone()
    }

    /// Restores a `STRICT` snapshot.
    pub(super) fn scroll_restore(&mut self, saved: ScrollState) {
        self.scroll = saved;
    }
}
