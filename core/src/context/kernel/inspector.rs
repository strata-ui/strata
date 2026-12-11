//! The Inspector (spec 27.4): with `STRATA_INSPECT=1` the core opens a window of its own,
//! built from Strata nodes in the kernel range, with the node tree, the properties of the
//! selected node and where they come from, its semantics, the event and diagnostic log and
//! the frame times per stage. The selected node is outlined in its window.
//!
//! The Inspector's nodes are internal: the app never sees them, nor their events. What it
//! shows is text; `inspector_view.rs` turns kernel state into the lines.

use std::collections::VecDeque;
use std::sync::Arc;

use super::Kernel;
use crate::context::events::Event;
use crate::schema::enums::{align_items, flex_direction, overflow, text_wrap, unit};
use crate::schema::{NodeId, NodeType, event_type, prop};
use crate::style::Value;

/// Lines kept in the event and diagnostic logs.
const LOG_LINES: usize = 200;
/// The Inspector refreshes at most this often (kernel clock), except after a selection.
const REFRESH_MS: f64 = 250.0;
/// Indentation per tree level in px.
const INDENT: f32 = 12.0;

/// The Inspector's window and its state.
#[derive(Clone, Debug, Default)]
pub(super) struct Inspector {
    /// Asked for (`STRATA_INSPECT=1`).
    pub(super) wanted: bool,
    /// The window (internal), once built.
    pub(super) window: u32,
    /// The line containers: frame times, tree, details, log.
    sections: [u32; 4],
    /// The app node each tree line stands for.
    pub(super) tree_nodes: Vec<(u32, u32)>,
    /// The node whose details show.
    pub(super) selected: Option<u32>,
    /// Event lines and diagnostic lines, newest last.
    pub(super) log: VecDeque<String>,
    /// When the content was last refreshed, and whether something changed since.
    refreshed: Option<f64>,
    pub(super) dirty: bool,
    forced: bool,
}

fn px(v: f32) -> Value {
    Value::Fixed([v.to_bits(), unit::PX, 0, 0])
}

fn word(v: u32) -> Value {
    Value::Fixed([v, 0, 0, 0])
}

fn text(s: &str) -> Value {
    Value::Data(Arc::from(s.as_bytes()))
}

impl Kernel {
    /// Asks for the Inspector window (`STRATA_INSPECT=1`, spec 27.4).
    pub fn set_inspect(&mut self, on: bool) {
        self.inspector.wanted = on;
        self.inspector.forced = on;
    }

    /// Whether `node` belongs to the Inspector's window (its events stay in the core).
    pub(super) fn in_inspector(&self, node: u32) -> bool {
        let window = self.inspector.window;
        if window == 0 || !super::instance::is_internal(node) {
            return false;
        }
        let mut cur = self.nodes.slot(NodeId(node));
        let mut hops = 0;
        while let Some(slot) = cur {
            if self.nodes.id(slot).0 == window {
                return true;
            }
            hops += 1;
            if hops > 64 {
                return false;
            }
            cur = self.nodes.parent(slot);
        }
        false
    }

    /// Stage 6, before layout: builds the window once and refreshes its content.
    pub(super) fn inspector_frame(&mut self) {
        if !self.inspector.wanted {
            return;
        }
        if self.inspector.window == 0 {
            if !self.inspector_build() {
                self.inspector.wanted = false;
                return;
            }
            // the native window is created now, not with the app's next batch
            self.sync_windows();
        }
        // closed by the user: it stays closed and costs nothing more
        if !self.inspector_open() {
            self.inspector.wanted = false;
            return;
        }
        let now = self.now_ms();
        let due = self
            .inspector
            .refreshed
            .is_none_or(|t| now - t >= REFRESH_MS);
        if self.inspector.forced || (self.inspector.dirty && due) {
            self.inspector.forced = false;
            self.inspector.dirty = false;
            self.inspector.refreshed = Some(now);
            self.inspector_refresh();
        }
    }

    /// An internal node of `node_type` under `parent` (0: none), or `None` at the limits.
    fn inspector_node(&mut self, node_type: NodeType, parent: u32) -> Option<u32> {
        let id = self.alloc_internal()?;
        let slot = self.new_node(id, node_type).ok()?;
        if parent != 0 {
            let p = self.nodes.slot(NodeId(parent))?;
            self.nodes.append(p, slot, 0).ok()?;
            self.layout_rechild(Some(p));
        }
        Some(id)
    }

    fn inspector_set(&mut self, node: u32, p: u16, value: Value) {
        self.grid_put(node, p, value);
    }

