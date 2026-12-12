use std::collections::HashMap;

use super::*;
use crate::schema::{PropertyInfo, enums, prop};

/// Node type, children and the property words set on it.
type TestNode = (NodeType, Vec<u32>, HashMap<u16, [u32; 4]>);

/// A tree described in the test.
#[derive(Default)]
struct Tree {
    nodes: HashMap<u32, TestNode>,
    data: HashMap<(u32, u16), Vec<u8>>,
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

    fn measure(&self, _: u32, _: Option<f32>) -> Option<[f32; 2]> {
        None
    }

    fn data(&self, id: u32, p: u16) -> Vec<u8> {
        self.data.get(&(id, p)).cloned().unwrap_or_default()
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

/// A window with `n` boxes of 10 x 10 in a row, ids 2 to n + 1.
fn row(n: u32) -> Tree {
    let mut t = Tree::default();
    let ids: Vec<u32> = (2..n + 2).collect();
    t.node(1, NodeType::Window, &ids);
    for id in ids {
        t.node(id, NodeType::Box, &[]);
        t.px(id, prop::WIDTH, 10.0).px(id, prop::HEIGHT, 10.0);
    }
    t
}

#[test]
fn an_idle_pass_visits_nothing() {
    let t = row(50);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [1000.0, 100.0], 1.0)]);
    assert_eq!(l.visits, 51);
    assert!(l.pass(&t, &[(1, [1000.0, 100.0], 1.0)]).is_empty());
    assert_eq!(l.visits, 0, "spec 10.2: no work without changes");
}

#[test]
fn a_change_visits_only_what_it_moves() {
    let mut t = row(50);
    // a deep subtree under the last box must not be walked when the first box changes height
    t.nodes.get_mut(&51).unwrap().1.push(100);
    t.node(100, NodeType::Box, &[101])
        .node(101, NodeType::Box, &[]);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [1000.0, 100.0], 1.0)]);
    t.px(2, prop::HEIGHT, 20.0);
    l.restyle(&t, 2);
    let changed = l.pass(&t, &[(1, [1000.0, 100.0], 1.0)]);
    assert_eq!(changed, [(2, rect(0.0, 0.0, 10.0, 20.0))]);
    // the window and its 50 children are compared; nothing below the unchanged boxes
    assert_eq!(l.visits, 51);
    // a change of width moves every later sibling, and their subtrees with them
    t.px(2, prop::WIDTH, 15.0);
    l.restyle(&t, 2);
    let changed = l.pass(&t, &[(1, [1000.0, 100.0], 1.0)]);
    assert!(
        changed.contains(&(101, rect(495.0, 0.0, 0.0, 10.0))),
        "{changed:?}"
    );
}

#[test]
fn unchanged_windows_are_skipped() {
    let mut t = row(3);
    t.node(10, NodeType::Window, &[11])
        .node(11, NodeType::Box, &[]);
    let mut l = Layout::default();
    let roots = [(1, [100.0, 100.0], 1.0), (10, [100.0, 100.0], 1.0)];
    l.pass(&t, &roots);
    t.px(11, prop::WIDTH, 30.0);
    l.restyle(&t, 11);
    l.pass(&t, &roots);
    assert_eq!(l.visits, 2, "only window 10 and its child");
    // a new scale factor places every edge again
    let changed = l.pass(&t, &[(1, [100.0, 100.0], 2.0), (10, [100.0, 100.0], 1.0)]);
    assert_eq!(l.visits, 4);
    assert!(changed.is_empty(), "edges on whole px stay where they are");
}

#[test]
fn a_detached_subtree_loses_its_rects() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2])
        .node(2, NodeType::Box, &[3])
        .node(3, NodeType::Box, &[]);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert!(l.rect(3).is_some());
    t.nodes.get_mut(&1).unwrap().1.clear();
    l.rechild(&t, &[1]);
    l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert_eq!((l.rect(2), l.rect(3)), (None, None));
    // attached again, it is placed again
    t.nodes.get_mut(&1).unwrap().1.push(2);
    l.rechild(&t, &[1]);
    l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert!(l.rect(3).is_some());
}

#[test]
fn an_inherited_font_size_reaches_em_in_the_subtree() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2])
        .node(2, NodeType::Box, &[3])
        .node(3, NodeType::Box, &[]);
    // the test source has no inheritance; node 3 stands for a node that inherits the size
    t.set(3, prop::WIDTH, [2.0f32.to_bits(), enums::unit::EM, 0, 0])
        .px(3, prop::HEIGHT, 1.0);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [200.0, 100.0], 1.0)]);
    assert_eq!(l.rect(3).map(|r| r.width), Some(28.0));
    t.set(3, prop::FONT_SIZE, [20.0f32.to_bits(), 0, 0, 0]);
    l.restyle_subtree(&t, 2);
    l.pass(&t, &[(1, [200.0, 100.0], 1.0)]);
    assert_eq!(l.rect(3).map(|r| r.width), Some(40.0));
}

