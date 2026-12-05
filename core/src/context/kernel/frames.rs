//! `FRAME` events (spec 08.6, 10.5): while a window's `frame_events` is true, one `FRAME` per
//! display refresh before rendering, and the window keeps being drawn (spec 10.3).

use super::Kernel;
use crate::context::events::Event;
use crate::nodes::IdMap;
use crate::schema::{NodeId, event_type, prop};

/// The display interval the core paces `FRAME` with: the frame loop's own (60 Hz).
const FRAME_MS: f64 = 16.0;
/// A wake-up this much before the interval ends still counts as the next refresh.
const EARLY_MS: f64 = 1.0;

/// The last `FRAME` of each window with `frame_events`.
#[derive(Clone, Copy, Debug)]
struct Last {
    /// Kernel clock time of the last `FRAME`, ms.
    at_ms: f64,
    /// Its frame number; the first `FRAME` after `frame_events` became true is 0.
    number: u32,
}

/// `FRAME` state per window.
#[derive(Clone, Debug, Default)]
pub(super) struct FrameEvents {
    last: IdMap<u32, Last>,
}

impl Kernel {
    /// The shown windows with `frame_events` set, in ID order.
    fn frame_windows(&self) -> Vec<u32> {
        self.windows
            .keys()
            .copied()
            .filter(|&id| {
                self.is_shown(id)
                    && self
                        .nodes
                        .slot(NodeId(id))
                        .is_some_and(|s| self.words(s, prop::FRAME_EVENTS)[0] != 0)
            })
            .collect()
    }

    /// Whether frames must keep coming for `FRAME` events (spec 10.3).
    pub(super) fn frame_events_on(&self) -> bool {
        !self.frame_windows().is_empty()
    }

    /// Stage 1: `FRAME` to every window with `frame_events` whose next refresh is due, with
    /// the timestamp in µs, the ms since its last `FRAME` and the frame number (spec 08.6).
    pub fn tick_frames(&mut self) {
        let windows = self.frame_windows();
        // a window that stopped asking starts again at frame 0
        self.frame_events.last.retain(|id, _| windows.contains(id));
        if windows.is_empty() {
            return;
        }
        let now = self.now_ms();
        for id in windows {
            let last = self.frame_events.last.get(&id).copied();
            let (since, number) = match last {
                Some(l) if now - l.at_ms < FRAME_MS - EARLY_MS => continue,
                Some(l) => (now - l.at_ms, l.number.wrapping_add(1)),
                None => (0.0, 0),
            };
            self.frame_events
                .last
                .insert(id, Last { at_ms: now, number });
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the clock is never negative; µs fit u64 for 500,000 years"
            )]
            let micros = (now.max(0.0) * 1000.0) as u64;
            let mut e = Event::new(event_type::FRAME);
            e.node = id;
            e.node_bound = true;
            e.a = u32::try_from(micros & 0xFFFF_FFFF).unwrap_or(0);
            e.b = u32::try_from(micros >> 32).unwrap_or(u32::MAX);
            #[expect(clippy::cast_possible_truncation, reason = "a frame interval fits f32")]
            let since = since as f32;
            e.v = [since.to_bits(), number, 0, 0];
            self.events.push(e);
            // spec 10.3: a window with `frame_events` is drawn every frame
            self.repaint.insert(id);
        }
    }
}
