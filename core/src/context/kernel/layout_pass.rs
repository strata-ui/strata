//! Frame stage 6 (spec 10.2): lays out changed subtrees, reports `LAYOUT` and answers queries
//! with layout dependency (spec 09.1).

use std::collections::HashMap;

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::{Event, Payload};
use crate::layout;
use crate::nodes::{IdMap, IdSet, Slot};
use crate::parser::Record;
use crate::schema::enums::{event_mask, query_status};
use crate::schema::{NodeId, NodeType, PropertyInfo, event_type, prop, query_kind};

/// Dirty bits per node slot.
const RESTYLE: u8 = 1;
const SUBTREE: u8 = 2;
const RECHILD: u8 = 4;
/// Only the drawing changed (spec 14), not the layout.
const PAINT: u8 = 8;

/// Properties remembered per node for a partial restyle; with more, the node is read whole.
const PATCH_PROPS: usize = 4;
/// `count` of a node that is read whole.
const WHOLE: u8 = u8::MAX;

/// What changed since the last layout pass. A bit per slot keeps marking free of allocations
/// on the hot path of `SET`; the list holds each marked node once.
#[derive(Clone, Debug, Default)]
pub(super) struct Dirty {
    bits: Vec<u8>,
    /// Per slot the layout properties set since the last pass, for a partial restyle (most
    /// frames change a few properties of many nodes, spec 27.2 `python_10k_animate`).
    props: Vec<[u16; PATCH_PROPS]>,
    /// Per slot how many of `props` are used, or [`WHOLE`].
    count: Vec<u8>,
    /// (slot index, node ID) of the marked nodes.
    marked: Vec<(usize, u32)>,
    removed: Vec<u32>,
    /// Re-read every node (rejected `STRICT` batches).
    all: bool,
    /// Windows whose size or scale changed.
    windows: Vec<u32>,
}

impl Dirty {
    fn any(&self) -> bool {
        self.all || !self.windows.is_empty() || !self.marked.is_empty() || !self.removed.is_empty()
    }

    fn mark(&mut self, slot: usize, id: u32, bit: u8) {
        if self.bits.len() <= slot {
            self.bits.resize(slot + 1, 0);
        }
        if self.bits[slot] == 0 {
            self.marked.push((slot, id));
        }
        self.bits[slot] |= bit;
    }

    /// Remembers that property `p` of a slot marked with `RESTYLE` changed.
    fn mark_prop(&mut self, slot: usize, p: u16) {
        if self.count.len() <= slot {
            self.count.resize(slot + 1, 0);
            self.props.resize(slot + 1, [0; PATCH_PROPS]);
        }
        let n = self.count[slot];
        if n == WHOLE || self.props[slot][..usize::from(n)].contains(&p) {
            return;
        }
        if usize::from(n) == PATCH_PROPS {
            self.count[slot] = WHOLE;
        } else {
            self.props[slot][usize::from(n)] = p;
            self.count[slot] = n + 1;
        }
    }

    /// The properties to patch of a slot, `None` when it must be read whole.
    fn changed_props(&self, slot: usize) -> Option<&[u16]> {
        match self.count.get(slot).copied() {
            Some(n) if n != WHOLE && n > 0 => self.props.get(slot).map(|p| &p[..usize::from(n)]),
            _ => None,
        }
    }

    /// Forgets the marks of a slot whose node was destroyed, so a reuse marks it afresh.
    fn clear(&mut self, slot: usize) {
        if let Some(b) = self.bits.get_mut(slot) {
            *b = 0;
        }
        if let Some(n) = self.count.get_mut(slot) {
            *n = 0;
        }
    }
}

/// Queries waiting for layout at most (spec 05.7).
const MAX_PENDING_QUERIES: usize = 65_536;

/// Whether a query of `kind` waits for the layout of its frame (spec 09.1).
fn deferred(kind: u32) -> bool {
    matches!(
        kind,
        query_kind::NODE_RECT
            | query_kind::HIT_TEST
            | query_kind::SCROLL_STATE
            | query_kind::A11Y_SNAPSHOT
            | query_kind::TEXT_HIT_TEST
            | query_kind::TEXT_CARET_RECT
            | query_kind::NODE_CONTENT_SIZE
    )
}

