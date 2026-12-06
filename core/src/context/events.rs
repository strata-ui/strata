//! Event queue and event buffer writer (spec 03.4, 08.1, 02.2 `strata_frame`).

use std::collections::VecDeque;

use crate::schema::enums::gesture_phase;
use crate::schema::{EVENT_MAGIC, FORMAT_VERSION, HEADER_SIZE, RECORD_SIZE, event_type};

/// Event buffer flags (spec 03.2).
pub mod flags {
    /// More events are waiting.
    pub const MORE: u16 = 1 << 0;
    /// Events were lost because the queue overflowed.
    pub const DROPPED: u16 = 1 << 1;
}

/// Queue capacity; spec 08.1 requires at least 65,536 events.
pub const QUEUE_CAPACITY: usize = 262_144;

/// How far back `push` looks for an event to coalesce with.
const COALESCE_WINDOW: usize = 256;

/// One queued event.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Event type.
    pub ty: u16,
    /// Subtype.
    pub sub: u16,
    /// Affected node or 0.
    pub node: u32,
    /// Argument A.
    pub a: u32,
    /// Argument B.
    pub b: u32,
    /// Value field as words; `v[2..3]` are overwritten with the `DataRef` when `data` is set.
    pub v: [u32; 4],
    /// Variable-length payload for the data area.
    pub data: Option<Payload>,
    /// Dropped at delivery when its node no longer exists (spec 05.2, 08.1).
    pub node_bound: bool,
}

impl Event {
    /// An event without node binding or data.
    pub fn new(ty: u16) -> Self {
        Self {
            ty,
            sub: 0,
            node: 0,
            a: 0,
            b: 0,
            v: [0; 4],
            data: None,
            node_bound: false,
        }
    }

    fn data_len(&self) -> usize {
        self.data
            .as_ref()
            .map_or(0, |d| d.bytes.len().next_multiple_of(4))
    }

    fn encoded_len(&self) -> usize {
        RECORD_SIZE + self.data_len()
    }
}

/// The context's queue of undelivered events.
#[derive(Clone, Debug, Default)]
pub struct EventQueue {
    events: VecDeque<Event>,
    dropped: bool,
    buffer_number: u32,
    /// `max_event_coalesce_ms = 1` (spec 02.1, 08.3): every event is delivered as it came.
    no_coalescing: bool,
}

/// Result of writing one event buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    /// Events written.
    pub count: u32,
    /// Bytes written.
    pub bytes: usize,
}

impl EventQueue {
    /// Turns coalescing (spec 08.3) on or off; `max_event_coalesce_ms = 1` turns it off.
    pub fn set_coalescing(&mut self, on: bool) {
        self.no_coalescing = !on;
    }

    /// Appends an event; on overflow drops the oldest one and remembers to set `DROPPED`.
    pub fn push(&mut self, mut event: Event) {
        if !self.no_coalescing && event.ty == event_type::WHEEL {
            // spec 08.3: WHEEL deltas add up while mode (sub) and modifiers (b) stay the same
            let recent = self.events.len().saturating_sub(COALESCE_WINDOW);
            let same = |e: &Event| e.ty == event.ty && e.node == event.node;
            if let Some(i) = self.events.range(recent..).rposition(same)
                && let Some(prev) = self.events.get(recent + i)
                && prev.sub == event.sub
                && prev.b == event.b
            {
                for k in 0..2 {
                    let sum = f32::from_bits(prev.v[k]) + f32::from_bits(event.v[k]);
                    event.v[k] = sum.to_bits();
                }
                self.events.remove(recent + i);
            }
        } else if !self.no_coalescing
            && matches!(event.ty, event_type::PINCH | event_type::ROTATE)
            && u32::from(event.sub) == gesture_phase::CHANGED
        {
            // spec 08.3: PINCH deltas multiply, ROTATE deltas add; `began` and `ended` stay
            let recent = self.events.len().saturating_sub(COALESCE_WINDOW);
            let same = |e: &Event| e.ty == event.ty && e.node == event.node;
            if let Some(i) = self.events.range(recent..).rposition(same)
                && let Some(prev) = self.events.get(recent + i)
                && prev.sub == event.sub
            {
                let (a, b) = (f32::from_bits(prev.v[0]), f32::from_bits(event.v[0]));
                let delta = if event.ty == event_type::PINCH {
                    a * b
                } else {
                    a + b
                };
                event.v[0] = delta.to_bits();
                self.events.remove(recent + i);
            }
        } else if !self.no_coalescing && is_coalescable(event.ty) {
            // spec 08.3: per node only the last coalescable event of a type is delivered
            let recent = self.events.len().saturating_sub(COALESCE_WINDOW);
            // POINTER_MOVE is coalesced per pointer ID (in `a`)
            let same = |e: &Event| {
                e.ty == event.ty
                    && e.node == event.node
                    && (event.ty != event_type::POINTER_MOVE || e.a == event.a)
            };
            if let Some(i) = self.events.range(recent..).rposition(same) {
                self.events.remove(recent + i);
            }
        }
        if self.events.len() >= QUEUE_CAPACITY {
            // spec 08.1: coalescable events go first, then the oldest
            let coalescable = self.events.iter().position(|e| is_coalescable(e.ty));
            if let Some(i) = coalescable {
                self.events.remove(i);
            } else {
                self.events.pop_front();
            }
            self.dropped = true;
        }
        self.events.push_back(event);
    }

