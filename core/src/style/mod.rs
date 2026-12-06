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

/// What fills the pool where no node's values are.
const UNUSED: Entry = Entry {
    prop: PropertyId(0),
    mask: StateMask::BASE,
    seq: 0,
    value: Value::Fixed([0; 4]),
};

/// Room for the first values of a node.
const FIRST_CAPACITY: usize = 2;
/// The pool is compacted only from this many unused entries on.
const MIN_HOLES: usize = 64;

/// Where a node's values lie in the pool: `len` used of `cap` entries from `start`, sorted
/// by property so lookups are a binary search over few entries.
#[derive(Clone, Copy, Debug, Default)]
struct Span {
    start: usize,
    len: usize,
    cap: usize,
}

/// The property store of a context. The values of all nodes share one pool, so setting a
/// value allocates nothing per node: a node that outgrows its room moves to the end of the
/// pool, and the pool is compacted when more than half of it is left behind.
#[derive(Clone, Debug, Default)]
pub struct Store {
    spans: Vec<Span>,
    pool: Vec<Entry>,
    /// Entries of the pool no span holds.
    holes: usize,
    seq: u64,
}

impl Store {
    fn values(&self, slot: Slot) -> &[Entry] {
        self.spans
            .get(slot.index())
            .and_then(|s| self.pool.get(s.start..s.start + s.len))
            .unwrap_or_default()
    }

    /// Room for one more value of node `i`; its span afterwards.
    fn reserve_one(&mut self, i: usize) -> Span {
        if self.spans[i].len < self.spans[i].cap {
            return self.spans[i];
        }
        // compact before the move: compacting after it would take back the room just made
        self.compact_if_sparse();
        let old = self.spans[i];
        let cap = (old.cap * 2).max(FIRST_CAPACITY);
        if old.cap > 0 && old.start + old.cap == self.pool.len() {
            // the last span grows in place
            self.pool.resize(old.start + cap, UNUSED);
            self.spans[i].cap = cap;
            return self.spans[i];
        }
        let start = self.pool.len();
        self.pool.reserve(cap);
        for k in old.start..old.start + old.len {
            let e = std::mem::replace(&mut self.pool[k], UNUSED);
            self.pool.push(e);
        }
        self.pool.resize(start + cap, UNUSED);
        self.holes += old.cap;
        self.spans[i] = Span {
            start,
            len: old.len,
            cap,
        };
        self.spans[i]
    }

    /// Compacts the pool when more than half of it is unused.
    fn compact_if_sparse(&mut self) {
        if self.holes >= MIN_HOLES && self.holes * 2 > self.pool.len() {
            self.compact();
        }
    }

    /// Moves every node's values to the front of a new pool, without room to spare.
    fn compact(&mut self) {
        let mut pool = Vec::with_capacity(self.pool.len() - self.holes);
        for span in &mut self.spans {
            let start = pool.len();
            for k in span.start..span.start + span.len {
                pool.push(std::mem::replace(&mut self.pool[k], UNUSED));
            }
            *span = Span {
                start,
                len: span.len,
                cap: span.len,
            };
        }
        self.pool = pool;
        self.holes = 0;
    }

    /// Sets the base value (`mask` 0) or a state variant (`SET`, `SET_DATA`, spec 06.2).
    pub fn set(&mut self, slot: Slot, prop: PropertyId, mask: StateMask, value: Value) {
        self.seq += 1;
        let seq = self.seq;
        let i = slot.index();
        if self.spans.len() <= i {
            self.spans.resize(i + 1, Span::default());
        }
        let key = (prop, mask.0);
        let found = self
            .values(slot)
            .binary_search_by_key(&key, |e| (e.prop, e.mask.0));
        match found {
            Ok(k) => {
                let e = &mut self.pool[self.spans[i].start + k];
                e.value = value;
                e.seq = seq;
            }
            Err(k) => {
                let span = self.reserve_one(i);
                let room = &mut self.pool[span.start..=span.start + span.len];
                room[span.len] = Entry {
                    prop,
                    mask,
                    seq,
                    value,
                };
                room[k..].rotate_right(1);
                self.spans[i].len += 1;
            }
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
        let Some(span) = self.spans.get_mut(slot.index()) else {
            return;
        };
        let entries = &mut self.pool[span.start..span.start + span.len];
        let mut kept = 0;
        for k in 0..entries.len() {
            let e = &entries[k];
            if !(prop.is_none_or(|p| p == e.prop) && mask.is_none_or(|m| m == e.mask)) {
                entries.swap(kept, k);
                kept += 1;
            }
        }
        entries[kept..].fill(UNUSED);
        span.len = kept;
    }

    /// Frees the values of a destroyed node.
    pub fn clear(&mut self, slot: Slot) {
        if let Some(span) = self.spans.get_mut(slot.index()) {
            self.pool[span.start..span.start + span.len].fill(UNUSED);
            self.holes += span.cap;
            *span = Span::default();
            self.compact_if_sparse();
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
