//! Layout (spec 11): turns the layout properties of the node tree into border boxes in window
//! coordinates. Taffy computes flex and block layout behind this module's own types, so it
//! stays replaceable (architecture.md, "Building blocks behind interfaces").
//!
//! The Taffy tree mirrors the node tree and is updated incrementally: only restyled nodes and
//! nodes whose children changed are touched, and Taffy's caches skip unchanged subtrees.

mod style;

use std::collections::{HashMap, HashSet};

use taffy as tf;

use crate::schema::NodeType;

/// What layout reads from the node tree; implemented by the context (architecture.md: layout
/// sits below the context and sees it only through this trait).
pub trait Source {
    /// Type of a live node.
    fn node_type(&self, id: u32) -> Option<NodeType>;
    /// Children of a node in tree order.
    fn children(&self, id: u32) -> Vec<u32>;
    /// Effective value of a fixed-size property (spec 07.1).
    fn fixed(&self, id: u32, prop: u16) -> [u32; 4];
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

/// The layout state of one context.
pub struct Layout {
    tree: tf::TaffyTree<u32>,
    map: HashMap<u32, tf::NodeId>,
    /// Snapped border boxes in window coordinates, per node, from the last pass.
    rects: HashMap<u32, Rect>,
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
            map: HashMap::new(),
            rects: HashMap::new(),
        }
    }
}

impl Layout {
    /// Forgets a destroyed node.
    pub fn remove(&mut self, id: u32) {
        if let Some(n) = self.map.remove(&id) {
            let _ = self.tree.remove(n);
        }
        self.rects.remove(&id);
    }

    /// Re-reads the layout properties of a node.
    pub fn restyle(&mut self, src: &impl Source, id: u32) {
        if let Some(&n) = self.map.get(&id) {
            let _ = self.tree.set_style(n, style::of(src, id));
        }
    }

    /// Re-reads the children of the given nodes. All of them are cleared first, so a child
    /// that moved between two of them ends up only under its new parent.
    pub fn rechild(&mut self, src: &impl Source, ids: &[u32]) {
        for id in ids {
            if let Some(&n) = self.map.get(id) {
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

    fn ensure(&mut self, src: &impl Source, id: u32) -> Option<tf::NodeId> {
        if let Some(&n) = self.map.get(&id) {
            return Some(n);
        }
        let n = self
            .tree
            .new_leaf_with_context(style::of(src, id), id)
            .ok()?;
        self.map.insert(id, n);
        self.set_children(src, id);
        Some(n)
    }

    fn set_children(&mut self, src: &impl Source, id: u32) {
        let kids: Vec<tf::NodeId> = src
            .children(id)
            .into_iter()
            .filter_map(|c| self.ensure(src, c))
            .collect();
        if let Some(&n) = self.map.get(&id) {
            let _ = self.tree.set_children(n, &kids);
        }
    }

    /// Lays out every window in `roots` (node, content size, scale factor) and returns the
    /// nodes whose snapped rectangle changed since the last pass. Nodes outside every window
    /// lose their rectangle.
    pub fn pass(&mut self, src: &impl Source, roots: &[(u32, [f32; 2], f32)]) -> Vec<(u32, Rect)> {
        let mut changed = Vec::new();
        let mut seen = HashSet::new();
        for &(root, size, scale) in roots {
            self.compute(src, root, size, scale, &mut changed, &mut seen);
        }
        self.rects.retain(|id, _| seen.contains(id));
        changed
    }

    fn compute(
        &mut self,
        src: &impl Source,
        root: u32,
        size: [f32; 2],
        scale: f32,
        changed: &mut Vec<(u32, Rect)>,
        seen: &mut HashSet<u32>,
    ) {
        let Some(n) = self.ensure(src, root) else {
            return;
        };
        let size = size.map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
        // spec 11.3: the window's size is its content size, not a property of the layout
        let mut root_style = style::of(src, root);
        root_style.size = tf::Size {
            width: tf::Dimension::length(size[0]),
            height: tf::Dimension::length(size[1]),
        };
        if self.tree.style(n).ok() != Some(&root_style) {
            let _ = self.tree.set_style(n, root_style);
        }
        let available = tf::Size {
            width: tf::AvailableSpace::Definite(size[0]),
            height: tf::AvailableSpace::Definite(size[1]),
        };
        if self.tree.compute_layout(n, available).is_err() {
            return;
        }
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let mut stack = vec![(n, 0.0f32, 0.0f32)];
        while let Some((node, px, py)) = stack.pop() {
            let (Ok(l), Some(&id)) = (self.tree.layout(node), self.tree.get_node_context(node))
            else {
                continue;
            };
            // the root sits at the window origin
            let (x, y) = if node == n {
                (0.0, 0.0)
            } else {
                (px + l.location.x, py + l.location.y)
            };
            // spec 11.2: display none removes the node and its subtree from layout
            if self
                .tree
                .style(node)
                .is_ok_and(|s| s.display == tf::Display::None)
            {
                continue;
            }
            seen.insert(id);
            let rect = snap(x, y, l.size.width, l.size.height, scale);
            if self.rects.insert(id, rect) != Some(rect) {
                changed.push((id, rect));
            }
            if let Ok(kids) = self.tree.children(node) {
                stack.extend(kids.into_iter().rev().map(|k| (k, x, y)));
            }
        }
    }

    /// The snapped border box of a node from the last pass, in window coordinates.
    pub fn rect(&self, id: u32) -> Option<Rect> {
        self.rects.get(&id).copied()
    }
}

#[cfg(test)]
mod tests;
