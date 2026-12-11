//! Node table and tree rules (spec 05.2, 05.3, 06.1).
//!
//! Nodes live in a struct of arrays indexed by [`Slot`]; app IDs map to slots through a hash
//! map. Children form an intrusive doubly linked list, so append, insert, move and detach are
//! O(1) apart from the cycle and depth checks, which walk at most the depth limit.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use crate::schema::{ChildRule, NodeId, NodeType, node_group};

/// Index of a node in the table. Stable while the node exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Slot(u32);

impl Slot {
    const NONE: Self = Self(u32::MAX);

    /// Position in per-node arrays.
    pub fn index(self) -> usize {
        usize::try_from(self.0).unwrap_or(usize::MAX)
    }
}

/// Most nodes per context (spec 05.7).
pub const MAX_NODES: usize = 16_777_216;
/// Deepest tree (spec 05.7); a root has depth 1.
pub const MAX_DEPTH: u32 = 512;
/// Most children per node (spec 05.7).
pub const MAX_CHILDREN: u32 = 1_048_576;
/// Slot selector of `DESTROY_CHILDREN` for all slots.
pub const ALL_SLOTS: u32 = 0xFFFF_FFFF;

/// Why a tree operation was refused; the apply loop maps it to a diagnostic code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    /// `UNKNOWN_NODE`.
    UnknownNode(NodeId),
    /// `NODE_EXISTS`.
    NodeExists,
    /// `INVALID_PARENT`.
    InvalidParent,
    /// `CYCLE`.
    Cycle,
    /// `LIMIT_EXCEEDED`.
    Limit,
    /// `WRONG_NODE_TYPE`.
    WrongNodeType,
    /// `INVALID_VALUE`.
    InvalidValue,
}

