use std::collections::HashMap;

use super::*;
use crate::schema::{PropertyInfo, enums, prop};

/// Node type, children and the property words set on it.
type TestNode = (NodeType, Vec<u32>, HashMap<u16, [u32; 4]>);

/// A tree described in the test.
#[derive(Default)]
struct Tree {
    nodes: HashMap<u32, TestNode>,
}

impl Tree {
    fn node(&mut self, id: u32, ty: NodeType, children: &[u32]) -> &mut Self {
        self.nodes
            .insert(id, (ty, children.to_vec(), HashMap::new()));
        self
    }

    fn set(&mut self, id: u32, p: u16, w: [u32; 4]) -> &mut Self {
        if let Some(n) = self.nodes.get_mut(&id) {
            n.2.insert(p, w);
        }
        self
    }

    fn px(&mut self, id: u32, p: u16, v: f32) -> &mut Self {
        self.set(id, p, [v.to_bits(), enums::unit::PX, 0, 0])
    }
}

impl Source for Tree {
    fn node_type(&self, id: u32) -> Option<NodeType> {
        self.nodes.get(&id).map(|n| n.0)
    }

    fn children(&self, id: u32) -> Vec<u32> {
        self.nodes.get(&id).map(|n| n.1.clone()).unwrap_or_default()
    }

    fn fixed(&self, id: u32, p: u16) -> [u32; 4] {
        if let Some(w) = self.nodes.get(&id).and_then(|n| n.2.get(&p)) {
            return *w;
        }
        match PropertyInfo::get(p).map(|i| i.default) {
            Some(crate::schema::DefaultValue::Fixed(w)) => w,
            _ => [0; 4],
        }
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn row_with_grow_and_padding() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2])
        .node(2, NodeType::Box, &[3, 4])
        .node(3, NodeType::Box, &[])
        .node(4, NodeType::Box, &[]);
    t.set(2, prop::FLEX_GROW, [1.0f32.to_bits(), 0, 0, 0])
        .px(2, prop::PADDING_LEFT, 10.0)
        .px(2, prop::PADDING_TOP, 10.0)
        .px(2, prop::HEIGHT, 100.0)
        .px(3, prop::WIDTH, 50.0)
        .set(4, prop::FLEX_GROW, [1.0f32.to_bits(), 0, 0, 0]);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [400.0, 300.0], 1.0)]);
    assert_eq!(l.rect(1), Some(rect(0.0, 0.0, 400.0, 300.0)));
    // box 2 grows to the window width; its height is set
    assert_eq!(l.rect(2), Some(rect(0.0, 0.0, 400.0, 100.0)));
    assert_eq!(l.rect(3), Some(rect(10.0, 10.0, 50.0, 90.0)));
    assert_eq!(l.rect(4), Some(rect(60.0, 10.0, 340.0, 90.0)));
}

#[test]
fn edges_snap_to_physical_pixels() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2, 3, 4])
        .node(2, NodeType::Box, &[])
        .node(3, NodeType::Box, &[])
        .node(4, NodeType::Box, &[]);
    for id in [2, 3, 4] {
        t.set(id, prop::FLEX_GROW, [1.0f32.to_bits(), 0, 0, 0]);
    }
    let mut l = Layout::default();
    // 100 / 3 = 33.33 px per child; at scale 1.5 the edges round to 1/1.5 px steps
    l.pass(&t, &[(1, [100.0, 10.0], 1.5)]);
    let r: Vec<Rect> = [2, 3, 4].iter().filter_map(|id| l.rect(*id)).collect();
    assert_eq!(r.len(), 3);
    // neighbors meet without gaps and the last edge is the window edge
    assert!((r[0].x + r[0].width - r[1].x).abs() < 1e-4);
    assert!((r[1].x + r[1].width - r[2].x).abs() < 1e-4);
    assert!((r[2].x + r[2].width - 100.0).abs() < 1e-4);
    for e in [r[1].x, r[2].x] {
        assert!(
            ((e * 1.5).round() - e * 1.5).abs() < 1e-3,
            "edge {e} is not on a pixel"
        );
    }
}

#[test]
fn display_none_and_detached_nodes_have_no_rect() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2])
        .node(2, NodeType::Box, &[3])
        .node(3, NodeType::Box, &[])
        .node(9, NodeType::Box, &[]);
    t.set(2, prop::DISPLAY, [enums::display::NONE, 0, 0, 0]);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert!(l.rect(1).is_some());
    assert_eq!((l.rect(2), l.rect(3), l.rect(9)), (None, None, None));
}

#[test]
fn only_changed_rects_are_reported() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2])
        .node(2, NodeType::Box, &[]);
    t.px(2, prop::WIDTH, 10.0);
    let mut l = Layout::default();
    assert_eq!(l.pass(&t, &[(1, [100.0, 100.0], 1.0)]).len(), 2);
    assert!(l.pass(&t, &[(1, [100.0, 100.0], 1.0)]).is_empty());
    t.px(2, prop::WIDTH, 20.0);
    l.restyle(&t, 2);
    let changed = l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert_eq!(changed, [(2, rect(0.0, 0.0, 20.0, 100.0))]);
}

#[test]
fn moved_child_ends_up_under_its_new_parent() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2, 3])
        .node(2, NodeType::Box, &[4])
        .node(3, NodeType::Box, &[])
        .node(4, NodeType::Box, &[]);
    t.px(2, prop::WIDTH, 30.0)
        .px(3, prop::WIDTH, 40.0)
        .px(4, prop::WIDTH, 5.0)
        .px(4, prop::HEIGHT, 5.0);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert_eq!(l.rect(4), Some(rect(0.0, 0.0, 5.0, 5.0)));
    // move 4 from 2 to 3; the new parent is re-read before the old one
    t.nodes.get_mut(&2).unwrap().1.clear();
    t.nodes.get_mut(&3).unwrap().1.push(4);
    l.rechild(&t, &[3, 2]);
    l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert_eq!(l.rect(4), Some(rect(30.0, 0.0, 5.0, 5.0)));
}

#[test]
fn absolute_insets_refer_to_the_parent() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2])
        .node(2, NodeType::Box, &[]);
    t.set(2, prop::POSITION, [enums::position::ABSOLUTE, 0, 0, 0])
        .px(2, prop::INSET_LEFT, 10.0)
        .px(2, prop::INSET_RIGHT, 10.0)
        .px(2, prop::INSET_TOP, 5.0)
        .px(2, prop::HEIGHT, 20.0);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert_eq!(l.rect(2), Some(rect(10.0, 5.0, 80.0, 20.0)));
}

#[test]
fn em_uses_the_font_size() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2])
        .node(2, NodeType::Box, &[]);
    t.set(2, prop::FONT_SIZE, [20.0f32.to_bits(), 0, 0, 0])
        .set(2, prop::WIDTH, [2.0f32.to_bits(), enums::unit::EM, 0, 0])
        .px(2, prop::HEIGHT, 1.0);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert_eq!(l.rect(2).map(|r| r.width), Some(40.0));
}
