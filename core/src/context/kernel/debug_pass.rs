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
/// Nodes outlined per window at most, so a huge tree stays drawable (rule N6).
const MAX_OUTLINES: usize = 20_000;
/// A frame stage of one display interval at 60 Hz fills a bar.
const BUDGET_MS: f32 = 16.0;

fn square(r: Rect) -> Shape {
    Shape {
        rect: r,
        radii: [[0.0; 2]; 4],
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
        self.debug_flags & PERFORMANCE != 0
    }

    /// The time of each frame stage of the last frame, for the performance overlay.
    pub fn set_stage_times(&mut self, stages: Vec<(String, f32)>) {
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

    /// The debug aids of one window, drawn above its content and overlays.
    pub(super) fn debug_items(&mut self, window: u32, layout: &Layout) -> Vec<Item> {
        let flags = self.debug_flags;
        let mut items = Vec::new();
        if flags & OUTLINES != 0 {
            self.outline_items(window, layout, &mut items);
        }
        if flags & FOCUS_PATH != 0 {
            self.focus_path_items(window, layout, &mut items);
        }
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

    /// A 1 px outline per laid-out node, colored by depth.
    fn outline_items(&self, window: u32, layout: &Layout, items: &mut Vec<Item>) {
        let mut stack = vec![(window, 0usize)];
        let mut drawn = 0;
        while let Some((id, depth)) = stack.pop() {
            if drawn >= MAX_OUTLINES {
                break;
            }
            if let Some(rect) = layout.rect(id) {
                let color = DEPTH_COLORS[depth % DEPTH_COLORS.len()];
                items.push(Item::Border(square(rect), [1.0; 4], color));
                drawn += 1;
            }
            if let Some(slot) = self.nodes.slot(NodeId(id)) {
                let children: Vec<u32> = self
                    .nodes
                    .children(slot)
                    .map(|c| self.nodes.id(c).0)
                    .collect();
                stack.extend(children.into_iter().rev().map(|c| (c, depth + 1)));
            }
            if depth == 0 {
                stack.extend(self.overlays_of(id).into_iter().map(|o| (o, 1)));
            }
        }
    }

    /// The node the window keeps focus on in red (active or not), its ancestors in orange.
    fn focus_path_items(&self, window: u32, layout: &Layout, items: &mut Vec<Item>) {
        let Some(focused) = self.focus_of_window(window) else {
            return;
        };
        let mut cur = self.nodes.slot(NodeId(focused));
        let mut first = true;
        while let Some(slot) = cur {
            let id = self.nodes.id(slot).0;
            if let Some(rect) = layout.rect(id) {
                let (color, width) = if first { (FOCUSED, 2.0) } else { (PATH, 1.0) };
                items.push(Item::Border(square(rect), [width; 4], color));
            }
            first = false;
            cur = self.nodes.parent(slot);
        }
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