    /// Builds the window: frame times on top, tree and details side by side, the log below.
    fn inspector_build(&mut self) -> bool {
        let Some(window) = self.inspector_node(NodeType::Window, 0) else {
            return false;
        };
        self.windows
            .insert(window, super::windows::WindowModel::default());
        self.inspector.window = window;
        let set = |k: &mut Self, n: u32, p: u16, v: Value| k.inspector_set(n, p, v);
        set(self, window, prop::TITLE, text("Strata Inspector"));
        set(
            self,
            window,
            prop::WINDOW_SIZE,
            Value::Fixed([760.0f32.to_bits(), 560.0f32.to_bits(), 0, 0]),
        );
        set(
            self,
            window,
            prop::BACKGROUND_COLOR,
            Value::Fixed([1.0f32.to_bits(); 4]),
        );
        set(
            self,
            window,
            prop::FLEX_DIRECTION,
            word(flex_direction::COLUMN),
        );
        for p in [
            prop::PADDING_LEFT,
            prop::PADDING_RIGHT,
            prop::PADDING_TOP,
            prop::PADDING_BOTTOM,
        ] {
            set(self, window, p, px(8.0));
        }
        set(self, window, prop::FONT_SIZE, word(12.0f32.to_bits()));
        let Some(times) = self.inspector_node(NodeType::Box, window) else {
            return false;
        };
        set(
            self,
            times,
            prop::FLEX_DIRECTION,
            word(flex_direction::COLUMN),
        );
        set(self, times, prop::FLEX_SHRINK, word(0));
        let Some(row) = self.inspector_node(NodeType::Box, window) else {
            return false;
        };
        set(self, row, prop::FLEX_GROW, word(1.0f32.to_bits()));
        set(self, row, prop::MIN_HEIGHT, px(0.0));
        set(self, row, prop::GAP_COLUMN, px(8.0));
        let (Some(tree), Some(details)) = (
            self.inspector_pane(row, Some(300.0)),
            self.inspector_pane(row, None),
        ) else {
            return false;
        };
        let Some(log) = self.inspector_pane(window, None) else {
            return false;
        };
        if let Some(scroll) = self
            .nodes
            .slot(NodeId(log))
            .and_then(|s| self.nodes.parent(s))
        {
            let id = self.nodes.id(scroll).0;
            set(self, id, prop::HEIGHT, px(150.0));
            set(self, id, prop::FLEX_GROW, word(0));
        }
        self.inspector.sections = [times, tree, details, log];
        // spec 16.1: shown like a WINDOW_ACTION show
        self.show_window(window, true);
        true
    }

    /// A scrolling pane in `parent` with a column of lines; returns the column.
    fn inspector_pane(&mut self, parent: u32, width: Option<f32>) -> Option<u32> {
        let scroll = self.inspector_node(NodeType::Scroll, parent)?;
        let set = |k: &mut Self, n: u32, p: u16, v: Value| k.inspector_set(n, p, v);
        match width {
            Some(w) => set(self, scroll, prop::WIDTH, px(w)),
            None => set(self, scroll, prop::FLEX_GROW, word(1.0f32.to_bits())),
        }
        set(self, scroll, prop::FLEX_SHRINK, word(0));
        set(self, scroll, prop::MIN_HEIGHT, px(0.0));
        // border_width is top, right, bottom, left
        set(
            self,
            scroll,
            prop::BORDER_WIDTH,
            Value::Fixed([1.0f32.to_bits(); 4]),
        );
        set(
            self,
            scroll,
            prop::BORDER_COLOR,
            Value::Fixed([0.85f32, 0.85, 0.87, 1.0].map(f32::to_bits)),
        );
        let column = self.inspector_node(NodeType::Box, scroll)?;
        set(
            self,
            column,
            prop::FLEX_DIRECTION,
            word(flex_direction::COLUMN),
        );
        set(self, column, prop::ALIGN_ITEMS, word(align_items::START));
        set(self, column, prop::PADDING_LEFT, px(4.0));
        Some(column)
    }

    /// Makes `column` hold one text line per entry of `lines` (indentation in px each).
    fn inspector_lines(&mut self, column: u32, lines: &[(f32, String)]) -> Vec<u32> {
        let Some(slot) = self.nodes.slot(NodeId(column)) else {
            return Vec::new();
        };
        let mut have: Vec<u32> = self
            .nodes
            .children(slot)
            .map(|c| self.nodes.id(c).0)
            .collect();
        while have.len() > lines.len() {
            if let Some(extra) = have.pop()
                && let Some(s) = self.nodes.slot(NodeId(extra))
            {
                self.layout_rechild(Some(slot));
                let gone = self.nodes.destroy(s);
                self.forget(&gone);
            }
        }
        while have.len() < lines.len() {
            let Some(line) = self.inspector_node(NodeType::Text, column) else {
                break;
            };
            self.inspector_set(line, prop::TEXT_WRAP, word(text_wrap::NOWRAP));
            self.inspector_set(line, prop::OVERFLOW, word(overflow::CLIP));
            have.push(line);
        }
        for (&line, (indent, s)) in have.iter().zip(lines) {
            self.inspector_set(line, prop::TEXT, text(s));
            self.inspector_set(line, prop::PADDING_LEFT, px(*indent));
        }
        have
    }

