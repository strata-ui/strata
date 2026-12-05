"""Typed parts of the Rust backend of strata-gen (spec 23.3, 23.5, 23.6).

Imported by tools/strata_gen.py, which writes the layer 0 constants, the buffer writer and the
raw event reader. This module adds what spec 23.5 names for Rust: enums as Rust enums
(`FlexDirection::RowReverse`), flag sets as bit sets (`State::FOCUS_VISIBLE`, without the
`bitflags` crate), events as one enum (`Event::TextChanged { .. }`) and queries as futures.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import strata_gen as gen

if TYPE_CHECKING:
    import schema_tool
    from strata_gen import Model

# fields of an event record (spec 03.4) in record order, with their Rust types
_EVENT_FIELDS = (("sub", "u16"), ("node", "u32"), ("a", "u32"), ("b", "u32"), ("v", "[u32; 4]"))


def pascal(name: str) -> str:
    """`row_reverse` or `TEXT_CHANGED` as `RowReverse` or `TextChanged` (spec 23.5)."""
    return "".join(part[:1].upper() + part[1:] for part in name.lower().split("_") if part)


def _doc(text: str) -> str:
    """Schema text as one line of a doc comment."""
    return " ".join(text.split())


def _enum(m: Model, name: str, enum: schema_tool.Enum) -> list[str]:
    values = [(pascal(v), v, m.enum_value(enum, i)) for i, v in enumerate(enum.values)]
    doc = f": {_doc(enum.doc)}" if enum.doc else ""
    out = [
        f"/// Enum `{name}`{gen.sentence(doc) if doc else '.'}",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]",
        "#[repr(u32)]",
        f"pub enum {name} {{",
    ]
    for variant, value, number in values:
        out += [f"    /// `{value}`.", f"    {variant} = {number},"]
    out += [
        "}",
        "",
        f"impl {name} {{",
        "    /// Every value, in schema order.",
        f"    pub const ALL: [Self; {len(values)}] = [",
        *(f"        Self::{variant}," for variant, _, _ in values),
        "    ];",
        "",
        "    /// The number the buffer carries.",
        "    pub const fn value(self) -> u32 {",
        "        self as u32",
        "    }",
        "",
        "    /// The value for a number from a buffer, if the schema knows it.",
        "    pub const fn from_value(value: u32) -> Option<Self> {",
        "        Some(match value {",
        *(f"            {number} => Self::{variant}," for variant, _, number in values),
        "            _ => return None,",
        "        })",
        "    }",
        "",
        "    /// The schema name.",
        "    pub const fn name(self) -> &'static str {",
        "        match self {",
        *(f'            Self::{variant} => "{value}",' for variant, value, _ in values),
        "        }",
        "    }",
        "}",
        "",
        f"impl From<{name}> for u32 {{",
        f"    fn from(value: {name}) -> Self {{",
        "        value.value()",
        "    }",
        "}",
    ]
    return out


def _flags(m: Model, name: str, enum: schema_tool.Enum) -> list[str]:
    values = [(v.upper(), v, m.enum_value(enum, i)) for i, v in enumerate(enum.values)]
    mask = 0
    for _, _, number in values:
        mask |= number
    doc = f": {_doc(enum.doc)}" if enum.doc else ""
    out = [
        f"/// Flags `{name}`{gen.sentence(doc) if doc else '.'}",
        "#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]",
        f"pub struct {name}(u32);",
        "",
        f"impl {name} {{",
    ]
    for const, value, number in values:
        out += [f"    /// `{value}`.", f"    pub const {const}: Self = Self({number});"]
    out += [
        "    /// Every flag the schema defines.",
        f"    pub const ALL: Self = Self({mask});",
        "",
        "    /// No flag.",
        "    pub const fn empty() -> Self {",
        "        Self(0)",
        "    }",
        "",
        "    /// The bits the buffer carries.",
        "    pub const fn bits(self) -> u32 {",
        "        self.0",
        "    }",
        "",
        "    /// The flags of `bits`, or `None` if a bit is unknown to the schema.",
        "    pub const fn from_bits(bits: u32) -> Option<Self> {",
        "        if bits & !Self::ALL.0 == 0 { Some(Self(bits)) } else { None }",
        "    }",
        "",
        "    /// The flags of `bits`; unknown bits are dropped.",
        "    pub const fn from_bits_truncate(bits: u32) -> Self {",
        "        Self(bits & Self::ALL.0)",
        "    }",
        "",
        "    /// Whether no flag is set.",
        "    pub const fn is_empty(self) -> bool {",
        "        self.0 == 0",
        "    }",
        "",
        "    /// Whether every flag of `other` is set.",
        "    pub const fn contains(self, other: Self) -> bool {",
        "        self.0 & other.0 == other.0",
        "    }",
        "",
        "    /// Whether a flag of `other` is set.",
        "    pub const fn intersects(self, other: Self) -> bool {",
        "        self.0 & other.0 != 0",
        "    }",
        "",
        "    /// Sets the flags of `other`.",
        "    pub fn insert(&mut self, other: Self) {",
        "        self.0 |= other.0;",
        "    }",
        "",
        "    /// Clears the flags of `other`.",
        "    pub fn remove(&mut self, other: Self) {",
        "        self.0 &= !other.0;",
        "    }",
        "}",
        "",
        f"impl core::ops::BitOr for {name} {{",
        "    type Output = Self;",
        "",
        "    fn bitor(self, other: Self) -> Self {",
        "        Self(self.0 | other.0)",
        "    }",
        "}",
        "",
        f"impl core::ops::BitOrAssign for {name} {{",
        "    fn bitor_assign(&mut self, other: Self) {",
        "        self.0 |= other.0;",
        "    }",
        "}",
        "",
        f"impl core::ops::BitAnd for {name} {{",
        "    type Output = Self;",
        "",
        "    fn bitand(self, other: Self) -> Self {",
        "        Self(self.0 & other.0)",
        "    }",
        "}",
        "",
        f"impl core::ops::Not for {name} {{",
        "    type Output = Self;",
        "",
        "    fn not(self) -> Self {",
        "        Self(!self.0 & Self::ALL.0)",
        "    }",
        "}",
        "",
        f"impl From<{name}> for u32 {{",
        f"    fn from(value: {name}) -> Self {{",
        "        value.0",
        "    }",
        "}",
    ]
    return out


def rs_enums(m: Model) -> str:
    """Typed enums and flag sets (spec 23.5)."""
    out = [
        m.header("//") + "//! Typed enums and flag sets (spec 23.5): `FlexDirection::RowReverse`,\n"
        "//! `State::FOCUS_VISIBLE`. `value()`, `bits()` and `u32::from` give the numbers the\n"
        "//! writer takes; `from_value` and `from_bits` read them back totally."
    ]
    for name, enum in sorted(m.schema.enums.items()):
        typed = gen.ENUM_RENAMES.get(name, name)
        out.append("\n".join((_flags if enum.flags else _enum)(m, typed, enum)))
    return "\n\n".join(out) + "\n"


def _variant_fields(m: Model, event: schema_tool.Entry) -> list[tuple[str, str, str]]:
    """(field, Rust type, schema description) of the record fields an event uses."""
    fields = [(f, t, event.fields[f]) for f, t in _EVENT_FIELDS if f in event.fields]
    kind = m.data_events().get(event.id)
    if kind == "always":
        fields.append(("data", "Vec<u8>", event.fields.get("data", "the bytes of the DataRef")))
    elif kind == "query":
        fields.append(
            ("data", "Option<Vec<u8>>", "the bytes of the DataRef, for results in the data area")
        )
    return fields


def rs_events(m: Model) -> str:
    """The typed event enum (spec 23.5 `Event::TextChanged { .. }`)."""
    events = list(m.schema.entries("events"))
    out = [
        m.header("//")
        + "//! Typed events (spec 23.3, 23.5): one variant per event type with the record fields\n"
        "//! the schema gives it, built from the raw events of `read_events`.\n",
        "use super::ids::event_type;",
        "use super::reader;",
        "",
        "/// An event, typed by its event type.",
        "#[derive(Clone, Debug, PartialEq, Eq)]",
        "pub enum Event {",
    ]
    for e in events:
        out.append(f"    /// `{e.name}`: {gen.sentence(_doc(e.fields.get('doc', '')))}")
        out.extend(gen.rs_deprecated(e, "    "))
        fields = _variant_fields(m, e)
        if not fields:
            out.append(f"    {pascal(e.name)},")
            continue
        out.append(f"    {pascal(e.name)} {{")
        for field, ty, doc in fields:
            out += [f"        /// {gen.sentence(_doc(doc))}", f"        {field}: {ty},"]
        out.append("    },")
    out += [
        "    /// An event type this binding does not know (a newer core), kept raw.",
        "    Unknown(reader::Event),",
        "}",
        "",
        "impl Event {",
        "    /// The typed form of a raw event.",
        '    #[allow(deprecated, reason = "deprecated events are still read (spec 25.3)")]',
        "    pub fn from_raw(raw: &reader::Event) -> Self {",
        "        match raw.ty {",
    ]
    for e in events:
        fields = _variant_fields(m, e)
        values: list[str] = []
        for field, ty, _ in fields:
            if field == "data":
                value = "raw.data.clone()" + (".unwrap_or_default()" if ty == "Vec<u8>" else "")
                values.append(f"data: {value}")
            else:
                values.append(f"{field}: raw.{field}")
        body = f" {{ {', '.join(values)} }}" if values else ""
        out.append(f"            event_type::{e.name} => Self::{pascal(e.name)}{body},")
    out += [
        "            _ => Self::Unknown(raw.clone()),",
        "        }",
        "    }",
        "",
        "    /// The schema name of the event type.",
        '    #[allow(deprecated, reason = "deprecated events are still named (spec 25.3)")]',
        "    pub fn name(&self) -> Option<&'static str> {",
        "        Some(match self {",
    ]
    for e in events:
        pattern = f"Self::{pascal(e.name)}" + (" { .. }" if _variant_fields(m, e) else "")
        out.append(f'            {pattern} => "{e.name}",')
    out += [
        "            Self::Unknown(raw) => return raw.name(),",
        "        })",
        "    }",
        "",
        "    /// The raw form, the inverse of [`Event::from_raw`]: 0 in the fields the variant",
        "    /// does not carry.",
        '    #[allow(deprecated, reason = "deprecated events are still read (spec 25.3)")]',
        "    pub fn to_raw(&self) -> reader::Event {",
        "        let mut raw = reader::Event {",
        "            ty: 0,",
        "            sub: 0,",
        "            node: 0,",
        "            a: 0,",
        "            b: 0,",
        "            v: [0; 4],",
        "            data: None,",
        "        };",
        "        match self {",
    ]
    for e in events:
        fields = _variant_fields(m, e)
        names = ", ".join(f for f, _, _ in fields)
        pattern = f"Self::{pascal(e.name)}" + (f" {{ {names} }}" if fields else "")
        sets = [f"raw.ty = event_type::{e.name};"]
        for field, ty, _ in fields:
            if field == "data":
                if ty == "Vec<u8>":
                    sets.append("raw.data = Some(data.clone());")
                else:
                    sets.append("raw.data.clone_from(data);")
            else:
                sets.append(f"raw.{field} = *{field};")
        out.append(f"            {pattern} => {{ {' '.join(sets)} }}")
    out += [
        "            Self::Unknown(event) => return event.clone(),",
        "        }",
        "        raw",
        "    }",
        "}",
        "",
        "impl From<&reader::Event> for Event {",
        "    fn from(raw: &reader::Event) -> Self {",
        "        Self::from_raw(raw)",
        "    }",
        "}",
    ]
    return "\n".join(out) + "\n"


RS_QUERIES = """//! Layer 1 queries (spec 23.3, 09): `QUERY` with a request ID from a thread-safe counter,
//! answered by the `QUERY_RESULT` with the same ID, as a `Future` or polled with `result`.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};

