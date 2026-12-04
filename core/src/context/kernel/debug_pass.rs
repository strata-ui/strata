//! The visual debug aids of `DEBUG_SET` (spec 06): layout outlines (bit 0), tinted repaints
//! (bit 1), the performance overlay (bit 3) and the focus path (bit 4). They are drawn above
//! everything else of a window and never take input.

use super::Kernel;
use crate::layout::{Layout, Rect};
use crate::scene::{Color, Item, Shape};
use crate::schema::NodeId;

/// `DEBUG_SET` bit 0: outlines of every laid-out node.
pub(super) const OUTLINES: u32 = 1 << 0;
/// `DEBUG_SET` bit 1: each repaint tints the window in the next color.
pub(super) const REPAINTS: u32 = 1 << 1;
/// `DEBUG_SET` bit 3: frame times per stage.
pub(super) const PERFORMANCE: u32 = 1 << 3;
/// `DEBUG_SET` bit 4: the focused node and its ancestors.
pub(super) const FOCUS_PATH: u32 = 1 << 4;

/// Outline colors by depth.
const DEPTH_COLORS: [Color; 4] = [
    [0.9, 0.1, 0.6, 0.7],
    [0.1, 0.5, 0.9, 0.7],
    [0.1, 0.7, 0.3, 0.7],
    [0.9, 0.6, 0.1, 0.7],
];
/// Repaint tints, one per repaint in turn.
const TINTS: [Color; 3] = [
    [1.0, 0.0, 0.0, 0.15],
    [0.0, 1.0, 0.0, 0.15],
    [0.0, 0.0, 1.0, 0.15],
];
/// The performance panel's background and its bar colors (fast, slow, too slow).
const PANEL: Color = [0.0, 0.0, 0.0, 0.75];
const FAST: Color = [0.2, 0.8, 0.3, 1.0];
const SLOW: Color = [0.95, 0.75, 0.1, 1.0];
const TOO_SLOW: Color = [0.9, 0.2, 0.2, 1.0];
/// The focus path: ancestors and the focused node.
const PATH: Color = [1.0, 0.55, 0.0, 0.9];
const FOCUSED: Color = [1.0, 0.0, 0.0, 1.0];
/// The node the Inspector selected.
const SELECTED: Color = [0.0, 0.75, 0.9, 1.0];
/// A frame stage of one display interval at 60 Hz fills a bar.
const BUDGET_MS: f32 = 16.0;

fn square(r: Rect) -> Shape {
    Shape {
        rect: r,
        radii: [[0.0; 2]; 4],
    }
}

/// The outlines a scene draws with its nodes (`DEBUG_SET` bits 0 and 4).
#[derive(Clone, Debug, Default)]
pub(super) struct Outlines {
    /// Bit 0: every laid-out node, colored by depth.
    all: bool,
    /// Bit 4: the focused node first, then its ancestors.
    path: Vec<u32>,
    /// The node the Inspector selected (spec 27.4 layout overlay).
    selected: Option<u32>,
}

impl Outlines {
    /// The outlines of one node: its depth color, then its place on the focus path.
    pub(super) fn of(&self, id: u32, depth: usize) -> Vec<(Color, f32)> {
        let mut out = Vec::new();
        if self.all {
            out.push((DEPTH_COLORS[depth % DEPTH_COLORS.len()], 1.0));
        }
        match self.path.iter().position(|n| *n == id) {
            Some(0) => out.push((FOCUSED, 2.0)),
            Some(_) => out.push((PATH, 1.0)),
            None => {}
        }
        if self.selected == Some(id) {
            out.push((SELECTED, 2.0));
        }
        out
    }
}

/// What the debug aids keep between frames.
#[derive(Clone, Debug, Default)]
pub(super) struct DebugState {
    /// Repaints per window, for the tint.
    repaints: crate::nodes::IdMap<u32, usize>,
    /// The last frame's time per stage in ms, in frame order.
    pub(super) stages: Vec<(String, f32)>,
}

impl Kernel {
    /// Whether the performance overlay wants the frame stages timed.
    #[must_use]
    pub fn wants_stage_times(&self) -> bool {
        self.debug_flags & PERFORMANCE != 0 || self.inspector.wanted
    }