#[test]
fn deep_trees_fit_the_stack_of_a_ui_thread() {
    // spec 05.7: depth limit 512; a 1 MiB stack is the smallest default of a main thread
    let worker = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let mut t = Tree::default();
            t.node(1, NodeType::Window, &[2]);
            for id in 2..513 {
                t.node(id, NodeType::Box, &[id + 1]);
            }
            t.node(513, NodeType::Box, &[]);
            t.px(513, prop::HEIGHT, 5.0);
            let mut l = Layout::default();
            l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
            l.rect(513)
        })
        .unwrap();
    assert!(worker.join().unwrap().is_some());
}

#[test]
fn extreme_grid_lines_are_bounded() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2])
        .node(2, NodeType::Box, &[]);
    t.set(1, prop::DISPLAY, [enums::display::GRID, 0, 0, 0])
        .set(
            2,
            prop::GRID_COLUMN,
            [
                i32::MAX.cast_unsigned(),
                i32::MIN.cast_unsigned(),
                u32::MAX,
                0,
            ],
        )
        .set(2, prop::GRID_ROW, [(-70_000i32).cast_unsigned(), 5, 0, 0]);
    let mut l = Layout::default();
    l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
    assert!(l.rect(2).is_some());
}

#[test]
fn percent_padding_follows_the_parent_width() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[2])
        .node(2, NodeType::Box, &[3])
        .node(3, NodeType::Box, &[4])
        .node(4, NodeType::Box, &[]);
    t.px(2, prop::WIDTH, 400.0).px(3, prop::WIDTH, 100.0).set(
        3,
        prop::PADDING_LEFT,
        [10.0f32.to_bits(), enums::unit::PERCENT, 0, 0],
    );
    let mut l = Layout::default();
    l.pass(&t, &[(1, [800.0, 100.0], 1.0)]);
    assert_eq!(l.rect(4).map(|r| r.x), Some(40.0));
    // node 3 keeps its box, but its padding and so its child move
    t.px(2, prop::WIDTH, 600.0);
    l.restyle(&t, 2);
    let changed = l.pass(&t, &[(1, [800.0, 100.0], 1.0)]);
    assert_eq!(l.rect(4).map(|r| r.x), Some(60.0));
    assert!(changed.iter().any(|(id, _)| *id == 4));
}

#[test]
fn moving_between_windows_snaps_with_the_new_scale() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[3])
        .node(2, NodeType::Window, &[])
        .node(3, NodeType::Box, &[4])
        .node(4, NodeType::Box, &[]);
    t.px(3, prop::WIDTH, 10.0)
        .px(3, prop::PADDING_LEFT, 0.3)
        .px(4, prop::WIDTH, 5.0);
    let roots = [(1, [100.0, 100.0], 1.0), (2, [100.0, 100.0], 2.0)];
    let mut l = Layout::default();
    l.pass(&t, &roots);
    assert_eq!(l.rect(4).map(|r| r.x), Some(0.0));
    t.nodes.get_mut(&1).unwrap().1.clear();
    t.nodes.get_mut(&2).unwrap().1.push(3);
    l.rechild(&t, &[1, 2]);
    l.pass(&t, &roots);
    // 0.3 logical px at scale 2 is 0.6 physical px, which rounds to 1 physical px
    assert_eq!(l.rect(4).map(|r| r.x), Some(0.5));
}

#[test]
fn a_deep_subtree_added_later_fits_the_stack() {
    let worker = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let mut t = Tree::default();
            t.node(1, NodeType::Window, &[]);
            let mut l = Layout::default();
            l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
            // the window is shallow now; a chain at the depth limit arrives later
            t.nodes.get_mut(&1).unwrap().1.push(2);
            for id in 2..513 {
                t.node(id, NodeType::Box, &[id + 1]);
            }
            t.node(513, NodeType::Box, &[]);
            t.px(513, prop::HEIGHT, 5.0);
            l.rechild(&t, &[1]);
            l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
            l.rect(513)
        })
        .unwrap();
    assert!(worker.join().unwrap().is_some());
}

