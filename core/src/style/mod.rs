//! Property store: sparse base values and state variants per node, value validation and the
//! resolution of effective values (spec 04.1, 05.4, 07.1, 07.2).
//!
//! The store is indexed by node slot but knows nothing about the tree; resolution takes the
//! parent relation as a function, so `nodes` and `style` stay independent.

pub mod anim;
pub mod value;

use std::sync::Arc;

use crate::nodes::Slot;
use crate::schema::{DefaultValue, PropertyId, PropertyInfo, StateMask};

pub use value::{ValueError, validate_fixed};

/// A stored property value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Fixed-size value as the four words of `v` (spec 04.1).
    Fixed([u32; 4]),
    /// Validated variable-length data: UTF-8 for strings, a sub-format otherwise.
    Data(Arc<[u8]>),
}

/// An effective value as seen by later stages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resolved<'a> {
    /// A set or inherited value.
    Set(&'a Value),
    /// The schema default.
    Default(DefaultValue),
}

#[derive(Clone, Debug)]
struct Entry {
    prop: PropertyId,
    mask: StateMask,
    /// Order of setting, breaks ties between variants (spec 07.2).
    seq: u64,
    value: Value,
}

/// Per-node values, sorted by property so lookups are a binary search over few entries.
#[derive(Clone, Debug, Default)]
struct NodeValues {
    entries: Vec<Entry>,
}

/// The property store of a context.
#[derive(Clone, Debug, Default)]
pub struct Store {
    nodes: Vec<NodeValues>,
    seq: u64,
}

impl Store {
    fn values_mut(&mut self, slot: Slot) -> &mut NodeValues {
        let i = slot.index();
        if self.nodes.len() <= i {
            self.nodes.resize_with(i + 1, NodeValues::default);
        }
        &mut self.nodes[i]
    }

    fn values(&self, slot: Slot) -> &[Entry] {
        self.nodes
            .get(slot.index())
            .map_or(&[], |n| n.entries.as_slice())
    }

    /// Sets the base value (`mask` 0) or a state variant (`SET`, `SET_DATA`, spec 06.2).
    pub fn set(&mut self, slot: Slot, prop: PropertyId, mask: StateMask, value: Value) {
        self.seq += 1;
        let seq = self.seq;
        let entries = &mut self.values_mut(slot).entries;
        let key = (prop, mask.0);
        match entries.binary_search_by_key(&key, |e| (e.prop, e.mask.0)) {
            Ok(i) => {
                if let Some(e) = entries.get_mut(i) {
                    e.value = value;
                    e.seq = seq;
                }
            }
            Err(i) => entries.insert(
                i,
                Entry {
                    prop,
                    mask,
                    seq,
                    value,
                },
            ),
        }
    }

    /// Every value set on the node: property, variant and value, in property order.
    pub fn entries(&self, slot: Slot) -> impl Iterator<Item = (PropertyId, StateMask, &Value)> {
        self.values(slot).iter().map(|e| (e.prop, e.mask, &e.value))
    }

    /// The value stored for exactly this property and variant (no selection rule).
    pub fn exact(&self, slot: Slot, prop: PropertyId, mask: StateMask) -> Option<&Value> {
        let entries = self.values(slot);
        entries
            .binary_search_by_key(&(prop, mask.0), |e| (e.prop, e.mask.0))
            .ok()
            .and_then(|i| entries.get(i))
            .map(|e| &e.value)
    }

    /// `RESET` (spec 06.2). `prop = None` affects every property; `mask = None` every variant.
    pub fn reset(&mut self, slot: Slot, prop: Option<PropertyId>, mask: Option<StateMask>) {
        let entries = &mut self.values_mut(slot).entries;
        entries.retain(|e| !(prop.is_none_or(|p| p == e.prop) && mask.is_none_or(|m| m == e.mask)));
    }

    /// Frees the values of a destroyed node.
    pub fn clear(&mut self, slot: Slot) {
        if let Some(n) = self.nodes.get_mut(slot.index()) {
            *n = NodeValues::default();
        }
    }

    /// The value set on the node itself for this property and state, without inheritance.
    /// Applies the variant selection rule of spec 07.2.
    pub fn own(&self, slot: Slot, prop: PropertyId, state: StateMask) -> Option<&Value> {
        self.own_lazy(slot, prop, || state)
    }

    /// Like [`Store::own`], but computes the node's state only when it has state variants
    /// for `prop`: most properties are set without variants, and the state costs a walk up the
    /// tree (`disabled` of ancestors).
    pub fn own_lazy(
        &self,
        slot: Slot,
        prop: PropertyId,
        state: impl FnOnce() -> StateMask,
    ) -> Option<&Value> {
        let entries = self.values(slot);
        let start = entries.partition_point(|e| e.prop < prop);
        let candidates = entries.get(start..).unwrap_or_default();
        let count = candidates.iter().take_while(|e| e.prop == prop).count();
        match &candidates[..count] {
            [] => None,
            [only] if only.mask == StateMask::BASE => Some(&only.value),
            some => {
                let state = state();
                some.iter()
                    .filter(|e| e.mask.matches(state))
                    .max_by_key(|e| (e.mask.specificity(), e.seq))
                    .map(|e| &e.value)
            }
        }
    }

    /// Effective value (spec 07.1 steps 2 to 5; animations come later). `state_of` and
    /// `parent_of` describe the node's states and its inheritance parent.
    pub fn resolve(
        &self,
        slot: Slot,
        info: &PropertyInfo,
        state_of: impl Fn(Slot) -> StateMask,
        parent_of: impl Fn(Slot) -> Option<Slot>,
    ) -> Resolved<'_> {
        let prop = PropertyId(info.id);
        let mut cur = slot;
        loop {
            if let Some(v) = self.own_lazy(cur, prop, || state_of(cur)) {
                return Resolved::Set(v);
            }
            match parent_of(cur) {
                Some(p) if info.inherit => cur = p,
                _ => return Resolved::Default(info.default),
            }
        }
    }

    /// Number of values stored for a node (for memory tests).
    pub fn count(&self, slot: Slot) -> usize {
        self.values(slot).len()
    }
}

#[cfg(test)]
mod tests;
