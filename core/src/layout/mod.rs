//! Layout (spec 11): turns the layout properties of the node tree into border boxes in window
//! coordinates. Taffy computes flex and block layout behind this module's own types, so it
//! stays replaceable (architecture.md, "Building blocks behind interfaces").
//!
//! The Taffy tree mirrors the node tree and is updated incrementally: only restyled nodes and
//! nodes whose children changed are touched, and Taffy's caches skip unchanged subtrees.

pub mod overlay;
mod style;
pub mod virtual_list;

use taffy as tf;

use crate::nodes::{IdMap, IdSet};
use crate::schema::{NodeType, prop};

/// What layout reads from the node tree; implemented by the context (architecture.md: layout
/// sits below the context and sees it only through this trait).
pub trait Source {
    /// Type of a live node.
    fn node_type(&self, id: u32) -> Option<NodeType>;
    /// Children of a node in tree order.
    fn children(&self, id: u32) -> Vec<u32>;
    /// Effective value of a fixed-size property (spec 07.1).
    fn fixed(&self, id: u32, prop: u16) -> [u32; 4];
    /// Effective value of a data property (spec 04.4), empty when not set; layout reads the
    /// grid track lists with it.
    fn data(&self, id: u32, prop: u16) -> Vec<u8> {
        let _ = (id, prop);
        Vec::new()
    }
    /// Content size of a leaf with content of its own (text), with lines broken at `width`
    /// (`None` = no limit, `Some(0.0)` = min-content); `None` for leaves without content.
    fn measure(&self, id: u32, width: Option<f32>) -> Option<[f32; 2]>;
    /// The wanted scroll position of a `scroll` node, zero on axes it does not scroll;
    /// `None` for other nodes. Layout clamps it to the content (spec 11, `scroll`).
    fn scroll_offset(&self, id: u32) -> Option<[f32; 2]> {
        let _ = id;
        None
    }
    /// The settings of a virtualized `scroll` node (spec 11.9); `None` for others.
    fn virtual_list(&self, id: u32) -> Option<VirtualSpec> {
        let _ = id;
        None
    }
}

/// The settings of a virtualized list (spec 11.9).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VirtualSpec {
    /// `virtual_count`.
    pub count: u32,
    /// `virtual_first_index`: the row the first child shows.
    pub first: u32,
    /// `virtual_estimated_size` in px.
    pub estimate: f32,
    /// `virtual_overscan` rows before and after the visible ones.
    pub overscan: u32,
    /// `scroll_anchoring`.
    pub anchoring: bool,
}

/// One node of the layout walk: node, depth, parent origin, whether the parent moved, and
/// the place a virtual list sets.
type Visit = (tf::NodeId, usize, [f32; 2], bool, Option<[f32; 2]>);

/// A virtual list's rows for one pass: content size and scroll anchoring.
#[derive(Clone, Debug, Default)]
struct Placement {
    spec: VirtualSpec,
    content: f32,
    anchor: f32,
}

impl Default for VirtualSpec {
    fn default() -> Self {
        Self {
            count: 0,
            first: 0,
            estimate: 0.0,
            overscan: 0,
            anchoring: true,
        }
    }
}

/// The rows of one virtual list and the range it needs.
#[derive(Clone, Debug, Default)]
struct Virtual {
    rows: virtual_list::Rows,
    /// First and last needed row, overscan included.
    range: Option<(u32, u32)>,
    /// How far the last pass shifted the position for rows above the view.
    anchor: f32,
}

/// A border box in logical px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl Rect {
    /// The four values as `f32` bits, the `rect` encoding of spec 04.1.
    pub fn to_bits(self) -> [u32; 4] {
        [self.x, self.y, self.width, self.height].map(f32::to_bits)
    }
}

/// One window of a pass.
#[derive(Clone, Copy)]
struct Window {
    root: u32,
    size: [f32; 2],
    scale: f32,
    /// How deep below their window the touched nodes of this pass lie, at most.
    path_depth: usize,
    /// An overlay: sized by its content inside the area and placed (spec 16.5).
    overlay: Option<overlay::OverlayRoot>,
}

/// spec 11.3: leaves with content (text) get their size from it.
fn measure_leaf(
    src: &impl Source,
    inputs: tf::LayoutInput,
    id: Option<&mut u32>,
    style: &tf::Style,
) -> tf::LayoutOutput {
    let id = id.map(|id| *id);
    tf::compute_leaf_layout(
        inputs,
        style,
        |_, _| 0.0,
        |known, available| {
            let width = known.width.or(match available.width {
                tf::AvailableSpace::Definite(w) => Some(w),
                tf::AvailableSpace::MinContent => Some(0.0),
                tf::AvailableSpace::MaxContent => None,
            });
            let size = id.and_then(|id| src.measure(id, width)).unwrap_or([0.0; 2]);
            tf::Size {
                width: known.width.unwrap_or(size[0]),
                height: known.height.unwrap_or(size[1]),
            }
        },
    )
}

/// The depth limit of spec 05.7, assumed for a window not laid out before.
const MAX_DEPTH: usize = 512;

/// Stack per tree level Taffy needs, from the measurement below with some margin.
const STACK_PER_LEVEL: usize = if cfg!(debug_assertions) {
    16 << 10
} else {
    4 << 10
};

/// Stack a layout of a tree at the depth limit (512) needs, measured with
/// `deep_trees_fit_the_stack_of_a_ui_thread`: about 1.5 MiB optimized, 6 MiB in debug builds.
const LAYOUT_STACK: usize = if cfg!(debug_assertions) {
    8 << 20
} else {
    2 << 20
};