/// Multiplicative hash for app-assigned IDs, which are mostly dense and increasing (spec 05.2),
/// and for other small integer handles. Unkeyed: IDs sharing many low bits (multiples of a
/// large power of two) share probe groups, which costs speed, never correctness.
#[derive(Default, Clone, Copy, Debug)]
pub struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(*b)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }

    fn write_u32(&mut self, v: u32) {
        self.0 = u64::from(v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0 ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// A map keyed by node IDs or other small integer handles. App-assigned IDs come from the app
/// itself, the one trusted side (spec 01), so a fast unkeyed hash is enough.
pub type IdMap<K, V> = HashMap<K, V, BuildHasherDefault<IdHasher>>;

/// A set of node IDs or other small integer handles, see [`IdMap`].
pub type IdSet<K> = HashSet<K, BuildHasherDefault<IdHasher>>;

/// A destroyed node, reported so other modules can drop their per-node state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Destroyed {
    /// Its ID.
    pub id: NodeId,
    /// Its slot, free again after the call.
    pub slot: Slot,
    /// Its type.
    pub node_type: NodeType,
}

/// The node table of a context.
#[derive(Clone, Debug, Default)]
pub struct NodeTable {
    index: IdMap<u32, Slot>,
    ids: Vec<NodeId>,
    types: Vec<Option<NodeType>>,
    parent: Vec<Slot>,
    first_child: Vec<Slot>,
    last_child: Vec<Slot>,
    next: Vec<Slot>,
    prev: Vec<Slot>,
    child_count: Vec<u32>,
    slot_index: Vec<u32>,
    free: Vec<Slot>,
}

impl NodeTable {
    /// Number of live nodes.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether the table holds no nodes.
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// The IDs of all live nodes, in no particular order.
    pub fn live_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.index.keys().copied()
    }

    /// Slot of a live node.
    pub fn slot(&self, id: NodeId) -> Option<Slot> {
        self.index.get(&id.0).copied()
    }

    /// Slot of a live node or `UNKNOWN_NODE`.
    ///
    /// # Errors
    ///
    /// [`TreeError::UnknownNode`].
    pub fn require(&self, id: NodeId) -> Result<Slot, TreeError> {
        self.slot(id).ok_or(TreeError::UnknownNode(id))
    }

    /// ID of the node in `slot`.
    pub fn id(&self, slot: Slot) -> NodeId {
        self.ids.get(slot.index()).copied().unwrap_or(NodeId(0))
    }

    /// Type of the node in `slot`.
    pub fn node_type(&self, slot: Slot) -> Option<NodeType> {
        self.types.get(slot.index()).copied().flatten()
    }

    /// Parent of the node, if attached.
    pub fn parent(&self, slot: Slot) -> Option<Slot> {
        Self::link(&self.parent, slot)
    }

    /// Slot index (template slot) the node is attached to.
    pub fn slot_of(&self, slot: Slot) -> u32 {
        self.slot_index.get(slot.index()).copied().unwrap_or(0)
    }

    fn link(list: &[Slot], slot: Slot) -> Option<Slot> {
        list.get(slot.index()).copied().filter(|s| *s != Slot::NONE)
    }

    fn set(list: &mut [Slot], slot: Slot, value: Slot) {
        if let Some(entry) = list.get_mut(slot.index()) {
            *entry = value;
        }
    }

    /// Children of the node in order.
    pub fn children(&self, slot: Slot) -> Children<'_> {
        Children {
            table: self,
            next: Self::link(&self.first_child, slot),
        }
    }

    /// Number of children.
    pub fn child_count(&self, slot: Slot) -> u32 {
        self.child_count.get(slot.index()).copied().unwrap_or(0)
    }

    /// Creates an unattached node (`CREATE`, spec 06.1). The caller has checked creatability.
    ///
    /// # Errors
    ///
    /// `NODE_EXISTS` for an ID in use, `LIMIT_EXCEEDED` above [`MAX_NODES`].
    pub fn create(&mut self, id: NodeId, node_type: NodeType) -> Result<Slot, TreeError> {
        if self.index.contains_key(&id.0) {
            return Err(TreeError::NodeExists);
        }
        if self.index.len() >= MAX_NODES {
            return Err(TreeError::Limit);
        }
        let slot = if let Some(slot) = self.free.pop() {
            slot
        } else {
            let slot = Slot(u32::try_from(self.ids.len()).map_err(|_| TreeError::Limit)?);
            self.ids.push(id);
            self.types.push(None);
            for list in [
                &mut self.parent,
                &mut self.first_child,
                &mut self.last_child,
                &mut self.next,
                &mut self.prev,
            ] {
                list.push(Slot::NONE);
            }
            self.child_count.push(0);
            self.slot_index.push(0);
            slot
        };
        let i = slot.index();
        if let (Some(entry_id), Some(entry_type)) = (self.ids.get_mut(i), self.types.get_mut(i)) {
            *entry_id = id;
            *entry_type = Some(node_type);
        }
        self.index.insert(id.0, slot);
        Ok(slot)
    }

    fn depth(&self, slot: Slot) -> u32 {
        let mut depth = 1;
        let mut cur = slot;
        while let Some(p) = self.parent(cur) {
            depth += 1;
            cur = p;
            if depth > MAX_DEPTH {
                break;
            }
        }
        depth
    }

    /// Height of the subtree below `slot` (1 for a leaf), giving up once it exceeds `limit`.
    fn height_at_most(&self, slot: Slot, limit: u32) -> Option<u32> {
        let mut max = 1;
        let mut stack = vec![(slot, 1u32)];
        while let Some((s, h)) = stack.pop() {
            if h > limit {
                return None;
            }
            max = max.max(h);
            stack.extend(self.children(s).map(|c| (c, h + 1)));
        }
        Some(max)
    }

    fn check_attach(&self, parent: Slot, child: Slot, slot_index: u32) -> Result<(), TreeError> {
        let parent_type = self.node_type(parent).ok_or(TreeError::InvalidParent)?;
        let child_type = self.node_type(child).ok_or(TreeError::InvalidParent)?;
        // spec 05.3: allowed children
        let allowed = match parent_type.children() {
            ChildRule::None => false,
            ChildRule::Many | ChildRule::OneOrMore | ChildRule::Slots => {
                node_group::ITEM & child_type.bit() != 0
            }
            ChildRule::MenuItems => child_type == NodeType::MenuItem,
        };
        if !allowed {
            return Err(TreeError::InvalidParent);
        }
        // spec 06.1: b selects a slot only for template instances
        if slot_index != 0 && parent_type.children() != ChildRule::Slots {
            return Err(TreeError::InvalidValue);
        }
        if child == parent {
            return Err(TreeError::Cycle);
        }
        let mut cur = parent;
        while let Some(p) = self.parent(cur) {
            if p == child {
                return Err(TreeError::Cycle);
            }
            cur = p;
        }
        let moving_within = self.parent(child) == Some(parent);
        if !moving_within && self.child_count(parent) >= MAX_CHILDREN {
            return Err(TreeError::Limit);
        }
        let room = MAX_DEPTH.saturating_sub(self.depth(parent));
        if self.height_at_most(child, room).is_none() {
            return Err(TreeError::Limit);
        }
        Ok(())
    }

    fn unlink(&mut self, child: Slot) {
        let Some(parent) = self.parent(child) else {
            return;
        };
        let prev = Self::link(&self.prev, child);
        let next = Self::link(&self.next, child);
        match prev {
            Some(p) => Self::set(&mut self.next, p, next.unwrap_or(Slot::NONE)),
            None => Self::set(&mut self.first_child, parent, next.unwrap_or(Slot::NONE)),
        }
        match next {
            Some(n) => Self::set(&mut self.prev, n, prev.unwrap_or(Slot::NONE)),
            None => Self::set(&mut self.last_child, parent, prev.unwrap_or(Slot::NONE)),
        }
        for list in [&mut self.parent, &mut self.prev, &mut self.next] {
            Self::set(list, child, Slot::NONE);
        }
        if let Some(c) = self.child_count.get_mut(parent.index()) {
            *c = c.saturating_sub(1);
        }
    }

    /// Links `child` before `before` (or at the end) of `parent`; `child` is unlinked.
    fn link_before(&mut self, parent: Slot, child: Slot, before: Option<Slot>, slot_index: u32) {
        let prev = match before {
            Some(b) => Self::link(&self.prev, b),
            None => Self::link(&self.last_child, parent),
        };
        Self::set(&mut self.parent, child, parent);
        Self::set(&mut self.prev, child, prev.unwrap_or(Slot::NONE));
        Self::set(&mut self.next, child, before.unwrap_or(Slot::NONE));
        match prev {
            Some(p) => Self::set(&mut self.next, p, child),
            None => Self::set(&mut self.first_child, parent, child),
        }
        match before {
            Some(b) => Self::set(&mut self.prev, b, child),
            None => Self::set(&mut self.last_child, parent, child),
        }
        if let Some(c) = self.child_count.get_mut(parent.index()) {
            *c += 1;
        }
        if let Some(s) = self.slot_index.get_mut(child.index()) {
            *s = slot_index;
        }
    }

    /// `APPEND` (spec 06.1): appends or moves `child` to the end of `parent`.
    ///
    /// # Errors
    ///
    /// `INVALID_PARENT`, `CYCLE`, `LIMIT_EXCEEDED` or `INVALID_VALUE` for a slot on a
    /// non-template parent.
    pub fn append(&mut self, parent: Slot, child: Slot, slot_index: u32) -> Result<(), TreeError> {
        self.check_attach(parent, child, slot_index)?;
        self.unlink(child);
        self.link_before(parent, child, None, slot_index);
        Ok(())
    }

    /// `INSERT_BEFORE` (spec 06.1). `before = None` equals `APPEND` into slot 0.
    ///
    /// # Errors
    ///
    /// As [`Self::append`]; `INVALID_PARENT` when `before` is not a child of `parent`.
    pub fn insert_before(
        &mut self,
        parent: Slot,
        child: Slot,
        before: Option<Slot>,
    ) -> Result<(), TreeError> {
        let Some(before) = before else {
            return self.append(parent, child, 0);
        };
        if self.parent(before) != Some(parent) {
            return Err(TreeError::InvalidParent);
        }
        if before == child {
            return self.check_attach(parent, child, self.slot_of(child));
        }
        let slot_index = self.slot_of(before);
        // the slot of an existing child is valid by construction, so check with slot 0
        self.check_attach(parent, child, 0)?;
        self.unlink(child);
        self.link_before(parent, child, Some(before), slot_index);
        Ok(())
    }

    /// `DETACH` (spec 06.1).
    pub fn detach(&mut self, child: Slot) {
        self.unlink(child);
    }

    /// `DESTROY` (spec 05.3): removes the node and its subtree, children before parents.
    pub fn destroy(&mut self, slot: Slot) -> Vec<Destroyed> {
        self.unlink(slot);
        let mut order = Vec::new();
        let mut stack = vec![slot];
        while let Some(s) = stack.pop() {
            order.push(s);
            stack.extend(self.children(s));
        }
        order.reverse();
        order
            .into_iter()
            .filter_map(|s| self.free_slot(s))
            .collect()
    }

    /// `DESTROY_CHILDREN` (spec 06.1) for one slot or [`ALL_SLOTS`].
    pub fn destroy_children(&mut self, parent: Slot, slot_index: u32) -> Vec<Destroyed> {
        let targets: Vec<Slot> = self
            .children(parent)
            .filter(|c| slot_index == ALL_SLOTS || self.slot_of(*c) == slot_index)
            .collect();
        targets.into_iter().flat_map(|c| self.destroy(c)).collect()
    }

    fn free_slot(&mut self, slot: Slot) -> Option<Destroyed> {
        let i = slot.index();
        let node_type = self.types.get_mut(i)?.take()?;
        let id = self.id(slot);
        self.index.remove(&id.0);
        for list in [
            &mut self.parent,
            &mut self.first_child,
            &mut self.last_child,
            &mut self.next,
            &mut self.prev,
        ] {
            Self::set(list, slot, Slot::NONE);
        }
        if let Some(c) = self.child_count.get_mut(i) {
            *c = 0;
        }
        self.free.push(slot);
        Some(Destroyed {
            id,
            slot,
            node_type,
        })
    }

    /// Whether the node hangs below a `window` or `overlay` and is therefore rendered (spec 05.3).
    pub fn is_rendered(&self, slot: Slot) -> bool {
        let mut cur = slot;
        loop {
            match self.parent(cur) {
                Some(p) => cur = p,
                None => {
                    return matches!(
                        self.node_type(cur),
                        Some(NodeType::Window | NodeType::Overlay)
                    );
                }
            }
        }
    }
}

/// Iterator over the children of a node.
#[derive(Debug)]
pub struct Children<'a> {
    table: &'a NodeTable,
    next: Option<Slot>,
}

impl Iterator for Children<'_> {
    type Item = Slot;

    fn next(&mut self) -> Option<Slot> {
        let cur = self.next?;
        self.next = NodeTable::link(&self.table.next, cur);
        Some(cur)
    }
}

#[cfg(test)]
mod tests;