use super::ids::{event_type, op};
use super::reader::Event;
use super::writer::Batch;

#[derive(Debug, Default)]
struct Slot {
    result: Option<Event>,
    waker: Option<Waker>,
}

/// The answer to one query: ready once [`Queries::answer`] saw its `QUERY_RESULT`.
#[derive(Clone, Debug)]
pub struct QueryFuture {
    request: u32,
    slot: Arc<Mutex<Slot>>,
}

impl QueryFuture {
    /// The request ID the `QUERY` carries in `b`.
    pub fn request(&self) -> u32 {
        self.request
    }

    /// The `QUERY_RESULT`, once it arrived.
    pub fn result(&self) -> Option<Event> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner).result.clone()
    }
}

impl Future for QueryFuture {
    type Output = Event;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Event> {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(event) = slot.result.clone() {
            return Poll::Ready(event);
        }
        slot.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

/// Open queries by request ID. Shared between threads: any thread may ask, the thread that
/// reads the events answers (spec 23.3 "Threads").
#[derive(Debug, Default)]
pub struct Queries {
    next: AtomicU32,
    open: Mutex<HashMap<u32, QueryFuture>>,
}

impl Queries {
    /// No open queries; request IDs start at 1.
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes a `QUERY` of `kind` (`QueryKind`) on `node` into `batch` and returns the future
    /// of its answer. `v` holds the arguments of the kind (spec 09.3).
    pub fn query(&self, batch: &mut Batch, kind: u32, node: u32, v: [u32; 4]) -> QueryFuture {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        // after the counter wraps, 0 and IDs still waiting for their answer are skipped
        let request = loop {
            let id = self.next.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if id != 0 && !open.contains_key(&id) {
                break id;
            }
        };
        let future = QueryFuture {
            request,
            slot: Arc::default(),
        };
        open.insert(request, future.clone());
        drop(open);
        batch.record(op::QUERY, 0, node, kind, request, v);
        future
    }

    /// Forgets the open query `request`, for a batch that was never submitted or was refused;
    /// `true` if it was open. Its future stays pending.
    pub fn cancel(&self, request: u32) -> bool {
        self.open.lock().unwrap_or_else(PoisonError::into_inner).remove(&request).is_some()
    }

    /// Fulfils the query `event` answers; `true` if it was the `QUERY_RESULT` of an open one.
    pub fn answer(&self, event: &Event) -> bool {
        if event.ty != event_type::QUERY_RESULT {
            return false;
        }
        let open = self.open.lock().unwrap_or_else(PoisonError::into_inner).remove(&event.b);
        let Some(future) = open else {
            return false;
        };
        let waker = {
            let mut slot = future.slot.lock().unwrap_or_else(PoisonError::into_inner);
            slot.result = Some(event.clone());
            slot.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        true
    }

    /// How many queries wait for their answer.
    pub fn pending(&self) -> usize {
        self.open.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}
"""


def rs_queries(m: Model) -> str:
    """Queries as futures (spec 23.3)."""
    return m.header("//") + RS_QUERIES
