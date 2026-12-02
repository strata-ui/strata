#![expect(
    clippy::many_single_char_names,
    reason = "tree tests name their nodes w, a, b, c"
)]

use super::*;

fn table() -> (NodeTable, [Slot; 4]) {
    let mut t = NodeTable::default();
    let w = t.create(NodeId(1), NodeType::Window).unwrap();
    let a = t.create(NodeId(2), NodeType::Box).unwrap();
    let b = t.create(NodeId(3), NodeType::Box).unwrap();
    let c = t.create(NodeId(4), NodeType::Text).unwrap();
    (t, [w, a, b, c])
}

fn ids(t: &NodeTable, s: Slot) -> Vec<u32> {
    t.children(s).map(|c| t.id(c).0).collect()
}

#[test]
fn create_twice_is_node_exists() {
    let (mut t, _) = table();
    assert_eq!(
        t.create(NodeId(2), NodeType::Box),
        Err(TreeError::NodeExists)
    );
}

#[test]
fn append_insert_and_move() {
    let (mut t, [w, a, b, c]) = table();
    t.append(w, a, 0).unwrap();
    t.append(w, b, 0).unwrap();
    t.insert_before(w, c, Some(a)).unwrap();
    assert_eq!(ids(&t, w), [4, 2, 3]);
    // spec 06.1: moving within the same parent
    t.append(w, c, 0).unwrap();
    assert_eq!(ids(&t, w), [2, 3, 4]);
    t.append(a, c, 0).unwrap();
    assert_eq!(ids(&t, w), [2, 3]);
    assert_eq!(ids(&t, a), [4]);
    assert_eq!(t.child_count(w), 2);
    assert!(t.is_rendered(c));
}

#[test]
fn wrong_parents() {
    let (mut t, [w, a, b, c]) = table();
    assert_eq!(
        t.append(c, a, 0),
        Err(TreeError::InvalidParent),
        "text has no children"
    );
    assert_eq!(
        t.append(a, w, 0),
        Err(TreeError::InvalidParent),
        "window is a root"
    );
    assert_eq!(
        t.append(w, a, 1),
        Err(TreeError::InvalidValue),
        "slots only for templates"
    );
    let m = t.create(NodeId(5), NodeType::Menu).unwrap();
    assert_eq!(t.append(m, a, 0), Err(TreeError::InvalidParent));
    let item = t.create(NodeId(6), NodeType::MenuItem).unwrap();
    t.append(m, item, 0).unwrap();
    assert_eq!(
        t.insert_before(w, a, Some(b)),
        Err(TreeError::InvalidParent),
        "reference is not a child"
    );
}

#[test]
fn cycles() {
    let (mut t, [_, a, b, _]) = table();
    t.append(a, b, 0).unwrap();
    assert_eq!(t.append(b, a, 0), Err(TreeError::Cycle));
    assert_eq!(t.append(a, a, 0), Err(TreeError::Cycle));
}

#[test]
fn depth_limit() {
    let mut t = NodeTable::default();
    let mut parent = t.create(NodeId(1), NodeType::Window).unwrap();
    for id in 2..=MAX_DEPTH {
        let s = t.create(NodeId(id), NodeType::Box).unwrap();
        t.append(parent, s, 0).unwrap();
        parent = s;
    }
    let extra = t.create(NodeId(10_000), NodeType::Box).unwrap();
    assert_eq!(t.append(parent, extra, 0), Err(TreeError::Limit));
}

#[test]
fn destroy_subtree_and_children() {
    let (mut t, [w, a, b, c]) = table();
    t.append(w, a, 0).unwrap();
    t.append(a, b, 0).unwrap();
    t.append(a, c, 0).unwrap();
    let gone: Vec<u32> = t.destroy(a).iter().map(|d| d.id.0).collect();
    assert_eq!(gone.len(), 3);
    assert_eq!(gone.last(), Some(&2), "parents after children");
    assert!(t.slot(NodeId(3)).is_none());
    assert_eq!(t.child_count(w), 0);
    // freed slots are reused without stale links
    let n = t.create(NodeId(7), NodeType::Box).unwrap();
    assert_eq!(t.children(n).count(), 0);
    assert!(t.parent(n).is_none());
    t.append(w, n, 0).unwrap();
    assert_eq!(t.destroy_children(w, ALL_SLOTS).len(), 1);
    assert_eq!(t.len(), 1);
}

#[test]
fn detach_keeps_node() {
    let (mut t, [w, a, ..]) = table();
    t.append(w, a, 0).unwrap();
    t.detach(a);
    assert!(t.parent(a).is_none());
    assert!(!t.is_rendered(a));
    assert!(t.slot(NodeId(2)).is_some());
}