/// Exact comparison of unrounded positions: "unchanged" means bit for bit the same result.
fn bits<const N: usize>(v: &[f32; N]) -> [u32; N] {
    v.map(f32::to_bits)
}

/// Rounds the edges, not the sizes, to physical pixels so that neighbors meet without gaps
/// (spec 11.7).
fn snap(x: f32, y: f32, width: f32, height: f32, scale: f32) -> Rect {
    let round = |v: f32| (v * scale).round() / scale;
    let (x0, y0) = (round(x), round(y));
    Rect {
        x: x0,
        y: y0,
        width: round(x + width) - x0,
        height: round(y + height) - y0,
    }
}

/// Where a node was placed by the last pass that visited it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placed {
    /// Taffy's location relative to the parent, size, padding and border, unrounded: when
    /// these stay the same, so do the positions of the children (percent padding changes
    /// with the parent's width without changing the node's own box).
    geometry: [f32; 12],
    /// Unrounded position in window coordinates.
    origin: [f32; 2],
    /// Scale factor the rectangle was snapped with.
    scale: f32,
    /// Snapped border box.
    rect: Rect,
    /// Content box, unrounded.
    content: Rect,
    /// A `scroll` node's clamped position and its maximum.
    scroll: Option<([f32; 2], [f32; 2])>,
}

/// The layout state of one context.
pub struct Layout {
    tree: tf::TaffyTree<u32>,
    map: IdMap<u32, tf::NodeId>,
    placed: IdMap<u32, Placed>,
    /// Content size and scale factor of each window at its last pass.
    windows: IdMap<u32, ([f32; 2], f32)>,
    /// Nodes restyled or given new children since the last pass.
    touched: IdSet<tf::NodeId>,
    /// Nodes that lost their parent since the last pass; they lose their rectangle unless a
    /// pass places them again.
    orphans: Vec<tf::NodeId>,
    /// Nodes with a scroll position, for the reports after a pass.
    scrolls: IdSet<u32>,
    /// Virtualized lists (spec 11.9).
    virtuals: IdMap<u32, Virtual>,
    /// Nodes visited by the last pass, to check that work follows the changes.
    visits: usize,
    /// Deepest level seen below each window, for the stack Taffy needs.
    depths: IdMap<u32, usize>,
    /// Each placed overlay's input and resolved anchor at its last pass.
    overlays: IdMap<u32, (overlay::OverlayRoot, Rect)>,
    /// Nodes whose minimum or maximum size is `min_content` or `max_content`: the units of
    /// `min_width`, `min_height`, `max_width` and `max_height`.
    keywords: IdMap<u32, [u32; 4]>,
    /// Sticky nodes (spec 11.5): edge and distance.
    sticky: IdMap<u32, (u32, f32)>,
}

impl std::fmt::Debug for Layout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layout")
            .field("nodes", &self.map.len())
            .finish_non_exhaustive()
    }
}

impl Default for Layout {
    fn default() -> Self {
        let mut tree = tf::TaffyTree::new();
        // spec 11.7 rounds absolute edges to physical pixels; Taffy would round logical px
        tree.disable_rounding();
        Self {
            tree,
            map: IdMap::default(),
            placed: IdMap::default(),
            windows: IdMap::default(),
            touched: IdSet::default(),
            scrolls: IdSet::default(),
            virtuals: IdMap::default(),
            orphans: Vec::new(),
            visits: 0,
            depths: IdMap::default(),
            overlays: IdMap::default(),
            keywords: IdMap::default(),
            sticky: IdMap::default(),
        }
    }
}

// Taffy only fails for node IDs it does not know; every ID used here comes from `map`, so
// the errors of tree updates are ignored (`let _ =`).
impl Layout {
    /// Forgets a destroyed node.
    pub fn remove(&mut self, id: u32) {
        if let Some(n) = self.map.remove(&id) {
            if let Some(parent) = self.tree.parent(n) {
                self.touched.insert(parent);
            }
            let _ = self.tree.remove(n);
            self.touched.remove(&n);
        }
        self.placed.remove(&id);
        self.windows.remove(&id);
        self.scrolls.remove(&id);
        self.virtuals.remove(&id);
        self.keywords.remove(&id);
        self.sticky.remove(&id);
    }

    /// Remembers what of node `id`'s style layout handles beside Taffy: intrinsic size
    /// keywords and sticky positioning.
    fn note(&mut self, src: &impl Source, id: u32) {
        match style::keywords(src, id) {
            Some(units) => self.keywords.insert(id, units),
            None => self.keywords.remove(&id),
        };
        match style::sticky_of(src, id) {
            Some(s) => self.sticky.insert(id, s),
            None => self.sticky.remove(&id),
        };
    }

    /// Forgets the measured row sizes of a virtual list (`RESET` on `virtual_count`).
    pub fn virtual_reset(&mut self, id: u32) {
        self.virtuals.remove(&id);
    }

    /// The rows a virtual list needs, overscan included, from the last pass.
    pub fn visible_range(&self, id: u32) -> Option<(u32, u32)> {
        self.virtuals.get(&id).and_then(|v| v.range)
    }