    /// The time of each frame stage, for the performance overlay. The stages up to layout
    /// are this frame's, scene and render the frame before's. With the manual clock (bit 5)
    /// they count as 0 ms, so headless frames stay the same from run to run.
    pub fn set_stage_times(&mut self, mut stages: Vec<(String, f32)>) {
        if self.debug_flags & super::MANUAL_CLOCK != 0 {
            for (_, ms) in &mut stages {
                *ms = 0.0;
            }
        }
        self.debug.stages = stages;
    }

    /// `DEBUG_SET`: new flags; every window shows the change.
    pub(super) fn debug_set(&mut self, flags: u32) {
        let visual = OUTLINES | REPAINTS | PERFORMANCE | FOCUS_PATH;
        if (self.debug_flags ^ flags) & visual != 0 {
            self.repaint.extend(self.windows.keys().copied());
        }
        self.debug_flags = flags;
    }

    /// The debug aids of one window drawn above its content and overlays: the repaint tint
    /// and the performance panel. Outlines and the focus path come with each node instead
    /// ([`Outlines`]), inside its transform and clip.
    pub(super) fn debug_items(&mut self, window: u32, layout: &Layout) -> Vec<Item> {
        let flags = self.debug_flags;
        let mut items = Vec::new();
        if flags & REPAINTS != 0
            && let Some(rect) = layout.rect(window)
        {
            let count = self.debug.repaints.entry(window).or_insert(0);
            items.push(Item::Fill(square(rect), TINTS[*count % TINTS.len()]));
            *count += 1;
        }
        if flags & PERFORMANCE != 0 {
            self.performance_items(&mut items);
        }
        items
    }

    /// What the outlines of one window's scene mark.
    pub(super) fn debug_outlines_of(&self, window: u32) -> Outlines {
        let mut path = Vec::new();
        if self.debug_flags & FOCUS_PATH != 0 {
            let mut cur = self
                .focus_of_window(window)
                .and_then(|f| self.nodes.slot(NodeId(f)));
            while let Some(slot) = cur {
                path.push(self.nodes.id(slot).0);
                cur = self.nodes.parent(slot);
            }
        }
        Outlines {
            all: self.debug_flags & OUTLINES != 0,
            path,
            selected: self.inspector.selected,
        }
    }

    /// While the performance overlay is on, every window draws every frame.
    pub(super) fn debug_keep_drawing(&mut self) {
        if self.debug_flags & PERFORMANCE != 0 {
            self.repaint.extend(self.windows.keys().copied());
        }
    }

    /// Whether the debug aids need frames without other changes (the performance overlay).
    pub(super) fn debug_animating(&self) -> bool {
        self.debug_flags & PERFORMANCE != 0 || self.inspector_waiting()
    }

    /// A window is gone: its repaint count too.
    pub(super) fn debug_window_closed(&mut self, window: u32) {
        self.debug.repaints.remove(&window);
    }

    /// A panel at the top left with one bar per frame stage, as long as its share of 16 ms.
    fn performance_items(&self, items: &mut Vec<Item>) {
        let stages = &self.debug.stages;
        #[expect(clippy::cast_precision_loss, reason = "a handful of stages")]
        let height = 8.0 + 10.0 * stages.len().max(1) as f32;
        items.push(Item::Fill(
            square(Rect {
                x: 8.0,
                y: 8.0,
                width: 160.0,
                height,
            }),
            PANEL,
        ));
        for (i, (_, ms)) in stages.iter().enumerate() {
            let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
            let color = if ms < BUDGET_MS / 2.0 {
                FAST
            } else if ms < BUDGET_MS {
                SLOW
            } else {
                TOO_SLOW
            };
            #[expect(clippy::cast_precision_loss, reason = "a handful of stages")]
            let y = 14.0 + 10.0 * i as f32;
            let width = (ms / BUDGET_MS).min(1.0) * 144.0;
            items.push(Item::Fill(
                square(Rect {
                    x: 16.0,
                    y,
                    width: width.max(1.0),
                    height: 6.0,
                }),
                color,
            ));
        }
    }
}