/// A partial restyle gives the same style as reading the node whole, for every property
/// `patch` handles, in px, percent, auto and em, with position absolute and relative.
#[test]
fn patching_a_style_equals_reading_it_whole() {
    let patched = [
        prop::INSET_TOP,
        prop::INSET_RIGHT,
        prop::INSET_BOTTOM,
        prop::INSET_LEFT,
        prop::WIDTH,
        prop::HEIGHT,
        prop::MIN_WIDTH,
        prop::MIN_HEIGHT,
        prop::MAX_WIDTH,
        prop::MAX_HEIGHT,
        prop::MARGIN_TOP,
        prop::MARGIN_RIGHT,
        prop::MARGIN_BOTTOM,
        prop::MARGIN_LEFT,
        prop::PADDING_TOP,
        prop::PADDING_RIGHT,
        prop::PADDING_BOTTOM,
        prop::PADDING_LEFT,
        prop::GAP_COLUMN,
        prop::GAP_ROW,
        prop::FLEX_BASIS,
        prop::FLEX_GROW,
        prop::FLEX_SHRINK,
    ];
    let values = [
        [12.5f32.to_bits(), enums::unit::PX, 0, 0],
        [40.0f32.to_bits(), enums::unit::PERCENT, 0, 0],
        [0, enums::unit::AUTO, 0, 0],
        [1.5f32.to_bits(), enums::unit::EM, 0, 0],
    ];
    for position in [enums::position::ABSOLUTE, enums::position::RELATIVE] {
        for &p in &patched {
            for w in values {
                let mut t = Tree::default();
                t.node(1, NodeType::Box, &[])
                    .set(1, prop::POSITION, [position, 0, 0, 0])
                    .px(1, prop::FONT_SIZE, 20.0);
                let mut style = style::of(&t, 1);
                t.set(1, p, w);
                assert!(
                    style::patch(&t, 1, &mut style, &[p]),
                    "0x{p:04x} is patched"
                );
                assert_eq!(style, style::of(&t, 1), "0x{p:04x} with {w:?}");
            }
        }
    }
    // properties that change how others act are read whole
    let t = Tree::default();
    let mut style = style::of(&t, 1);
    for p in [prop::POSITION, prop::DISPLAY, prop::FONT_SIZE] {
        assert!(
            !style::patch(&t, 1, &mut style, &[p]),
            "0x{p:04x} reads the node whole"
        );
    }
}

/// Track lists that never passed `SET_DATA` (template parameters, template values) reach
/// layout unchecked; one with a NaN, negative or not allowed track counts as empty (rule N6).
#[test]
fn unchecked_track_lists_are_ignored() {
    let entry = |kind: u32, v1: f32, u1: u32, v2: f32, u2: u32| {
        let mut b = Vec::new();
        for w in [1, kind, v1.to_bits(), u1, v2.to_bits(), u2] {
            b.extend(w.to_le_bytes());
        }
        b
    };
    for bytes in [
        entry(0, f32::NAN, enums::unit::PX, 0.0, 0),
        entry(0, -2.0, enums::unit::FR, 0.0, 0),
        entry(1, 10.0, enums::unit::PX, f32::INFINITY, enums::unit::FR),
        entry(3, 0.0, enums::unit::AUTO, 1.0, enums::unit::FR),
        entry(0, 5.0, enums::unit::NONE, 0.0, 0),
    ] {
        let mut t = Tree::default();
        t.node(1, NodeType::Window, &[2])
            .node(2, NodeType::Box, &[3])
            .node(3, NodeType::Box, &[]);
        t.set(2, prop::DISPLAY, [enums::display::GRID, 0, 0, 0]);
        for p in [
            prop::GRID_TEMPLATE_COLUMNS,
            prop::GRID_TEMPLATE_ROWS,
            prop::GRID_AUTO_COLUMNS,
            prop::GRID_AUTO_ROWS,
        ] {
            t.data.insert((2, p), bytes.clone());
        }
        let style = style::of(&t, 2);
        assert!(style.grid_template_columns.is_empty(), "{bytes:?}");
        assert!(style.grid_template_rows.is_empty());
        assert!(style.grid_auto_columns.is_empty());
        assert!(style.grid_auto_rows.is_empty());
        let mut l = Layout::default();
        l.pass(&t, &[(1, [100.0, 100.0], 1.0)]);
        let r = l.rect(3).expect("laid out");
        assert!(r.width.is_finite() && r.height.is_finite());
    }
}

/// An overlay root keeps the length its `max_width: min_content` resolves to; the area does
/// not replace it (spec 04.2, 16.5 step 4).
#[test]
fn an_overlay_root_keeps_its_keyword_limit() {
    let mut t = Tree::default();
    t.node(1, NodeType::Window, &[])
        .node(10, NodeType::Box, &[11])
        .node(11, NodeType::Box, &[12, 13])
        .node(12, NodeType::Box, &[])
        .node(13, NodeType::Box, &[]);
    t.set(10, prop::MAX_WIDTH, [0, enums::unit::MIN_CONTENT, 0, 0])
        .set(11, prop::FLEX_WRAP, [enums::flex_wrap::WRAP, 0, 0, 0]);
    for id in [12, 13] {
        t.px(id, prop::WIDTH, 30.0).px(id, prop::HEIGHT, 5.0).set(
            id,
            prop::FLEX_SHRINK,
            [0, 0, 0, 0],
        );
    }
    let area = rect(0.0, 0.0, 200.0, 100.0);
    let overlays = [overlay::OverlayRoot {
        root: 10,
        scale: 1.0,
        anchor: overlay::Anchor::Rect(rect(0.0, 0.0, 0.0, 0.0)),
        placement: enums::placement::BOTTOM_START,
        offset: [0.0, 0.0],
        flip: false,
        match_width: false,
        area,
    }];
    let mut l = Layout::default();
    for _ in 0..2 {
        l.pass_with(&t, &[(1, [200.0, 100.0], 1.0)], &overlays);
        // min-content 30: the row wraps; the area alone would allow its 60 px max-content
        assert_eq!(l.rect(10).map(|r| [r.width, r.height]), Some([30.0, 10.0]));
    }
}