    /// The last queued event.
    pub fn last_mut(&mut self) -> Option<&mut Event> {
        self.events.back_mut()
    }

    /// Number of queued events.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Whether no event is queued.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// A copy for a recording (spec 27.4): events `secret` accepts lose their text and keys.
    /// The bytes keep their lengths, so the copy writes the same events into the same space.
    #[must_use]
    pub fn redacted(&self, secret: impl Fn(&Event) -> bool) -> Self {
        let mut copy = self.clone();
        for e in &mut copy.events {
            if !secret(e) {
                continue;
            }
            match e.ty {
                event_type::KEY_DOWN | event_type::KEY_UP => {
                    // the logical key and the physical code name the character
                    e.a = 0;
                    e.v[0] = 0;
                }
                _ => {
                    if let Some(data) = &mut e.data {
                        let mut bytes = data.bytes.to_vec();
                        let nested: Vec<usize> = data
                            .relocs
                            .iter()
                            .filter_map(|&r| usize::try_from(r).ok())
                            .collect();
                        for (i, b) in bytes.iter_mut().enumerate() {
                            // nested DataRef offsets stay, so the buffer stays readable
                            if !nested.iter().any(|&r| (r..r + 4).contains(&i)) {
                                *b = b'*';
                            }
                        }
                        data.bytes = bytes.into();
                    }
                }
            }
        }
        copy
    }

    /// The queued events in order.
    pub fn iter(&self) -> impl Iterator<Item = &Event> {
        self.events.iter()
    }

    /// Replaces each event's node with `f(node)`.
    pub fn map_nodes(&mut self, mut f: impl FnMut(u32) -> u32) {
        for e in &mut self.events {
            e.node = f(e.node);
        }
    }

    /// Drops node-bound events whose node no longer exists (spec 08.1).
    pub fn prune(&mut self, alive: impl Fn(u32) -> bool) {
        self.events.retain(|e| !e.node_bound || alive(e.node));
    }

    /// Makes queued events of type `ty` for `node` survive the node's destruction.
    pub fn unbind(&mut self, node: u32, ty: u16) {
        for e in &mut self.events {
            if e.node == node && e.ty == ty {
                e.node_bound = false;
            }
        }
    }

    /// Keeps the first `mark` events and, after them, only those `keep` accepts.
    pub fn retain_after(&mut self, mark: usize, keep: impl Fn(&Event) -> bool) {
        let mut i = 0;
        self.events.retain(|e| {
            i += 1;
            i <= mark || keep(e)
        });
    }

    /// Writes as many whole events as fit into `out` (spec 02.2). `alive` tells whether a node
    /// still exists. Returns `None` when even the first pending event cannot fit, which only
    /// happens for buffers too small for that event.
    pub fn write(&mut self, out: &mut [u8], alive: impl Fn(u32) -> bool) -> Option<Written> {
        self.prune(alive);
        let mut records = Vec::new();
        let mut used = HEADER_SIZE;
        while let Some(e) = self.events.front() {
            if used + e.encoded_len() > out.len() {
                break;
            }
            used += e.encoded_len();
            if let Some(e) = self.events.pop_front() {
                records.push(e);
            }
        }
        if records.is_empty() && !self.events.is_empty() {
            return None;
        }
        let mut flag_bits = 0;
        if !self.events.is_empty() {
            flag_bits |= flags::MORE;
        }
        if self.dropped {
            flag_bits |= flags::DROPPED;
            self.dropped = false;
        }
        self.buffer_number = self.buffer_number.wrapping_add(1);
        Some(encode(out, &records, flag_bits, self.buffer_number))
    }
}

fn is_coalescable(ty: u16) -> bool {
    use event_type as e;
    matches!(
        ty,
        e::POINTER_MOVE
            | e::SCROLL
            | e::LAYOUT
            | e::DRAG_OVER
            | e::WINDOW_RESIZED
            | e::WINDOW_MOVED
            | e::VISIBLE_RANGE
    )
}

