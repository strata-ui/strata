//! Frame stage 6 (spec 10.2): lays out changed subtrees, reports `LAYOUT` and answers queries
//! with layout dependency (spec 09.1).

use std::collections::BTreeSet;

use super::Kernel;
use crate::context::events::Event;
use crate::layout;
use crate::nodes::Slot;
use crate::schema::enums::{event_mask, query_status};
use crate::schema::{NodeId, NodeType, PropertyInfo, event_type, prop, query_kind};

/// What changed since the last layout pass.
#[derive(Clone, Debug, Default)]
pub(super) struct Dirty {
    restyle: BTreeSet<u32>,
    rechild: BTreeSet<u32>,
    removed: Vec<u32>,
    /// Re-read every node (inherited properties, rejected `STRICT` batches).
    all: bool,
    /// A window size or scale changed.
    windows: bool,
}

impl Dirty {
    fn any(&self) -> bool {
        self.all
            || self.windows
            || !self.restyle.is_empty()
            || !self.rechild.is_empty()
            || !self.removed.is_empty()
    }
}

/// A `QUERY` waiting for the layout of its frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct PendingQuery {
    kind: u32,
    node: u32,
    request: u32,
}

/// Whether a property feeds layout; inherited ones affect whole subtrees.
fn affects_layout(id: u16) -> Option<bool> {
    match id {
        prop::FONT_SIZE | prop::LAYOUT_DIRECTION => Some(true),
        prop::BORDER_WIDTH | prop::SCROLL_AXIS => Some(false),
        _ => PropertyInfo::get(id)
            .filter(|info| info.group == "Layout")
            .map(|_| false),
    }
}

/// The kernel as seen by the layout module.
struct Source<'a>(&'a Kernel);

impl layout::Source for Source<'_> {
    fn node_type(&self, id: u32) -> Option<NodeType> {
        let k = self.0;
        k.nodes.slot(NodeId(id)).and_then(|s| k.nodes.node_type(s))
    }

    fn children(&self, id: u32) -> Vec<u32> {
        let k = self.0;
        k.nodes.slot(NodeId(id)).map_or_else(Vec::new, |s| {
            k.nodes.children(s).map(|c| k.nodes.id(c).0).collect()
        })
    }

    fn fixed(&self, id: u32, p: u16) -> [u32; 4] {
        let k = self.0;
        k.nodes.slot(NodeId(id)).map_or([0; 4], |s| k.words(s, p))
    }
}

impl Kernel {
    /// A property of node `slot` changed (`None`: all of them).
    pub(super) fn layout_touch(&mut self, slot: Slot, p: Option<u16>) {
        let id = self.nodes.id(slot).0;
        match p.map(affects_layout) {
            Some(None) => {}
            Some(Some(false)) => {
                self.layout_dirty.restyle.insert(id);
            }
            Some(Some(true)) | None => self.layout_dirty.all = true,
        }
    }

    /// The children of `slot` changed.
    pub(super) fn layout_rechild(&mut self, slot: Option<Slot>) {
        if let Some(slot) = slot {
            let id = self.nodes.id(slot).0;
            self.layout_dirty.rechild.insert(id);
        }
    }

    /// A node was destroyed.
    pub(super) fn layout_removed(&mut self, id: u32) {
        self.layout_dirty.removed.push(id);
        self.window_metrics.remove(&id);
    }

    /// A `STRICT` batch was rolled back: start over from the restored tree.
    pub(super) fn layout_reset(&mut self, queries: usize) {
        self.layout_dirty.all = true;
        self.layout_queries.truncate(queries);
    }

    /// A window reported its content size and scale.
    pub(super) fn layout_window(&mut self, id: u32, size: [f32; 2], scale: f32) {
        self.window_metrics.insert(id, (size, scale));
        self.layout_dirty.windows = true;
    }

    /// Defers a query that needs the layout of this frame; false if `kind` does not.
    pub(super) fn defer_query(&mut self, kind: u32, node: u32, request: u32) -> bool {
        // the other layout queries need text and scrolling (steps 10 and later)
        if kind != query_kind::NODE_RECT {
            return false;
        }
        self.layout_queries.push(PendingQuery {
            kind,
            node,
            request,
        });
        true
    }

    /// Stage 6: lays out what changed, reports `LAYOUT` and answers waiting queries.
    pub fn layout(&mut self) {
        if self.layout_dirty.any() {
            self.run_layout();
        }
        for q in std::mem::take(&mut self.layout_queries) {
            let mut e = Event::new(event_type::QUERY_RESULT);
            e.sub = u16::try_from(q.kind).unwrap_or(u16::MAX);
            e.node = q.node;
            e.b = q.request;
            // spec 09.1: a node destroyed before the answer cancels the query
            e.a = if self.nodes.slot(NodeId(q.node)).is_none() {
                query_status::CANCELLED
            } else if let Some(rect) = self.layout.get_mut().and_then(|l| l.rect(q.node)) {
                e.v = rect.to_bits();
                query_status::OK
            } else {
                // not inside a window, or display none
                query_status::NOT_FOUND
            };
            self.events.push(e);
        }
    }

    fn run_layout(&mut self) {
        let Some(mut tree) = self.layout.get_mut().map(std::mem::take) else {
            // not the UI thread: keep the changes for the next pass there
            return;
        };
        let dirty = std::mem::take(&mut self.layout_dirty);
        let src = Source(self);
        for id in &dirty.removed {
            tree.remove(*id);
        }
        let live = |id: &&u32| self.nodes.slot(NodeId(**id)).is_some();
        if dirty.all {
            tree.restyle_all(&src);
        } else {
            for id in dirty.restyle.iter().filter(live) {
                tree.restyle(&src, *id);
            }
            let rechild: Vec<u32> = dirty.rechild.iter().filter(live).copied().collect();
            tree.rechild(&src, &rechild);
        }
        let roots: Vec<(u32, [f32; 2], f32)> = self
            .windows
            .keys()
            .map(|&id| {
                let (size, scale) = self.window_metrics.get(&id).copied().unwrap_or_else(|| {
                    // spec 11.3: before the platform reports a size, `window_size` counts
                    let w = self
                        .nodes
                        .slot(NodeId(id))
                        .map_or([0; 4], |s| self.words(s, prop::WINDOW_SIZE));
                    ([f32::from_bits(w[0]), f32::from_bits(w[1])], 1.0)
                });
                (id, size, scale)
            })
            .collect();
        let changed = tree.pass(&src, &roots);
        let reports: Vec<(u32, layout::Rect)> = changed
            .into_iter()
            .filter(|(id, _)| {
                self.nodes
                    .slot(NodeId(*id))
                    .is_some_and(|s| self.words(s, prop::EVENTS)[0] & event_mask::LAYOUT != 0)
            })
            .collect();
        if let Some(slot) = self.layout.get_mut() {
            *slot = tree;
        }
        // spec 11.10: the border box in window coordinates after pixel snapping
        for (id, rect) in reports {
            let mut e = Event::new(event_type::LAYOUT);
            e.node = id;
            e.node_bound = true;
            e.v = rect.to_bits();
            self.events.push(e);
        }
    }
}