/// A `QUERY` waiting for the layout of its frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct PendingQuery {
    kind: u32,
    node: u32,
    request: u32,
    /// The node was destroyed before the layout of the frame (spec 09.1).
    cancelled: bool,
    /// Arguments in `v` (`hit_test`: window position).
    at: [f32; 2],
    /// `v` word 0 as an integer (`text_caret_rect`: code point index).
    arg: u32,
}

/// Whether a property feeds layout; inherited ones affect whole subtrees.
fn affects_layout(id: u16) -> Option<bool> {
    match id {
        // inherited, or (`disabled`) a state of the whole subtree that selects variants
        prop::FONT_SIZE | prop::LAYOUT_DIRECTION | prop::DISABLED => Some(true),
        // only drawn: no layout, no shaping
        prop::COLOR
        | prop::SELECTION_COLOR
        | prop::SELECTABLE
        | prop::SPAN_LINK
        | prop::SPAN_BACKGROUND
        | prop::TEXT_DECORATION => None,
        // text content and text styles change the size of text nodes (spec 11.3)
        _ if PropertyInfo::get(id).is_some_and(|i| i.group == "Text") => {
            PropertyInfo::get(id).map(|i| i.inherit)
        }
        // `image` gives an image node its natural size (spec 11.3); the scroll position moves
        // the children
        prop::BORDER_WIDTH
        | prop::SCROLL_AXIS
        | prop::SCROLL_OFFSET
        | prop::STICK_TO_END
        | prop::VIRTUAL_COUNT
        | prop::VIRTUAL_FIRST_INDEX
        | prop::VIRTUAL_ESTIMATED_SIZE
        | prop::VIRTUAL_OVERSCAN
        | prop::SCROLL_ANCHORING
        | prop::WINDOW_SIZE
        // an input is one line high, or three with `multiline` (spec 11.3)
        | prop::INPUT_KIND
        // a path's content size comes from its view box or its bounds (spec 11.3)
        | prop::PATH_DATA
        | prop::VIEW_BOX
        | prop::IMAGE => Some(false),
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

    fn measure(&self, id: u32, width: Option<f32>) -> Option<[f32; 2]> {
        self.0.measure_text(id, width)
    }

    fn fixed(&self, id: u32, p: u16) -> [u32; 4] {
        let k = self.0;
        // `em` lengths follow the scaled font size (spec 17.1)
        k.nodes
            .slot(NodeId(id))
            .map_or([0; 4], |s| k.scaled_words(s, p))
    }

    fn data(&self, id: u32, p: u16) -> Vec<u8> {
        let k = self.0;
        let (Some(slot), Some(info)) = (k.nodes.slot(NodeId(id)), PropertyInfo::get(p)) else {
            return Vec::new();
        };
        match k.effective(slot, info) {
            crate::style::Resolved::Set(crate::style::Value::Data(d)) => d.to_vec(),
            _ => Vec::new(),
        }
    }

    fn scroll_offset(&self, id: u32) -> Option<[f32; 2]> {
        self.0.scroll_wanted(id)
    }

    fn virtual_list(&self, id: u32) -> Option<layout::VirtualSpec> {
        self.0.virtual_spec(id)
    }
}

impl Kernel {
    /// A property of node `slot` changed (`None`: all of them).
    pub(super) fn layout_touch(&mut self, slot: Slot, p: Option<u16>) {
        // spec 17.1: text scaling starts or stops for every `font_size`
        if p == Some(prop::FOLLOW_SYSTEM_SETTINGS) {
            self.layout_restyle_all();
            return;
        }
        // `transparent` picks the clear color of the window (render stage)
        if p == Some(prop::TRANSPARENT) {
            let id = self.nodes.id(slot).0;
            self.layout_dirty.mark(slot.index(), id, PAINT);
            return;
        }
        let bit = match p.map(affects_layout) {
            Some(None)
                if p.and_then(PropertyInfo::get).is_some_and(|i| {
                    matches!(
                        i.group,
                        "Appearance" | "Text" | "Image" | "Transform" | "Input"
                    )
                }) =>
            {
                PAINT
            }
            Some(None) => return,
            Some(Some(false)) => RESTYLE,
            // inherited properties reach the whole subtree
            Some(Some(true)) | None => SUBTREE,
        };
        let id = self.nodes.id(slot).0;
        self.layout_dirty.mark(slot.index(), id, bit);
        if let (RESTYLE, Some(p)) = (bit, p) {
            self.layout_dirty.mark_prop(slot.index(), p);
        }
    }

    /// Something `slot` draws changed, but not its size: its window draws again.
    /// Whether the tree or layout changed since the last pass.
    pub(super) fn layout_pending(&self) -> bool {
        self.layout_dirty.any()
    }

    /// A window to lay out and draw again (an overlay of it closed).
    pub(super) fn layout_repaint(&mut self, window: u32) {
        self.layout_dirty.windows.push(window);
    }

    pub(super) fn layout_paint(&mut self, slot: Slot) {
        let id = self.nodes.id(slot).0;
        self.layout_dirty.mark(slot.index(), id, PAINT);
    }

    /// The children of `slot` changed.
    pub(super) fn layout_rechild(&mut self, slot: Option<Slot>) {
        if let Some(slot) = slot {
            let id = self.nodes.id(slot).0;
            self.layout_dirty.mark(slot.index(), id, RECHILD);
        }
    }

    /// A node was destroyed.
    pub(super) fn layout_removed(&mut self, slot: Slot, id: u32) {
        self.layout_dirty.clear(slot.index());
        // a node created again under the same ID later in the frame is a different node
        for q in &mut self.layout_queries {
            if q.node == id {
                q.cancelled = true;
            }
        }
        self.layout_dirty.removed.push(id);
        self.window_metrics.remove(&id);
    }

    /// Everything is laid out again (a font arrived).
    pub(super) fn layout_restyle_all(&mut self) {
        self.layout_dirty.all = true;
    }

    /// A `STRICT` batch was rolled back: start over from the restored tree.
    pub(super) fn layout_reset(
        &mut self,
        queries: Vec<PendingQuery>,
        metrics: HashMap<u32, ([f32; 2], f32)>,
    ) {
        self.layout_dirty.all = true;
        self.layout_queries = queries;
        self.window_metrics = metrics;
    }

    /// A window reported its content size and scale.
    pub(super) fn layout_window(&mut self, id: u32, size: [f32; 2], scale: f32) {
        self.window_metrics.insert(id, (size, scale));
        self.layout_dirty.windows.push(id);
    }

    /// `LIMIT_EXCEEDED` when a query would wait for layout while the limit of spec 05.7 is
    /// reached; queries answered at once always pass.
    pub(super) fn query_room(&self, r: Record) -> Result<(), Diagnostic> {
        if !deferred(r.a) || self.layout_queries.len() < MAX_PENDING_QUERIES {
            return Ok(());
        }
        Err(diag(
            D::LimitExceeded,
            r.node,
            format!(
                "query {}: more than {MAX_PENDING_QUERIES} pending queries",
                r.b
            ),
        ))
    }

    /// Defers a query that needs the layout of this frame; false if `kind` does not.
    pub(super) fn defer_query(
        &mut self,
        kind: u32,
        node: u32,
        request: u32,
        at: [f32; 2],
        arg: u32,
    ) -> bool {
        if !deferred(kind) {
            return false;
        }
        if self.nodes.slot(NodeId(node)).is_none() {
            // a node that does not exist when the query is applied is not_found at once, like
            // for node_state; cancelled is only for nodes destroyed later (spec 09.1)
            let mut e = Event::new(event_type::QUERY_RESULT);
            e.sub = u16::try_from(kind).unwrap_or(u16::MAX);
            e.node = node;
            e.b = request;
            e.a = query_status::NOT_FOUND;
            self.events.push(e);
            return true;
        }
        self.layout_queries.push(PendingQuery {
            kind,
            node,
            request,
            cancelled: false,
            at,
            arg,
        });
        true
    }

    /// Stage 6: lays out what changed, reports `LAYOUT` and answers waiting queries.
    pub fn layout(&mut self) {
        // spec 17.5: a tray icon whose image finished loading in this frame
        self.sync_shell();
        // spec 18.6: lints look again only after something changed
        if self.layout_dirty.any() {
            self.lints.dirty = true;
        }
        // spec 16.5: tooltips due by now, then overlays opened or closed by their properties;
        // first, so that instances in an overlay resolve their tokens in the owner window's mode
        self.destroy_closed_menus();
        self.tick_tooltips();
        // spec 27.4: the Inspector's window and content
        self.inspector_frame();
        // spec 21.5: DataGrids write their header and the app's rows
        self.grids_sync();
        // stage 3: instances whose states changed evaluate their `when` and `bind` again
        self.instances_after_states();
        // the tree lives on the UI thread; elsewhere everything waits for the next pass there
        if self.layout.get_mut().is_none_or(|l| l.is_none()) {
            return;
        }
        if self.layout_dirty.any() {
            self.run_layout();
            self.cursor_dirty = true;
        }
        // spec 13.5: content that scrolled under a resting drag may bring another target
        self.dnd_after_layout();
        // TEXT_CHANGED, SELECTION_CHANGED and SUBMIT of this frame (spec 12.7)
        self.input_events();
        // spec 19.2: the caret for the host's IME window
        self.report_ime_carets();
        // SCROLL_INTO_VIEW needs this frame's rectangles; what it moves is laid out at once
        if self.reveal_after_layout() && self.layout_dirty.any() {
            self.run_layout();
        }
        for q in std::mem::take(&mut self.layout_queries) {
            let mut e = Event::new(event_type::QUERY_RESULT);
            e.sub = u16::try_from(q.kind).unwrap_or(u16::MAX);
            e.node = q.node;
            e.b = q.request;
            // spec 09.1: a node destroyed before the answer cancels the query
            e.a = if q.cancelled || self.nodes.slot(NodeId(q.node)).is_none() {
                query_status::CANCELLED
            } else if q.kind == query_kind::SCROLL_STATE {
                // spec 09.3: f32[0..1] position, f32[2..3] maximum
                match self.scroll_state_of(q.node) {
                    Some(v) => {
                        e.v = v;
                        query_status::OK
                    }
                    // a node that exists but does not scroll
                    None => query_status::UNSUPPORTED,
                }
            } else if q.kind == query_kind::A11Y_SNAPSHOT {
                // spec 09.3: the semantics tree of the subtree as UTF-8 JSON
                e.data = Some(Payload::plain(self.a11y_snapshot(q.node).as_bytes()));
                query_status::OK
            } else if matches!(
                q.kind,
                query_kind::TEXT_HIT_TEST | query_kind::TEXT_CARET_RECT
            ) {
                // spec 09.3: on the text as laid out
                let index = (q.kind == query_kind::TEXT_CARET_RECT).then_some(q.arg);
                match self.text_query(q.node, q.at, index) {
                    Some(v) => {
                        e.v = v;
                        query_status::OK
                    }
                    // a node without text, or not laid out
                    None => query_status::UNSUPPORTED,
                }
            } else if q.kind == query_kind::NODE_CONTENT_SIZE {
                // spec 09.3: f32[0] available width, infinity allowed; below zero counts as 0
                let width = q.at[0];
                let size = self
                    .layout
                    .get()
                    .and_then(Option::as_ref)
                    .filter(|_| !width.is_nan() && width != f32::NEG_INFINITY)
                    .and_then(|l| l.content_size(&Source(self), q.node, width));
                match size {
                    Some(s) => {
                        e.v = [s[0].to_bits(), s[1].to_bits(), s[2].to_bits(), 0];
                        query_status::OK
                    }
                    // no width to measure at
                    None if width.is_nan() || width == f32::NEG_INFINITY => query_status::FAILED,
                    // not laid out: not under a shown window, or not displayed
                    None => query_status::UNSUPPORTED,
                }
            } else if q.kind == query_kind::HIT_TEST {
                // spec 09.3: u32[0] topmost interactive node or 0
                let hit = self.hit_test(q.node, q.at).unwrap_or(0);
                e.v = [
                    super::instance::public_node(&self.nodes, self.instances.overlay_map(), hit),
                    0,
                    0,
                    0,
                ];
                query_status::OK
            } else if let Some(rect) = self
                .layout
                .get_mut()
                .and_then(|l| l.as_ref())
                .and_then(|l| l.rect(q.node))
            {
                e.v = rect.to_bits();
                query_status::OK
            } else {
                // not inside a window, or display none
                query_status::NOT_FOUND
            };
            self.events.push(e);
        }
        self.refresh_cursors();
        // spec 16.3: title bar insets follow size, state, direction and the title bar mode
        self.report_insets();
        // spec 18.6: lint diagnostics on this frame's tree
        self.lint_pass();
    }

    fn run_layout(&mut self) {
        let Some(mut tree) = self.layout.get_mut().and_then(Option::take) else {
            // not the UI thread: keep the changes for the next pass there
            return;
        };
        let mut dirty = std::mem::take(&mut self.layout_dirty);
        let overlays = self.overlay_roots();
        let src = Source(self);
        for id in &dirty.removed {
            tree.remove(*id);
        }
        // a mark is current only while its slot still holds the node it was made for
        let live: Vec<(usize, u32, u8)> = dirty
            .marked
            .iter()
            .filter(|(slot, id)| {
                self.nodes
                    .slot(NodeId(*id))
                    .is_some_and(|s| s.index() == *slot)
            })
            .map(|&(slot, id)| (slot, id, dirty.bits.get(slot).copied().unwrap_or(0)))
            .collect();
        // a node destroyed and created again in the same slot was marked twice
        let mut live = live;
        live.sort_unstable_by_key(|(_, id, _)| *id);
        live.dedup_by_key(|(_, id, _)| *id);
        if dirty.all {
            tree.restyle_all(&src);
        } else {
            for &(slot, id, bits) in &live {
                if bits & SUBTREE != 0 {
                    tree.restyle_subtree(&src, id);
                } else if bits & RESTYLE != 0 {
                    match dirty.changed_props(slot) {
                        Some(props) => tree.restyle_props(&src, id, props),
                        None => tree.restyle(&src, id),
                    }
                }
            }
            let rechild: Vec<u32> = live
                .iter()
                .filter(|(_, _, bits)| bits & RECHILD != 0)
                .map(|(_, id, _)| *id)
                .collect();
            tree.rechild(&src, &rechild);
        }
        // reuse the buffers of the marks for the next frame
        for &(slot, _) in &dirty.marked {
            if let Some(b) = dirty.bits.get_mut(slot) {
                *b = 0;
            }
            if let Some(n) = dirty.count.get_mut(slot) {
                *n = 0;
            }
        }
        dirty.marked.clear();
        dirty.removed.clear();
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
        let changed = tree.pass_with(&src, &roots, &overlays);
        // spec 10.3: the windows with anything visible changed are drawn again
        let repaint_all = dirty.all;
        let resized = std::mem::take(&mut dirty.windows);
        let touched: IdSet<u32> = live
            .iter()
            .map(|(_, id, _)| *id)
            .chain(changed.iter().map(|(id, _)| *id))
            .collect();
        let reports: Vec<(u32, layout::Rect)> = changed
            .into_iter()
            .filter(|(id, _)| {
                self.nodes
                    .slot(NodeId(*id))
                    .is_some_and(|s| self.words(s, prop::EVENTS)[0] & event_mask::LAYOUT != 0)
            })
            .collect();
        if let Some(slot) = self.layout.get_mut() {
            *slot = Some(tree);
        }
        self.scroll_after_layout();
        self.layout_dirty.bits = dirty.bits;
        self.layout_dirty.props = dirty.props;
        self.layout_dirty.count = dirty.count;
        self.layout_dirty.marked = dirty.marked;
        self.layout_dirty.removed = dirty.removed;
        if repaint_all {
            self.repaint.extend(self.windows.keys().copied());
        } else {
            self.repaint.extend(resized);
            // nodes of one window share their path upwards; stop at a known one
            let mut seen: IdMap<u32, Option<u32>> = IdMap::default();
            for id in touched {
                if let Some(window) = self.window_of_cached(id, &mut seen) {
                    self.repaint.insert(window);
                }
            }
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