    /// Fills the sections from the kernel's state.
    fn inspector_refresh(&mut self) {
        let [times, tree, details, log] = self.inspector.sections;
        let timing = self.inspector_times();
        self.inspector_lines(times, &[(0.0, timing)]);
        let rows = self.inspector_tree();
        let lines: Vec<(f32, String)> = rows
            .iter()
            .map(|(depth, _, s)| {
                #[expect(clippy::cast_precision_loss, reason = "tree depth is small")]
                let indent = *depth as f32 * INDENT;
                (indent, s.clone())
            })
            .collect();
        let made = self.inspector_lines(tree, &lines);
        self.inspector.tree_nodes = made
            .into_iter()
            .zip(rows.iter().map(|(_, n, _)| *n))
            .collect();
        let detail: Vec<(f32, String)> = self
            .inspector_details()
            .into_iter()
            .map(|s| (0.0, s))
            .collect();
        self.inspector_lines(details, &detail);
        let entries: Vec<(f32, String)> = self
            .inspector
            .log
            .iter()
            .map(|s| (0.0, s.clone()))
            .collect();
        self.inspector_lines(log, &entries);
    }

    /// The log lines of the queued events that will be delivered, in queue order; `None`
    /// without an Inspector.
    pub(super) fn inspector_lines_of_queue(&self) -> Option<Vec<String>> {
        if self.inspector.window == 0 || !self.inspector.wanted {
            return None;
        }
        Some(
            self.events
                .iter()
                .filter(|e| !e.node_bound || self.nodes.slot(NodeId(e.node)).is_some())
                .map(|e| {
                    // frame requests of an animation would push everything else out
                    (e.ty != event_type::REDRAW_REQUESTED).then(|| log_line(e))
                })
                .map(Option::unwrap_or_default)
                .collect(),
        )
    }

    /// Notes the first `count` of `lines` (the events just delivered) in the log.
    pub(super) fn inspector_log(&mut self, lines: Vec<String>, count: usize) {
        let mut any = false;
        for line in lines.into_iter().take(count).filter(|l| !l.is_empty()) {
            if self.inspector.log.len() >= LOG_LINES {
                self.inspector.log.pop_front();
            }
            self.inspector.log.push_back(line);
            any = true;
        }
        if any {
            self.inspector.dirty = true;
        }
    }

    /// A node is gone: it is no longer selected, and a new node with its ID will not be.
    pub(super) fn inspector_forget(&mut self, id: u32) {
        if self.inspector.selected == Some(id) {
            self.inspector.selected = None;
            self.inspector.forced = true;
        }
    }

    /// How many ms until a change waiting for the throttled refresh is shown.
    pub(super) fn inspector_wake_in(&self) -> Option<f64> {
        if !self.inspector_waiting() {
            return None;
        }
        if self.inspector.forced {
            return Some(1.0);
        }
        let since = self
            .inspector
            .refreshed
            .map_or(REFRESH_MS, |t| self.now_ms() - t);
        Some((REFRESH_MS - since).max(1.0))
    }

    /// Whether the Inspector waits to show a change (it needs another frame for that).
    pub(super) fn inspector_waiting(&self) -> bool {
        self.inspector.wanted && (self.inspector.dirty || self.inspector.forced)
    }

    /// Whether the Inspector's window is open (the user may have closed it).
    fn inspector_open(&self) -> bool {
        self.windows
            .get(&self.inspector.window)
            .is_some_and(|m| m.open)
    }

    /// A primary press on a tree line selects its node.
    pub(super) fn inspector_pointer(&mut self, kind: u32, button: u32, path: &[u32]) {
        if self.inspector.window == 0
            || kind != crate::schema::enums::host_pointer_kind::DOWN
            || button != crate::schema::enums::mouse_button::PRIMARY
        {
            return;
        }
        let picked = self
            .inspector
            .tree_nodes
            .iter()
            .find(|(line, _)| path.contains(line))
            .map(|(_, node)| *node)
            .filter(|node| *node != 0);
        if let Some(node) = picked {
            let before = self.inspector.selected.replace(node);
            // the windows of the old and the new selection show the change of outline
            for n in [before, Some(node)].into_iter().flatten() {
                if let Some(w) = self
                    .nodes
                    .slot(NodeId(n))
                    .and_then(|s| self.window_of_slot(s))
                {
                    self.repaint.insert(w);
                }
            }
            self.inspector.forced = true;
        }
    }
}

/// One log line for an event: its type, node and arguments; a diagnostic's message.
fn log_line(e: &Event) -> String {
    let name = event_type::name(e.ty).unwrap_or("?");
    if e.ty == event_type::DIAGNOSTIC {
        let message = e
            .data
            .as_ref()
            .map(|p| String::from_utf8_lossy(&p.bytes).into_owned())
            .unwrap_or_default();
        return format!("{name} #{}: {message}", e.node);
    }
    format!("{name} #{} a={} b={}", e.node, e.a, e.b)
}