fn put(out: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(dst) = out.get_mut(at..at + bytes.len()) {
        dst.copy_from_slice(bytes);
    }
}

/// Encodes events into `out`, which the caller sized to fit (spec 03.1, 03.4).
fn encode(out: &mut [u8], events: &[Event], flag_bits: u16, number: u32) -> Written {
    let data_offset = HEADER_SIZE + RECORD_SIZE * events.len();
    let data_len: usize = events.iter().map(Event::data_len).sum();
    let as_u32 = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    put(out, 0, &EVENT_MAGIC);
    put(out, 4, &FORMAT_VERSION.to_le_bytes());
    put(out, 6, &flag_bits.to_le_bytes());
    put(out, 8, &as_u32(events.len()).to_le_bytes());
    put(out, 12, &as_u32(data_offset).to_le_bytes());
    put(out, 16, &as_u32(data_len).to_le_bytes());
    put(out, 20, &number.to_le_bytes());
    put(out, 24, &[0; 8]);
    let mut data_at = 0usize;
    for (i, e) in events.iter().enumerate() {
        let at = HEADER_SIZE + RECORD_SIZE * i;
        let mut v = e.v;
        if let Some(d) = &e.data {
            // spec 03.4: the DataRef of an event sits in v.u32[2..3]
            v[2] = as_u32(data_at);
            v[3] = as_u32(d.bytes.len());
            let mut bytes = d.bytes.to_vec();
            for at in &d.relocs {
                // spec 03.5: nested DataRefs are relative to the start of the data area
                let at = usize::try_from(*at).unwrap_or(usize::MAX);
                if let Some(word) = bytes.get_mut(at..at + 4) {
                    let rel = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
                    word.copy_from_slice(&rel.wrapping_add(as_u32(data_at)).to_le_bytes());
                }
            }
            put(out, data_offset + data_at, &bytes);
            let padded = bytes.len().next_multiple_of(4);
            put(
                out,
                data_offset + data_at + bytes.len(),
                &[0; 3][..padded - bytes.len()],
            );
            data_at += padded;
        }
        put(out, at, &e.ty.to_le_bytes());
        put(out, at + 2, &e.sub.to_le_bytes());
        put(out, at + 4, &e.node.to_le_bytes());
        put(out, at + 8, &e.a.to_le_bytes());
        put(out, at + 12, &e.b.to_le_bytes());
        for (k, w) in v.iter().enumerate() {
            put(out, at + 16 + 4 * k, &w.to_le_bytes());
        }
    }
    Written {
        count: as_u32(events.len()),
        bytes: data_offset + data_len,
    }
}

/// Data-area payload of an event with the positions of nested `DataRef` offsets, which are
/// relocated when the event buffer is written (spec 03.5).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Payload {
    /// Payload bytes; nested offsets are relative to the payload start.
    pub bytes: Box<[u8]>,
    /// Byte positions of nested `DataRef` offsets.
    pub relocs: Box<[u32]>,
}

impl Payload {
    /// A payload without nested references, e.g. a message text.
    pub fn plain(bytes: &[u8]) -> Self {
        Self {
            bytes: bytes.into(),
            relocs: Box::default(),
        }
    }
}

/// Little-endian writer for event payload structures (spec 04.4).
#[derive(Debug, Default)]
pub struct PayloadWriter {
    bytes: Vec<u8>,
    tail: Vec<(usize, Vec<u8>)>,
}

impl PayloadWriter {
    /// Appends a u32.
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.bytes.extend_from_slice(&v.to_le_bytes());
        self
    }

    /// Appends an f32.
    pub fn f32(&mut self, v: f32) -> &mut Self {
        self.u32(v.to_bits())
    }

    /// Appends a `DataRef` whose target bytes are placed after the fixed part.
    pub fn data_ref(&mut self, bytes: &[u8]) -> &mut Self {
        self.tail.push((self.bytes.len(), bytes.to_vec()));
        self.u32(0).u32(0)
    }

    /// Lays out the referenced bytes after the fixed part and returns the payload.
    pub fn finish(mut self) -> Payload {
        let mut relocs = Vec::new();
        for (at, bytes) in std::mem::take(&mut self.tail) {
            let offset = u32::try_from(self.bytes.len()).unwrap_or(0);
            let len = u32::try_from(bytes.len()).unwrap_or(0);
            put(&mut self.bytes, at, &offset.to_le_bytes());
            put(&mut self.bytes, at + 4, &len.to_le_bytes());
            relocs.push(u32::try_from(at).unwrap_or(0));
            self.bytes.extend_from_slice(&bytes);
            self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        }
        Payload {
            bytes: self.bytes.into_boxed_slice(),
            relocs: relocs.into_boxed_slice(),
        }
    }
}