    /// The virtual lists.
    pub fn virtual_nodes(&self) -> impl Iterator<Item = u32> + '_ {
        self.virtuals.keys().copied()
    }

    /// Re-reads the layout properties of a node.
    pub fn restyle(&mut self, src: &impl Source, id: u32) {
        if let Some(&n) = self.map.get(&id) {
            let _ = self.tree.set_style(n, style::of(src, id));
            self.touched.insert(n);
            self.note(src, id);
        }
    }

    /// Re-reads only the given layout properties of a node; properties whose effect depends
    /// on others (`position`, `display`, inherited ones) read the node whole.
    pub fn restyle_props(&mut self, src: &impl Source, id: u32, props: &[u16]) {
        let Some(&n) = self.map.get(&id) else {
            return;
        };
        let Ok(old) = self.tree.style(n) else {
            return;
        };
        let mut patched = old.clone();
        if style::patch(src, id, &mut patched, props) {
            let _ = self.tree.set_style(n, patched);
            self.touched.insert(n);
            // only the size limits can bring or drop a keyword; sticky reads the node whole
            if props.iter().any(|p| {
                matches!(
                    *p,
                    prop::MIN_WIDTH | prop::MIN_HEIGHT | prop::MAX_WIDTH | prop::MAX_HEIGHT
                )
            }) {
                self.note(src, id);
            }
        } else {
            self.restyle(src, id);
        }
    }

    /// Re-reads the layout properties of a node and all its descendants, for inherited
    /// properties (`font_size` for `em`, `layout_direction`).
    pub fn restyle_subtree(&mut self, src: &impl Source, id: u32) {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            self.restyle(src, id);
            if self.map.contains_key(&id) {
                stack.extend(src.children(id));
            }
        }
    }

    /// Re-reads the children of the given nodes. All of them are cleared first, so a child
    /// that moved between two of them ends up only under its new parent.
    pub fn rechild(&mut self, src: &impl Source, ids: &[u32]) {
        for id in ids {
            if let Some(&n) = self.map.get(id) {
                if let Ok(old) = self.tree.children(n) {
                    self.orphans.extend(old);
                }
                let _ = self.tree.set_children(n, &[]);
            }
        }
        for &id in ids {
            if self.map.contains_key(&id) {
                self.set_children(src, id);
            }
        }
    }

    /// Re-reads every node, for example after a rejected `STRICT` batch.
    pub fn restyle_all(&mut self, src: &impl Source) {
        let ids: Vec<u32> = self.map.keys().copied().collect();
        for id in &ids {
            self.restyle(src, *id);
        }
        self.rechild(src, &ids);
    }

    /// The Taffy node of `id`, creating it and its whole subtree if needed. Iterative, so
    /// that the depth limit of spec 05.7 cannot exhaust the stack here.
    fn ensure(&mut self, src: &impl Source, id: u32) -> Option<tf::NodeId> {
        if let Some(&n) = self.map.get(&id) {
            return Some(n);
        }
        let n = self.create(src, id)?;
        let mut pending = vec![id];
        while let Some(parent) = pending.pop() {
            for child in src.children(parent) {
                if !self.map.contains_key(&child) && self.create(src, child).is_some() {
                    pending.push(child);
                }
            }
            self.link_children(src, parent);
        }
        Some(n)
    }

    fn create(&mut self, src: &impl Source, id: u32) -> Option<tf::NodeId> {
        let n = self
            .tree
            .new_leaf_with_context(style::of(src, id), id)
            .ok()?;
        self.map.insert(id, n);
        self.touched.insert(n);
        self.note(src, id);
        Some(n)
    }

    /// Sets the Taffy children of `id` to the nodes already created for its children.
    fn link_children(&mut self, src: &impl Source, id: u32) {
        let kids: Vec<tf::NodeId> = src
            .children(id)
            .into_iter()
            .filter_map(|c| self.map.get(&c).copied())
            .collect();
        if let Some(&n) = self.map.get(&id) {
            let _ = self.tree.set_children(n, &kids);
            // a child that moved here must be placed again even if its own layout is the same
            self.touched.insert(n);
            self.touched.extend(kids);
        }
    }

    fn set_children(&mut self, src: &impl Source, id: u32) {
        for child in src.children(id) {
            self.ensure(src, child);
        }
        self.link_children(src, id);
    }

    /// Lays out the windows in `roots` (node, content size, scale factor) that changed and
    /// returns the nodes whose snapped rectangle changed. Only changed subtrees are visited
    /// (spec 10.2: cost proportional to the changes).
    pub fn pass(&mut self, src: &impl Source, roots: &[(u32, [f32; 2], f32)]) -> Vec<(u32, Rect)> {
        self.pass_with(src, roots, &[])
    }

    /// [`Layout::pass`] with the open overlays, laid out after the windows in opening order so
    /// that their anchors are placed already (spec 16.5).
    pub fn pass_with(
        &mut self,
        src: &impl Source,
        roots: &[(u32, [f32; 2], f32)],
        overlays: &[overlay::OverlayRoot],
    ) -> Vec<(u32, Rect)> {
        // everything from a touched node up to its window must be visited again; the walk also
        // finds how deep the changes reach, for the stack Taffy needs
        // overlays placed before and closed since (also off the UI thread) lose their places
        let stale: Vec<u32> = self
            .overlays
            .keys()
            .copied()
            .filter(|id| !overlays.iter().any(|o| o.root == *id))
            .collect();
        for id in stale {
            self.unplace_root(id);
        }
        let mut on_path: IdMap<tf::NodeId, usize> = IdMap::default();
        let mut chain = Vec::new();
        for &n in &self.touched {
            let mut cur = Some(n);
            let mut base = 0;
            while let Some(c) = cur {
                if let Some(&d) = on_path.get(&c) {
                    base = d + 1;
                    break;
                }
                chain.push(c);
                cur = self.tree.parent(c);
            }
            for (i, c) in chain.drain(..).rev().enumerate() {
                on_path.insert(c, base + i);
            }
        }
        self.touched.clear();
        self.resolve_keywords(src, |n| on_path.contains_key(&n));
        let path_depth = on_path.values().copied().max().unwrap_or(0);
        let mut changed = Vec::new();
        let mut visited = IdSet::default();
        self.visits = 0;
        for &(root, size, scale) in roots {
            let window = Window {
                root,
                size,
                scale,
                path_depth,
                overlay: None,
            };
            self.compute(src, window, &on_path, &mut changed, &mut visited);
        }
        for o in overlays {
            let window = Window {
                root: o.root,
                size: [o.area.width, o.area.height],
                scale: o.scale,
                path_depth,
                overlay: Some(*o),
            };
            self.compute(src, window, &on_path, &mut changed, &mut visited);
        }
        // nodes created during this pass are laid out already
        self.touched.clear();
        // a node that lost its parent and was not placed again has no rectangle any more
        for n in std::mem::take(&mut self.orphans) {
            if !visited.contains(&n) {
                self.unplace(n);
            }
        }
        changed
    }

    /// Takes the rectangles of a closed overlay (spec 16.5): it is no longer hit, drawn or
    /// reported until it opens again.
    pub fn unplace_root(&mut self, id: u32) {
        if let Some(&n) = self.map.get(&id) {
            self.unplace(n);
        }
        self.windows.remove(&id);
        self.overlays.remove(&id);
    }

    /// Removes the rectangles of `n` and its subtree.
    fn unplace(&mut self, n: tf::NodeId) {
        let mut stack = vec![n];
        while let Some(n) = stack.pop() {
            if let Some(id) = self.tree.get_node_context(n)
                && self.placed.remove(id).is_some()
                && let Ok(kids) = self.tree.children(n)
            {
                stack.extend(kids);
            }
        }
    }

    fn compute(
        &mut self,
        src: &impl Source,
        window: Window,
        on_path: &IdMap<tf::NodeId, usize>,
        changed: &mut Vec<(u32, Rect)>,
        visited: &mut IdSet<tf::NodeId>,
    ) {
        let Window {
            root,
            size,
            scale,
            path_depth,
            overlay,
        } = window;
        let size = size.map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let anchor = overlay.map(|o| match o.anchor {
            overlay::Anchor::Rect(r) => r,
            overlay::Anchor::Node(id) => self.placed.get(&id).map_or(
                Rect {
                    x: o.area.x,
                    y: o.area.y,
                    width: 0.0,
                    height: 0.0,
                },
                |p| p.rect,
            ),
        });
        // an overlay is walked again when its anchor or its placement input changed
        let moved = match (overlay, anchor) {
            (Some(o), Some(a)) => self.overlays.insert(root, (o, a)) != Some((o, a)),
            _ => false,
        };
        let resized = self.windows.insert(root, (size, scale)) != Some((size, scale)) || moved;
        let Some(top) = self.ensure(src, root) else {
            return;
        };
        // nodes created just now are on no path yet; nothing else reads `touched` in the pass
        if !self.keywords.is_empty() {
            let fresh: IdSet<tf::NodeId> = self.touched.drain().collect();
            self.resolve_keywords(src, |n| fresh.contains(&n));
        }
        if !resized && !on_path.contains_key(&top) {
            return;
        }
        let mut root_style = style::of(src, root);
        // resolve_keywords put lengths for `min_content` and `max_content` on the root;
        // style::of has none for them, so they are kept
        if let (Some(units), Ok(current)) = (self.keywords.get(&root), self.tree.style(top)) {
            use crate::schema::enums::unit;
            let keyword = |u: u32| matches!(u, unit::MIN_CONTENT | unit::MAX_CONTENT);
            if keyword(units[0]) {
                root_style.min_size.width = current.min_size.width;
            }
            if keyword(units[1]) {
                root_style.min_size.height = current.min_size.height;
            }
            if keyword(units[2]) {
                root_style.max_size.width = current.max_size.width;
            }
            if keyword(units[3]) {
                root_style.max_size.height = current.max_size.height;
            }
        }
        let available = if let (Some(o), Some(anchor)) = (overlay, anchor) {
            // spec 16.5 step 4: an overlay sizes itself by its content, at most the area
            let limit = |d: tf::LengthPercentageAuto, v: f32| {
                if d.is_auto() {
                    tf::LengthPercentageAuto::length(v)
                } else {
                    d
                }
            };
            root_style.max_size = tf::Size {
                width: limit(root_style.max_size.width, o.area.width),
                height: limit(root_style.max_size.height, o.area.height),
            };
            if o.match_width && root_style.min_size.width.is_auto() {
                root_style.min_size.width = tf::LengthPercentageAuto::length(anchor.width);
            }
            tf::Size {
                width: tf::AvailableSpace::MaxContent,
                height: tf::AvailableSpace::MaxContent,
            }
        } else {
            // spec 11.3: the window's size is its content size, not a property of the layout
            root_style.size = tf::Size {
                width: tf::Dimension::length(size[0]),
                height: tf::Dimension::length(size[1]),
            };
            tf::Size {
                width: tf::AvailableSpace::Definite(size[0]),
                height: tf::AvailableSpace::Definite(size[1]),
            }
        };
        if self.tree.style(top).ok() != Some(&root_style) {
            let _ = self.tree.set_style(top, root_style);
        }
        // Taffy recurses once per tree level; at the depth limit of spec 05.7 that needs more
        // than the 1 MiB main thread stack of Windows. The stack grows only when the levels
        // this pass can reach need more than is left, so shallow trees never allocate.
        let depth = self
            .depths
            .get(&root)
            .copied()
            .unwrap_or(MAX_DEPTH)
            .max(path_depth);
        let red_zone = ((depth + 32) * STACK_PER_LEVEL).min(LAYOUT_STACK);
        let tree = &mut self.tree;
        let measure =
            |inputs: tf::LayoutInput, _: tf::NodeId, id: Option<&mut u32>, style: &tf::Style| {
                measure_leaf(src, inputs, id, style)
            };
        if stacker::maybe_grow(red_zone, 2 * LAYOUT_STACK, || {
            tree.compute_layout_with_measure(top, available, measure)
        })
        .is_err()
        {
            return;
        }
        // spec 16.5 steps 2 and 3: the overlay's corner from its size and its anchor
        let origin = match (overlay, anchor, self.tree.layout(top)) {
            (Some(o), Some(anchor), Ok(lay)) => overlay::place(
                anchor,
                [lay.size.width, lay.size.height],
                o.placement,
                o.offset,
                o.flip,
                o.area,
            ),
            _ => [0.0, 0.0],
        };
        let mut deepest = 0;
        // (node, depth, parent origin, parent moved): a child whose parent did not move, whose
        // own geometry is unchanged and that holds nothing touched keeps its whole subtree
        let mut stack: Vec<Visit> = vec![(top, 0usize, [0.0f32, 0.0f32], true, None)];
        while let Some((node, level, parent, parent_moved, place)) = stack.pop() {
            let (Ok(lay), Some(&id)) = (self.tree.layout(node), self.tree.get_node_context(node))
            else {
                continue;
            };
            visited.insert(node);
            self.visits += 1;
            deepest = deepest.max(level);
            let (x, y) = if node == top {
                // the root sits at the window origin, an overlay where it was placed
                (origin[0], origin[1])
            } else if let Some([px, py]) = place {
                // a row of a virtual list sits where its row starts (spec 11.9)
                (px, py)
            } else {
                (lay.location.x, lay.location.y)
            };
            let (pad, bor) = (lay.padding, lay.border);
            let geometry = [
                x,
                y,
                lay.size.width,
                lay.size.height,
                pad.left,
                pad.right,
                pad.top,
                pad.bottom,
                bor.left,
                bor.right,
                bor.top,
                bor.bottom,
            ];
            let old = self.placed.get(&id).copied();
            // a sticky node depends on its scroll ancestor and its parent, so it is placed again
            // whenever it is reached
            let sticky = self.sticky.get(&id).copied();
            if !(parent_moved || resized || on_path.contains_key(&node) || sticky.is_some())
                && old.is_some_and(|p| bits(&p.geometry) == bits(&geometry))
            {
                continue;
            }
            // spec 11.2: display none removes the node and its subtree from layout
            if self
                .tree
                .style(node)
                .is_ok_and(|s| s.display == tf::Display::None)
            {
                self.unplace(node);
                continue;
            }
            let mut origin = [parent[0] + x, parent[1] + y];
            if let Some(stick) = sticky {
                let shift = self.sticky_shift(src, node, origin, lay, stick);
                origin = [origin[0] + shift[0], origin[1] + shift[1]];
            }
            let rect = snap(origin[0], origin[1], lay.size.width, lay.size.height, scale);
            // a new scale factor (a node moved between windows) snaps the subtree again
            let moved = old.is_none_or(|p| {
                bits(&p.origin) != bits(&origin) || p.scale.to_bits() != scale.to_bits()
            });
            let content = Rect {
                x: origin[0] + bor.left + pad.left,
                y: origin[1] + bor.top + pad.top,
                width: (lay.size.width - bor.left - bor.right - pad.left - pad.right).max(0.0),
                height: (lay.size.height - bor.top - bor.bottom - pad.top - pad.bottom).max(0.0),
            };
            // a scroll node moves its children by its position, clamped to the content
            let size = [lay.size.width, lay.size.height];
            let reference = src
                .scroll_offset(id)
                .map(|w| w[1])
                .filter(|y| y.is_finite())
                .or_else(|| old.and_then(|p| p.scroll).map(|(pos, _)| pos[1]))
                .unwrap_or(0.0);
            let virtual_list = src
                .virtual_list(id)
                .map(|spec| self.measure_rows(node, id, spec, reference));
            if virtual_list.is_none() {
                // a list that stopped being virtual forgets its rows
                self.virtuals.remove(&id);
            }
            // spec 11: with right to left a horizontal scroll area starts at the right; its
            // position counts leftwards from there
            let rtl = src.scroll_offset(id).is_some()
                && src.fixed(id, prop::LAYOUT_DIRECTION)[0]
                    == crate::schema::enums::layout_direction::RTL;
            let scroll = src.scroll_offset(id).map(|want| {
                let (max, anchor) = match &virtual_list {
                    Some(v) => (
                        [
                            self.scroll_max(node, size, pad, bor, rtl)[0],
                            (v.content + pad.top + pad.bottom + bor.top + bor.bottom - size[1])
                                .max(0.0),
                        ],
                        v.anchor,
                    ),
                    None => (self.scroll_max(node, size, pad, bor, rtl), 0.0),
                };
                // an infinite position is the end (`stick_to_end`); NaN is the start
                let clamp = |v: f32, m: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, m) };
                (
                    [clamp(want[0], max[0]), clamp(want[1] + anchor, max[1])],
                    max,
                )
            });
            if let (Some(v), Some((pos, _))) = (&virtual_list, scroll) {
                let view = size[1] - pad.top - pad.bottom - bor.top - bor.bottom;
                self.visible_rows(id, v.spec, pos[1], view.max(0.0));
            }
            let offset = scroll.map_or([0.0; 2], |(o, _)| o);
            if scroll.is_some() {
                self.scrolls.insert(id);
            } else {
                self.scrolls.remove(&id);
            }
            let kids_moved = moved
                || virtual_list.is_some()
                || old.is_none_or(|p| {
                    p.scroll.map(|(o, _)| bits(&o)) != scroll.map(|(o, _)| bits(&o))
                });
            self.placed.insert(
                id,
                Placed {
                    geometry,
                    origin,
                    scale,
                    rect,
                    content,
                    scroll,
                },
            );
            if old.is_none_or(|p| p.rect != rect) {
                changed.push((id, rect));
            }
            if let Ok(kids) = self.tree.children(node) {
                // rows of a virtual list are placed relative to the scroll position in f64, so
                // they stay exact far down a long list
                let places = virtual_list
                    .map(|v| self.row_places(node, id, v.spec, &kids, offset[1]))
                    .unwrap_or_default();
                let x = if rtl {
                    origin[0] + offset[0]
                } else {
                    origin[0] - offset[0]
                };
                let at = if places.is_empty() {
                    [x, origin[1] - offset[1]]
                } else {
                    [x, origin[1]]
                };
                stack.extend(
                    kids.into_iter()
                        .enumerate()
                        .rev()
                        .map(|(i, k)| (k, level + 1, at, kids_moved, places.get(i).copied())),
                );
            }
        }
        // a full walk measures the depth; a partial one can only add to it
        let known = self.depths.entry(root).or_insert(0);
        *known = if resized {
            deepest
        } else {
            (*known).max(deepest)
        };
    }

    /// spec 11.5: how far a sticky node at `origin` moves to stay at its edge of the nearest
    /// `scroll` ancestor's padding box, at most so far that its margin box stays inside its
    /// parent's content box (a parent that is the scroll node itself does not limit it: its
    /// content scrolls). Without a scroll ancestor nothing moves.
    fn sticky_shift(
        &self,
        src: &impl Source,
        node: tf::NodeId,
        origin: [f32; 2],
        lay: &tf::Layout,
        (edge, offset): (u32, f32),
    ) -> [f32; 2] {
        use crate::schema::enums::sticky;
        let parent = self.tree.parent(node);
        let mut cur = parent;
        let port = loop {
            let Some(n) = cur else {
                return [0.0; 2];
            };
            if let Some(&id) = self.tree.get_node_context(n)
                && src.node_type(id) == Some(NodeType::Scroll)
                && let Some(p) = self.placed.get(&id)
            {
                // the padding box: border box less the border
                let g = p.geometry;
                break [
                    p.origin[0] + g[8],
                    p.origin[1] + g[10],
                    p.origin[0] + g[2] - g[9],
                    p.origin[1] + g[3] - g[11],
                ];
            }
            cur = self.tree.parent(n);
        };
        let limits = parent
            .filter(|p| Some(*p) != cur)
            .and_then(|p| self.tree.get_node_context(p))
            .and_then(|id| self.placed.get(id))
            .map(|p| {
                [
                    p.content.x,
                    p.content.y,
                    p.content.x + p.content.width,
                    p.content.y + p.content.height,
                ]
            });
        let m = lay.margin;
        let (w, h) = (lay.size.width, lay.size.height);
        let (start, end, size, margins, axis) = match edge {
            sticky::TOP | sticky::BOTTOM => (port[1], port[3], h, (m.top, m.bottom), 1),
            _ => (port[0], port[2], w, (m.left, m.right), 0),
        };
        let at = origin[axis];
        let shift = if matches!(edge, sticky::TOP | sticky::LEFT) {
            // pushed forward up to the parent's far edge
            let room = limits.map_or(f32::INFINITY, |l| l[axis + 2] - (at + size + margins.1));
            (start + offset - at).min(room).max(0.0)
        } else {
            // pulled back down to the parent's near edge
            let room = limits.map_or(f32::NEG_INFINITY, |l| l[axis] - (at - margins.0));
            (end - offset - (at + size)).max(room).min(0.0)
        };
        let mut out = [0.0; 2];
        if shift.is_finite() {
            out[axis] = shift;
        }
        out
    }

    /// Resolves `min_content` and `max_content` in the minimum and maximum sizes of the nodes
    /// that are `due` (on the path of this pass's changes, or new) (spec 04.2): Taffy has no such
    /// keywords there, so each is measured on a copy of its subtree and gets the length.
    /// Deepest first, so a measured node's copy holds the resolved sizes of its descendants. A
    /// height uses the content height at the max-content width.
    fn resolve_keywords(&mut self, src: &impl Source, due: impl Fn(tf::NodeId) -> bool) {
        let mut due: Vec<(usize, u32, tf::NodeId)> = self
            .keywords
            .keys()
            .filter_map(|id| {
                let n = *self.map.get(id)?;
                due(n).then(|| {
                    let depth =
                        std::iter::successors(self.tree.parent(n), |p| self.tree.parent(*p))
                            .count();
                    (depth, *id, n)
                })
            })
            .collect();
        due.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, id, n) in due {
            let (Some(&units), Ok(current)) = (self.keywords.get(&id), self.tree.style(n)) else {
                continue;
            };
            let mut style = current.clone();
            // the content alone: the node's own sizes do not count
            let mut own = style.clone();
            own.size = tf::Size::auto();
            own.min_size = tf::Size::auto();
            own.max_size = tf::Size::auto();
            let Some([min, max, height]) = self.measure_copy(src, n, own, f32::INFINITY) else {
                continue;
            };
            let pick = |u: u32, current: tf::LengthPercentageAuto, width: bool| {
                use crate::schema::enums::unit;
                let v = match (u, width) {
                    (unit::MIN_CONTENT, true) => min,
                    (unit::MAX_CONTENT, true) => max,
                    (unit::MIN_CONTENT | unit::MAX_CONTENT, false) => height,
                    _ => return current,
                };
                tf::LengthPercentageAuto::length(v)
            };
            style.min_size = tf::Size {
                width: pick(units[0], style.min_size.width, true),
                height: pick(units[1], style.min_size.height, false),
            };
            style.max_size = tf::Size {
                width: pick(units[2], style.max_size.width, true),
                height: pick(units[3], style.max_size.height, false),
            };
            if &style != current {
                let _ = self.tree.set_style(n, style);
            }
        }
    }

    /// The snapped border box of a node from the last pass, in window coordinates.
    pub fn rect(&self, id: u32) -> Option<Rect> {
        self.placed.get(&id).map(|p| p.rect)
    }

    /// The content box (inside border and padding) of a node, unrounded, in window
    /// coordinates; text is laid out in it.
    pub fn content(&self, id: u32) -> Option<Rect> {
        self.placed.get(&id).map(|p| p.content)
    }

    /// spec 09.3 `node_content_size`: min-content width, max-content width and the height
    /// at `width` (infinite: no limit) of a node that was laid out. It is measured on a copy
    /// of its subtree, so the layout of this frame and Taffy's caches stay as they are; the
    /// node's own position and margins do not count.
    pub fn content_size(&self, src: &impl Source, id: u32, width: f32) -> Option<[f32; 3]> {
        let &node = self.map.get(&id)?;
        self.placed.get(&id)?;
        // the node itself as its properties say, not as its parent or window sized it
        self.measure_copy(src, node, style::of(src, id), width)
    }

    /// Min-content width, max-content width and the height at `width` (infinite: no limit) of
    /// a copy of `node`'s subtree with `root_style` as the node's style.
    fn measure_copy(
        &self,
        src: &impl Source,
        node: tf::NodeId,
        root_style: tf::Style,
        width: f32,
    ) -> Option<[f32; 3]> {
        // the subtree in breadth-first order: node, depth, and where its children start
        let mut order: Vec<(tf::NodeId, usize, std::ops::Range<usize>)> = vec![(node, 0, 0..0)];
        let mut i = 0;
        while let Some(&(n, level, _)) = order.get(i) {
            let kids = self.tree.children(n).unwrap_or_default();
            let start = order.len();
            order.extend(kids.into_iter().map(|k| (k, level + 1, 0..0)));
            let end = order.len();
            if let Some(entry) = order.get_mut(i) {
                entry.2 = start..end;
            }
            i += 1;
        }
        let depth = order.last().map_or(0, |(_, level, _)| *level);
        let mut scratch: tf::TaffyTree<u32> = tf::TaffyTree::with_capacity(order.len());
        scratch.disable_rounding();
        // the copy of each entry of `order`, made children first
        let mut copies: Vec<Option<tf::NodeId>> = vec![None; order.len()];
        let mut root_style = Some(root_style);
        for (index, (n, _, kids)) in order.iter().enumerate().rev() {
            let style = if *n == node {
                root_style.take()?
            } else {
                self.tree.style(*n).ok()?.clone()
            };
            let kids: Vec<tf::NodeId> = copies
                .get(kids.clone())?
                .iter()
                .flatten()
                .copied()
                .collect();
            let copy = scratch.new_with_children(style, &kids).ok()?;
            if let Some(&context) = self.tree.get_node_context(*n) {
                scratch.set_node_context(copy, Some(context)).ok()?;
            }
            *copies.get_mut(index)? = Some(copy);
        }
        let root = copies.first().copied().flatten()?;
        let red_zone = ((depth + 32) * STACK_PER_LEVEL).min(LAYOUT_STACK);
        let size_at = |scratch: &mut tf::TaffyTree<u32>,
                       space: tf::AvailableSpace|
         -> Option<tf::Size<f32>> {
            let available = tf::Size {
                width: space,
                height: tf::AvailableSpace::MaxContent,
            };
            let measure =
                |inputs: tf::LayoutInput,
                 _: tf::NodeId,
                 id: Option<&mut u32>,
                 style: &tf::Style| measure_leaf(src, inputs, id, style);
            stacker::maybe_grow(red_zone, 2 * LAYOUT_STACK, || {
                scratch.compute_layout_with_measure(root, available, measure)
            })
            .ok()?;
            scratch.layout(root).ok().map(|l| l.size)
        };
        let min = size_at(&mut scratch, tf::AvailableSpace::MinContent)?.width;
        let max = size_at(&mut scratch, tf::AvailableSpace::MaxContent)?.width;
        let height = if width < f32::INFINITY {
            // a node without a width of its own fills the width it is given
            let width = width.max(0.0);
            let mut style = scratch.style(root).ok()?.clone();
            if style.size.width.is_auto() {
                style.size.width = tf::Dimension::length(width);
                scratch.set_style(root, style).ok()?;
            }
            size_at(&mut scratch, tf::AvailableSpace::Definite(width))?.height
        } else {
            size_at(&mut scratch, tf::AvailableSpace::MaxContent)?.height
        };
        Some([min, max, height])
    }

    /// The nodes that have a scroll position.
    pub fn scroll_nodes(&self) -> impl Iterator<Item = u32> + '_ {
        self.scrolls.iter().copied()
    }

    /// A `scroll` node's position and maximum from the last pass.
    pub fn scroll(&self, id: u32) -> Option<([f32; 2], [f32; 2])> {
        self.placed.get(&id).and_then(|p| p.scroll)
    }

    /// Measures the children of a virtual list as rows `first..` (spec 11.9). Rows that lie
    /// above the view at `reference` (the position wanted in this pass) and measure
    /// differently shift the position by the difference (`scroll_anchoring`).
    fn measure_rows(
        &mut self,
        node: tf::NodeId,
        id: u32,
        spec: VirtualSpec,
        reference: f32,
    ) -> Placement {
        let kids = self.tree.children(node).unwrap_or_default();
        let heights: Vec<f32> = kids
            .iter()
            .map(|k| self.tree.layout(*k).map_or(0.0, |l| l.size.height))
            .collect();
        let state = self.virtuals.entry(id).or_default();
        state.rows.fit(spec.count, spec.estimate);
        let mut anchor = 0.0f32;
        let first = spec.first as usize;
        for (i, height) in heights.into_iter().enumerate() {
            let row = first + i;
            let old_size = state.rows.size(row);
            // the row's end before this measurement, in the coordinates of `reference`
            // shifted by what earlier rows of this pass already moved
            let end = state.rows.offset(row) + f64::from(old_size);
            let delta = state.rows.measure(row, height);
            if spec.anchoring && end <= f64::from(reference + anchor) {
                anchor += delta;
            }
        }
        state.anchor = anchor;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the content size only bounds the scroll position, which is f32"
        )]
        let content = state.rows.total() as f32;
        Placement {
            spec,
            content,
            anchor,
        }
    }

    /// Where each child of a virtual list sits, relative to its parent's origin less the
    /// scroll position `pos`.
    fn row_places(
        &self,
        node: tf::NodeId,
        id: u32,
        spec: VirtualSpec,
        kids: &[tf::NodeId],
        pos: f32,
    ) -> Vec<[f32; 2]> {
        let Some(state) = self.virtuals.get(&id) else {
            return Vec::new();
        };
        let top = self
            .tree
            .layout(node)
            .map_or(0.0, |l| l.padding.top + l.border.top);
        kids.iter()
            .enumerate()
            .map(|(i, kid)| {
                let x = self.tree.layout(*kid).map_or(0.0, |l| l.location.x);
                let row = spec.first as usize + i;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "near the view the difference is small"
                )]
                let y = (state.rows.offset(row) - f64::from(pos)) as f32;
                [x, top + y]
            })
            .collect()
    }

    /// The scroll anchoring shift of the last pass of a virtual list.
    pub fn anchor_shift(&self, id: u32) -> f32 {
        self.virtuals.get(&id).map_or(0.0, |v| v.anchor)
    }

    /// The rows a virtual list needs at scroll position `pos` in a view of `view` px.
    fn visible_rows(&mut self, id: u32, spec: VirtualSpec, pos: f32, view: f32) {
        let Some(state) = self.virtuals.get_mut(&id) else {
            return;
        };
        if state.rows.is_empty() {
            state.range = None;
            return;
        }
        let (pos, view) = (f64::from(pos), f64::from(view));
        let first = state.rows.row_at(pos);
        let last = state.rows.row_at((pos + view - 0.001).max(pos));
        let rows = u32::try_from(state.rows.len()).unwrap_or(u32::MAX);
        let first = u32::try_from(first)
            .unwrap_or(0)
            .saturating_sub(spec.overscan);
        let last = u32::try_from(last)
            .unwrap_or(0)
            .saturating_add(spec.overscan)
            .min(rows - 1);
        state.range = Some((first, last));
    }

    /// How far a node's children reach past its box: the far edges of all children plus the
    /// end padding and border, less the node's size. With `rtl` the horizontal end is the
    /// left: how far the children reach past the left edge.
    fn scroll_max(
        &self,
        node: tf::NodeId,
        size: [f32; 2],
        pad: tf::Rect<f32>,
        bor: tf::Rect<f32>,
        rtl: bool,
    ) -> [f32; 2] {
        let mut far = [0.0f32; 2];
        let mut near = size[0];
        for kid in self.tree.children(node).unwrap_or_default() {
            // the end margin belongs to the scrollable content (as in CSS)
            if let Ok(l) = self.tree.layout(kid) {
                far[0] = far[0].max(l.location.x + l.size.width + l.margin.right);
                far[1] = far[1].max(l.location.y + l.size.height + l.margin.bottom);
                near = near.min(l.location.x - l.margin.left);
            }
        }
        let x = if rtl {
            pad.left + bor.left - near
        } else {
            far[0] + pad.right + bor.right - size[0]
        };
        [
            x.max(0.0),
            (far[1] + pad.bottom + bor.bottom - size[1]).max(0.0),
        ]
    }
}

#[cfg(test)]
mod tests;
