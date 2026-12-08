#!/usr/bin/env python3
"""strata-gen: generates binding layers 0 and 1 from the schema (spec 23.2).

Usage:
    python tools/strata_gen.py --lang python --out bindings/python/strata/_generated
    python tools/strata_gen.py --lang rust --out bindings/rust/strata/src/generated
    python tools/strata_gen.py --lang typescript --out bindings/typescript/src/generated
    python tools/strata_gen.py check     # regenerates all and fails on any difference

Each backend is a small description of the type mapping plus text templates below. The
output is deterministic and starts with the schema version and hash. Requires Python 3.11
or newer and nothing else (like tools/schema_tool.py).
"""

from __future__ import annotations

import argparse
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import strata_gen_ts
from strata_gen_model import ENUM_RENAMES, ROOT, Model, load_model, prop_kind, sentence

TARGETS = {
    "python": ROOT / "bindings" / "python" / "strata" / "_generated",
    "rust": ROOT / "bindings" / "rust" / "strata" / "src" / "generated",
    "typescript": ROOT / "bindings" / "typescript" / "src" / "generated",
}


# ---------------------------------------------------------------------------
# Python backend
# ---------------------------------------------------------------------------

PY_KINDS = {
    # kind: (type hint, struct format of v, arguments)
    "f32": ("float", "fIII", "value, 0, 0, 0"),
    "i32": ("int", "iIII", "value, 0, 0, 0"),
    "u32": ("int", "IIII", "value, 0, 0, 0"),
    "bool": ("bool", "IIII", "1 if value else 0, 0, 0, 0"),
    "color": (
        "tuple[float, float, float, float]",
        "ffff",
        "value[0], value[1], value[2], value[3]",
    ),
    "vec4": ("tuple[float, float, float, float]", "ffff", "value[0], value[1], value[2], value[3]"),
    "rect": ("tuple[float, float, float, float]", "ffff", "value[0], value[1], value[2], value[3]"),
    "vec2": ("tuple[float, float]", "ffII", "value[0], value[1], 0, 0"),
    "length": ("float", "fIII", "value, unit, 0, 0"),
    "gridline": ("tuple[int, int, int]", "iiII", "value[0], value[1], value[2], 0"),
}

PY_WRITER_HEAD = """
\"\"\"Layer 1 buffer writer (spec 23.3): one method per command, one setter per property.

Each setter packs its record with one precompiled `struct.Struct`, so a call costs one pack
and one append. Mass updates go through the `set_bulk_*` methods (`SET_BULK`).
\"\"\"

from __future__ import annotations

import struct
import sys
from array import array
from typing import TYPE_CHECKING

from strata._generated import ids

if TYPE_CHECKING:
    from collections.abc import Iterable, Sequence

_REC = struct.Struct("<HHIIIIIII")
_HEAD = struct.Struct("<4sHHIIIIII")
_V = {
    "fIII": struct.Struct("<HHIIIfIII"),
    "iIII": struct.Struct("<HHIIIiIII"),
    "IIII": _REC,
    "ffff": struct.Struct("<HHIIIffff"),
    "ffII": struct.Struct("<HHIIIffII"),
    "iiII": struct.Struct("<HHIIIiiII"),
}
_SET = 0x{set_op:04X}
_SET_DATA = 0x{set_data_op:04X}
_SET_BULK = 0x{set_bulk_op:04X}
_TYPES = dict(ids.PROPERTIES.values())
_WORD = 4
if array("I").itemsize != _WORD:  # pragma: no cover - every CPython platform in use
    msg = "array('I') must hold 32-bit words"
    raise ImportError(msg)


def string_list(items: Iterable[str]) -> bytes:
    \"\"\"Encodes a StringList (spec 04.4).\"\"\"
    parts = list(items)
    out = bytearray(struct.pack("<I", len(parts)))
    for text in parts:
        raw = text.encode()
        out += struct.pack("<I", len(raw)) + raw
        out += b"\\0" * (-len(out) % 4)
    return bytes(out)


def _bits(values: Sequence[float]) -> array[int]:
    out = array("I")
    out.frombytes(array("f", values).tobytes())
    return out


def _bulk_type(prop: int, types: tuple[str, ...]) -> None:
    if _TYPES.get(prop) not in types:
        msg = f"property 0x{prop:04X} is not {' or '.join(types)}"
        raise ValueError(msg)


def bulk_entries(nodes: Sequence[int], columns: Sequence[array[int]]) -> bytes:
    \"\"\"BulkEntries (spec 04.4): per node its ID and up to four value words.\"\"\"
    words = array("I", bytes(20 * len(nodes)))
    words[0::5] = array("I", nodes)
    for i, column in enumerate(columns):
        if len(column) != len(nodes):
            msg = "every column needs one value per node"
            raise ValueError(msg)
        words[1 + i :: 5] = column
    if sys.byteorder == "big":
        words.byteswap()
    return words.tobytes()


class Batch:
    \"\"\"A command buffer. Reusable: `finish` returns the bytes, `clear` starts over.\"\"\"

    __slots__ = ("_count", "_data", "_records", "batch_id", "flags")

    batch_id: int
    flags: int
    _records: bytearray
    _data: bytearray
    _count: int

    def __init__(self, batch_id: int = 0, flags: int = 0) -> None:
        \"\"\"An empty batch.\"\"\"
        self.batch_id = batch_id
        self.flags = flags
        self._records = bytearray()
        self._data = bytearray()
        self._count = 0

    def clear(self) -> None:
        \"\"\"Empties the buffer for the next batch.\"\"\"
        self._records.clear()
        self._data.clear()
        self._count = 0

    def record(
        self,
        op: int,
        prop: int = 0,
        node: int = 0,
        a: int = 0,
        b: int = 0,
        v: tuple[int, int, int, int] = (0, 0, 0, 0),
    ) -> Batch:
        \"\"\"Appends a raw record.\"\"\"
        self._records += _REC.pack(op, prop, node, a, b, v[0], v[1], v[2], v[3])
        self._count += 1
        return self

    def data(self, raw: bytes | str) -> tuple[int, int]:
        \"\"\"Appends bytes to the data area (4-byte aligned) and returns the DataRef.\"\"\"
        if isinstance(raw, str):
            raw = raw.encode()
        offset = len(self._data)
        self._data += raw
        self._data += b"\\0" * (-len(self._data) % 4)
        return offset, len(raw)

    def set_bulk_raw(self, prop: int, count: int, entries: bytes, *, state: int = 0) -> Batch:
        \"\"\"`SET_BULK` with ready BulkEntries.\"\"\"
        offset, length = self.data(entries)
        return self.record(_SET_BULK, prop, 0, count, state, (offset, length, 0, 0))

    def set_bulk_f32(
        self, prop: int, nodes: Sequence[int], values: Sequence[float], *, state: int = 0
    ) -> Batch:
        \"\"\"Sets an `f32` property on many nodes (`SET_BULK`).\"\"\"
        _bulk_type(prop, ("f32",))
        return self.set_bulk_raw(
            prop, len(nodes), bulk_entries(nodes, [_bits(values)]), state=state
        )

    def set_bulk_length(
        self,
        prop: int,
        nodes: Sequence[int],
        values: Sequence[float],
        unit: int = ids.Unit.PX,
        *,
        state: int = 0,
    ) -> Batch:
        \"\"\"Sets a `length` property on many nodes in one unit (`SET_BULK`).\"\"\"
        _bulk_type(prop, ("length",))
        units = array("I", [unit]) * len(nodes)
        entries = bulk_entries(nodes, [_bits(values), units])
        return self.set_bulk_raw(prop, len(nodes), entries, state=state)

    def set_bulk_f32x4(
        self,
        prop: int,
        nodes: Sequence[int],
        columns: tuple[Sequence[float], Sequence[float], Sequence[float], Sequence[float]],
        *,
        state: int = 0,
    ) -> Batch:
        \"\"\"Sets a `color`, `vec4` or `rect` property on many nodes (`SET_BULK`).

        `columns` holds one sequence per component, each with one value per node.
        \"\"\"
        _bulk_type(prop, ("color", "vec4", "rect"))
        entries = bulk_entries(nodes, [_bits(c) for c in columns])
        return self.set_bulk_raw(prop, len(nodes), entries, state=state)

    def finish(self) -> bytes:
        \"\"\"The complete buffer (spec 03.1).\"\"\"
        offset = ids.HEADER_SIZE + ids.RECORD_SIZE * self._count
        head = _HEAD.pack(
            ids.COMMAND_MAGIC,
            ids.FORMAT_VERSION,
            self.flags,
            self._count,
            offset,
            len(self._data),
            self.batch_id,
            0,
            0,
        )
        return head + bytes(self._records) + bytes(self._data)
"""


def py_ids(m: Model) -> str:
    """Python layer 0: constants and enums."""
    out = [
        m.header("#"),
        '"""Layer 0 constants: every ID of the schema (spec 23.1)."""\n',
        "from enum import IntEnum, IntFlag\n",
    ]
    meta = m.meta
    out.append(f"SCHEMA_VERSION = {m.version!r}")
    out.append(f"SCHEMA_HASH = 0x{m.hash:016X}")
    out.append(f"FORMAT_VERSION = {meta['format_version']}")
    out.append(f"ABI_VERSION = {meta['abi_version']}")
    out.append(f"COMMAND_MAGIC = {str(meta['command_magic']).encode()!r}")
    out.append(f"EVENT_MAGIC = {str(meta['event_magic']).encode()!r}")
    out.append(f"HEADER_SIZE = {meta['header_size']}")
    out.append(f"RECORD_SIZE = {meta['record_size']}")
    out.append(f"APP_NODE_ID = 0x{int(str(meta['app_node_id'])):08X}\n")
    for name, enum in sorted(m.schema.enums.items()):
        cls = ENUM_RENAMES.get(name, name)
        base = "IntFlag" if enum.flags else "IntEnum"
        out.append(f"\nclass {cls}({base}):")
        out.append(f'    """{sentence(enum.doc or f"`{name}` from the schema")}"""\n')
        for i, value in enumerate(enum.values):
            out.append(f"    {value.upper()} = {m.enum_value(enum, i)}")
    out.append("\n# Every property: name -> (ID, schema type of spec 04.1)")
    out.append("PROPERTIES = {")
    out.extend(
        f'    "{e.name}": (0x{e.id:04X}, "{e.fields["type"]}"),'
        for e in m.schema.entries("properties")
    )
    out.append("}")
    for catalog, cls in (
        ("commands", "Op"),
        ("properties", "Prop"),
        ("events", "EventType"),
        ("diagnostics", "Diagnostic"),
    ):
        out.append(f"\n\nclass {cls}(IntEnum):")
        out.append(f'    """{catalog} of the schema."""\n')
        out.extend(f"    {e.name.upper()} = 0x{e.id:04X}" for e in m.schema.entries(catalog))
    return "\n".join(out) + "\n"


def py_writer(m: Model) -> str:
    """Python layer 1: the buffer writer."""
    ops = {c.name: c.id for c in m.schema.entries("commands")}
    head = (
        PY_WRITER_HEAD.replace("{set_op:04X}", f"{ops['SET']:04X}")
        .replace("{set_data_op:04X}", f"{ops['SET_DATA']:04X}")
        .replace("{set_bulk_op:04X}", f"{ops['SET_BULK']:04X}")
    )
    out = [m.header("#") + head]
    for c in m.schema.entries("commands"):
        params = [p for p in ("node", "prop", "a", "b") if p in c.fields]
        sig = "".join(f", {p}: int = 0" for p in params)
        if "v" in c.fields:
            sig += ", v: tuple[int, int, int, int] = (0, 0, 0, 0)"
        args = ", ".join(p if p in params else "0" for p in ("prop", "node", "a", "b"))
        vexpr = "v[0], v[1], v[2], v[3]" if "v" in c.fields else "0, 0, 0, 0"
        out.append(f"\n    def {c.name.lower()}(self{sig}) -> Batch:")
        out.append(f'        """`{c.name}`: {sentence(c.fields.get("doc", ""))}"""')
        out.append(f"        self._records += _REC.pack(0x{c.id:04X}, {args}, {vexpr})")
        out.append("        self._count += 1")
        out.append("        return self")
    for p in m.schema.entries("properties"):
        type_ = p.fields["type"]
        kind = prop_kind(type_)
        name = p.name
        doc = f'        """`{name}`: {sentence(p.fields.get("doc", ""))}"""'
        if kind in ("string", "data"):
            hint = "str | bytes" if kind == "string" else "bytes"
            if type_ == "data:StringList":
                hint = "Iterable[str] | bytes"
            out.append(
                f"\n    def set_{name}(self, node: int, value: {hint}, *, state: int = 0) -> Batch:"
            )
            out.append(doc)
            if type_ == "data:StringList":
                out.append("        if not isinstance(value, (bytes, bytearray)):")
                out.append("            value = string_list(value)")
            out.append("        offset, length = self.data(value)")
            out.append(
                f"        return self.record(_SET_DATA, 0x{p.id:04X}, node, 0, state, "
                "(offset, length, 0, 0))"
            )
            continue
        hint, fmt, args = PY_KINDS[kind]
        unit = ", unit: int = ids.Unit.PX" if kind == "length" else ""
        star = "*, " if kind == "bool" else ""
        stars = "" if kind == "bool" else "*, "
        out.append(
            f"\n    def set_{name}(self, node: int, {star}value: {hint}{unit}, {stars}state: int = 0) -> Batch:"
        )
        out.append(doc)
        out.append(
            f'        self._records += _V["{fmt}"].pack(_SET, 0x{p.id:04X}, node, 0, state, {args})'
        )
        out.append("        self._count += 1")
        out.append("        return self")
    return "\n".join(out) + "\n"


PY_READER_HEAD = '''
"""Layer 1 event reader (spec 23.3): typed events from an event buffer."""

from __future__ import annotations

import struct
from dataclasses import dataclass

from strata._generated import ids

_HEAD = struct.Struct("<4sHHIIIIII")
_REC = struct.Struct("<HHIIIIIII")
_F32 = struct.Struct("<4f")


class ReadError(ValueError):
    """The event buffer is malformed."""


@dataclass(frozen=True, slots=True)
class Event:
    """An event; `data` holds the bytes its DataRef points to, copied from the buffer."""

    type: int
    sub: int
    node: int
    a: int
    b: int
    v: tuple[int, int, int, int]
    data: bytes | None = None

    @property
    def v_f32(self) -> tuple[float, float, float, float]:
        """`v` as four f32."""
        return _F32.unpack(struct.pack("<4I", *self.v))

    @property
    def name(self) -> str:
        """Schema name of the event type."""
        try:
            return ids.EventType(self.type).name
        except ValueError:
            return f"UNKNOWN_{self.type:04X}"
'''


def py_reader(m: Model) -> str:
    """Python layer 1: the event reader."""
    out = [m.header("#") + PY_READER_HEAD]
    data_events = m.data_events()
    always = sorted(k for k, v in data_events.items() if v == "always")
    out.append(f"\n_DATA_ALWAYS = frozenset({{{', '.join(f'0x{t:04X}' for t in always)}}})")
    out.append(f"_DATA_QUERIES = frozenset({{{', '.join(str(q) for q in m.data_queries())}}})")
    query_result = next(e.id for e in m.schema.entries("events") if e.name == "QUERY_RESULT")
    out.append(f"_QUERY_RESULT = 0x{query_result:04X}\n")
    out.append('''

def read_events(buffer: bytes) -> tuple[int, list[Event]]:
    """Decodes an event buffer (spec 03.1, 03.4): returns the header flags and the events."""
    if len(buffer) < ids.HEADER_SIZE:
        msg = "buffer shorter than the header"
        raise ReadError(msg)
    magic, version, flags, count, offset, length, _, _, _ = _HEAD.unpack_from(buffer)
    if magic != ids.EVENT_MAGIC:
        msg = "not an event buffer"
        raise ReadError(msg)
    if version != ids.FORMAT_VERSION:
        msg = f"format version {version}, expected {ids.FORMAT_VERSION}"
        raise ReadError(msg)
    # spec 03.1: the buffer ends exactly with the data area
    if offset != ids.HEADER_SIZE + ids.RECORD_SIZE * count or offset + length != len(buffer):
        msg = "record count and data area do not match the buffer"
        raise ReadError(msg)
    area = buffer[offset : offset + length]
    events: list[Event] = []
    for i in range(count):
        ty, sub, node, a, b, *v = _REC.unpack_from(buffer, ids.HEADER_SIZE + ids.RECORD_SIZE * i)
        data = None
        if ty in _DATA_ALWAYS or (ty == _QUERY_RESULT and sub in _DATA_QUERIES):
            start, size = v[2], v[3]
            # spec 03.5: with length 0 the offset is ignored
            if size and start + size > len(area):
                msg = f"event {i}: DataRef outside the data area"
                raise ReadError(msg)
            data = bytes(area[start : start + size]) if size else b""
        events.append(Event(ty, sub, node, a, b, (v[0], v[1], v[2], v[3]), data))
    return flags, events
''')
    return "\n".join(out)


PY_FFI = '''
"""Layer 0 (spec 23.3): loads the native library with ctypes and checks its versions."""

from __future__ import annotations

import ctypes
import os
import sys

from strata._generated import ids


class StrataConfig(ctypes.Structure):
    """`StrataConfig` of spec 02.1."""

    _fields_ = [
        ("struct_size", ctypes.c_uint32),
        ("abi_version", ctypes.c_uint32),
        ("flags", ctypes.c_uint32),
        ("renderer", ctypes.c_uint32),
        ("app_id", ctypes.c_char_p),
        ("app_name", ctypes.c_char_p),
        ("app_version", ctypes.c_char_p),
        ("resource_root", ctypes.c_char_p),
        ("max_event_coalesce_ms", ctypes.c_uint32),
        ("reserved", ctypes.c_uint32 * 7),
    ]


def _default_name() -> str:
    if sys.platform == "win32":
        return "strata.dll"
    if sys.platform == "darwin":
        return "libstrata.dylib"
    return "libstrata.so"


def load(path: str | None = None) -> ctypes.CDLL:
    """Loads the core (`STRATA_LIBRARY` or the platform name) and checks the ABI version."""
    lib = ctypes.CDLL(path or os.environ.get("STRATA_LIBRARY") or _default_name())
    lib.strata_abi_version.argtypes = []
    lib.strata_abi_version.restype = ctypes.c_uint32
    found = lib.strata_abi_version()
    if found != ids.ABI_VERSION:
        msg = f"the Strata core has ABI version {found}, this binding needs {ids.ABI_VERSION}"
        raise RuntimeError(msg)
    lib.strata_init.argtypes = [ctypes.POINTER(StrataConfig), ctypes.POINTER(ctypes.c_void_p)]
    lib.strata_init.restype = ctypes.c_int32
    lib.strata_submit.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t]
    lib.strata_submit.restype = ctypes.c_int32
    lib.strata_frame.argtypes = [
        ctypes.c_void_p,
        ctypes.c_int32,
        ctypes.c_void_p,
        ctypes.c_size_t,
        ctypes.POINTER(ctypes.c_size_t),
    ]
    lib.strata_frame.restype = ctypes.c_int32
    lib.strata_shutdown.argtypes = [ctypes.c_void_p]
    lib.strata_shutdown.restype = None
    return lib
'''


def py_files(m: Model) -> dict[str, str]:
    """All files of the Python backend."""
    return {
        "__init__.py": m.header("#") + '"""Generated layers 0 and 1."""\n',
        "ids.py": py_ids(m),
        "writer.py": py_writer(m),
        "reader.py": py_reader(m),
        "ffi.py": m.header("#") + PY_FFI,
    }


# ---------------------------------------------------------------------------
# Rust backend
# ---------------------------------------------------------------------------

RS_KINDS = {
    "f32": ("f32", "[value.to_bits(), 0, 0, 0]"),
    "i32": ("i32", "[value.cast_unsigned(), 0, 0, 0]"),
    "u32": ("u32", "[value, 0, 0, 0]"),
    "bool": ("bool", "[u32::from(value), 0, 0, 0]"),
    "color": ("[f32; 4]", "value.map(f32::to_bits)"),
    "vec4": ("[f32; 4]", "value.map(f32::to_bits)"),
    "rect": ("[f32; 4]", "value.map(f32::to_bits)"),
    "vec2": ("[f32; 2]", "[value[0].to_bits(), value[1].to_bits(), 0, 0]"),
    "length": ("(f32, u32)", "[value.0.to_bits(), value.1, 0, 0]"),
    "gridline": (
        "(i32, i32, u32)",
        "[value.0.cast_unsigned(), value.1.cast_unsigned(), value.2, 0]",
    ),
}


def rs_ids(m: Model) -> str:
    """Rust layer 0: constants and enum modules."""
    meta = m.meta
    out = [m.header("//"), "//! Layer 0 constants: every ID of the schema (spec 23.1).\n"]
    out.append(f'/// Schema version.\npub const SCHEMA_VERSION: &str = "{m.version}";')
    out.append(
        f"/// FNV-1a hash of the schema text.\npub const SCHEMA_HASH: u64 = 0x{m.hash:016X};"
    )
    out.append(
        f"/// Buffer format version.\npub const FORMAT_VERSION: u16 = {meta['format_version']};"
    )
    out.append(f"/// C ABI version.\npub const ABI_VERSION: u32 = {meta['abi_version']};")
    out.append(
        f'/// Command buffer magic.\npub const COMMAND_MAGIC: [u8; 4] = *b"{meta["command_magic"]}";'
    )
    out.append(
        f'/// Event buffer magic.\npub const EVENT_MAGIC: [u8; 4] = *b"{meta["event_magic"]}";'
    )
    out.append(f"/// Header size in bytes.\npub const HEADER_SIZE: usize = {meta['header_size']};")
    out.append(f"/// Record size in bytes.\npub const RECORD_SIZE: usize = {meta['record_size']};")
    for name, enum in sorted(m.schema.enums.items()):
        mod = "".join(
            ("_" + ch.lower()) if ch.isupper() else ch for ch in ENUM_RENAMES.get(name, name)
        ).lstrip("_")
        out.append(f"\n/// Enum `{name}`{': ' + enum.doc if enum.doc else ''}.")
        out.append(f"pub mod {mod} {{")
        for i, value in enumerate(enum.values):
            out.append(
                f"    /// `{value}`.\n    pub const {value.upper()}: u32 = {m.enum_value(enum, i)};"
            )
        out.append("}")
    for catalog, mod, ty in (
        ("commands", "op", "u16"),
        ("properties", "prop", "u16"),
        ("events", "event_type", "u16"),
        ("diagnostics", "diagnostic", "u32"),
    ):
        out.append(f"\n/// IDs of the {catalog}.\npub mod {mod} {{")
        out.extend(
            f"    /// `{e.name}`.\n    pub const {e.name.upper()}: {ty} = 0x{e.id:04X};"
            for e in m.schema.entries(catalog)
        )
        out.append("}")
    out.append("\n/// Every property: ID, name and schema type (spec 04.1), sorted by ID.")
    out.append("pub const PROPERTIES: &[(u16, &str, &str)] = &[")
    out.extend(
        f'    (0x{e.id:04X}, "{e.name}", "{e.fields["type"]}"),'
        for e in m.schema.entries("properties")
    )
    out.append("];")
    out.append("\n/// Name of an event type.\npub fn event_name(ty: u16) -> Option<&'static str> {")
    out.append("    Some(match ty {")
    out.extend(f'        0x{e.id:04X} => "{e.name}",' for e in m.schema.entries("events"))
    out.append("        _ => return None,\n    })\n}")
    return "\n".join(out) + "\n"


RS_WRITER_HEAD = """//! Layer 1 buffer writer (spec 23.3): one method per command, one setter per property.

use super::ids::{self, op, prop};

/// Encodes a `StringList` (spec 04.4).
pub fn string_list<'a>(items: impl IntoIterator<Item = &'a str>) -> Vec<u8> {
    let items: Vec<&str> = items.into_iter().collect();
    let mut out = Vec::new();
    out.extend(u32::try_from(items.len()).unwrap_or(u32::MAX).to_le_bytes());
    for text in items {
        out.extend(u32::try_from(text.len()).unwrap_or(u32::MAX).to_le_bytes());
        out.extend(text.as_bytes());
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

/// Why a typed `SET_BULK` helper refused its input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulkError {
    /// The property is unknown or has another type than the helper writes.
    WrongType(u16),
    /// `nodes` and `values` differ in length.
    Lengths,
}

fn bulk_check(prop: u16, types: &[&str], nodes: usize, values: usize) -> Result<(), BulkError> {
    let known = ids::PROPERTIES.iter().find(|(id, _, _)| *id == prop);
    if !known.is_some_and(|(_, _, ty)| types.contains(ty)) {
        return Err(BulkError::WrongType(prop));
    }
    if nodes == values { Ok(()) } else { Err(BulkError::Lengths) }
}

/// A command buffer. Reusable: [`Batch::finish`] returns the bytes, [`Batch::clear`] starts
/// over.
#[derive(Clone, Debug, Default)]
pub struct Batch {
    /// Batch ID in the header.
    pub batch_id: u32,
    /// Header flags.
    pub flags: u16,
    records: Vec<u8>,
    data: Vec<u8>,
    count: u32,
}

impl Batch {
    /// An empty batch.
    pub fn new(batch_id: u32, flags: u16) -> Self {
        Self {
            batch_id,
            flags,
            ..Self::default()
        }
    }

    /// Empties the buffer for the next batch.
    pub fn clear(&mut self) {
        self.records.clear();
        self.data.clear();
        self.count = 0;
    }

    /// Appends a raw record.
    pub fn record(&mut self, op: u16, prop: u16, node: u32, a: u32, b: u32, v: [u32; 4]) -> &mut Self {
        self.records.extend(op.to_le_bytes());
        self.records.extend(prop.to_le_bytes());
        for w in [node, a, b, v[0], v[1], v[2], v[3]] {
            self.records.extend(w.to_le_bytes());
        }
        self.count += 1;
        self
    }

    /// Appends bytes to the data area (4-byte aligned) and returns the DataRef.
    pub fn data(&mut self, bytes: &[u8]) -> [u32; 2] {
        let offset = u32::try_from(self.data.len()).unwrap_or(u32::MAX);
        self.data.extend(bytes);
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        [offset, u32::try_from(bytes.len()).unwrap_or(u32::MAX)]
    }

    /// `SET_BULK` (spec 06.2): sets a fixed-size property on many nodes. Each entry is a node
    /// and the four value words of its record.
    pub fn set_bulk_entries(&mut self, prop: u16, entries: &[(u32, [u32; 4])], state: u32) -> &mut Self {
        let mut bytes = Vec::with_capacity(entries.len() * 20);
        for (node, v) in entries {
            for w in [*node, v[0], v[1], v[2], v[3]] {
                bytes.extend(w.to_le_bytes());
            }
        }
        let [offset, len] = self.data(&bytes);
        let count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
        self.record(op::SET_BULK, prop, 0, count, state, [offset, len, 0, 0])
    }

    /// `SET_BULK` for an `f32` property: one value per node.
    ///
    /// # Errors
    ///
    /// [`BulkError`] when the property is not `f32` or the slices differ in length.
    pub fn set_bulk_f32(&mut self, prop: u16, nodes: &[u32], values: &[f32], state: u32) -> Result<&mut Self, BulkError> {
        bulk_check(prop, &["f32"], nodes.len(), values.len())?;
        let entries: Vec<(u32, [u32; 4])> = nodes
            .iter()
            .zip(values)
            .map(|(n, v)| (*n, [v.to_bits(), 0, 0, 0]))
            .collect();
        Ok(self.set_bulk_entries(prop, &entries, state))
    }

    /// `SET_BULK` for a `length` property: one value per node, all in `unit`.
    ///
    /// # Errors
    ///
    /// [`BulkError`] when the property is not `length` or the slices differ in length.
    pub fn set_bulk_length(&mut self, prop: u16, nodes: &[u32], values: &[f32], unit: u32, state: u32) -> Result<&mut Self, BulkError> {
        bulk_check(prop, &["length"], nodes.len(), values.len())?;
        let entries: Vec<(u32, [u32; 4])> = nodes
            .iter()
            .zip(values)
            .map(|(n, v)| (*n, [v.to_bits(), unit, 0, 0]))
            .collect();
        Ok(self.set_bulk_entries(prop, &entries, state))
    }

    /// `SET_BULK` for a `color`, `vec4` or `rect` property: one value per node.
    ///
    /// # Errors
    ///
    /// [`BulkError`] when the property has another type or the slices differ in length.
    pub fn set_bulk_f32x4(&mut self, prop: u16, nodes: &[u32], values: &[[f32; 4]], state: u32) -> Result<&mut Self, BulkError> {
        bulk_check(prop, &["color", "vec4", "rect"], nodes.len(), values.len())?;
        let entries: Vec<(u32, [u32; 4])> = nodes
            .iter()
            .zip(values)
            .map(|(n, v)| (*n, v.map(f32::to_bits)))
            .collect();
        Ok(self.set_bulk_entries(prop, &entries, state))
    }

    /// The complete buffer (spec 03.1).
    pub fn finish(&self) -> Vec<u8> {
        let records = u32::try_from(self.records.len()).unwrap_or(u32::MAX);
        let offset = u32::try_from(ids::HEADER_SIZE).unwrap_or(0) + records;
        let data = u32::try_from(self.data.len()).unwrap_or(u32::MAX);
        let mut out = Vec::with_capacity(ids::HEADER_SIZE + self.records.len() + self.data.len());
        out.extend(ids::COMMAND_MAGIC);
        out.extend(ids::FORMAT_VERSION.to_le_bytes());
        out.extend(self.flags.to_le_bytes());
        for w in [self.count, offset, data, self.batch_id, 0, 0] {
            out.extend(w.to_le_bytes());
        }
        out.extend(&self.records);
        out.extend(&self.data);
        out
    }
"""


RS_VALUE = {
    "f32": "F32(v)",
    "i32": "I32(v)",
    "u32": "U32(v)",
    "bool": "Bool(v)",
    "color": "F32x4(v)",
    "vec4": "F32x4(v)",
    "rect": "F32x4(v)",
    "vec2": "F32x2(v)",
    "length": "Length(v, u)",
    "gridline": "Grid(s, e, n)",
    "string": "Text(v)",
    "data": "Bytes(v)",
}

RS_VALUE_ENUM = """
/// A property value for [`Batch::set_property`], for code that knows properties only at run time
/// (conformance runners, tools).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    /// `f32`.
    F32(f32),
    /// `i32`.
    I32(i32),
    /// `u32`, `enum`, `flags`, `resource` and `node`.
    U32(u32),
    /// `bool`.
    Bool(bool),
    /// `color`, `vec4` and `rect`.
    F32x4([f32; 4]),
    /// `vec2`.
    F32x2([f32; 2]),
    /// `length`: value and `Unit`.
    Length(f32, u32),
    /// `gridline`: start, end, span.
    Grid(i32, i32, u32),
    /// `string`.
    Text(&'a str),
    /// `data:*`, already encoded.
    Bytes(&'a [u8]),
}

/// The value does not have the type of the property, or the property is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrongType(pub u16);
"""


def rs_writer(m: Model) -> str:
    """Rust layer 1: the buffer writer."""
    out = [m.header("//") + RS_WRITER_HEAD]
    for c in m.schema.entries("commands"):
        params = [p for p in ("node", "prop", "a", "b") if p in c.fields]
        sig = "".join(f", {p}: {'u16' if p == 'prop' else 'u32'}" for p in params)
        if "v" in c.fields:
            sig += ", v: [u32; 4]"
        args = ", ".join(
            [f"op::{c.name}"]
            + [p if p in params else "0" for p in ("prop", "node", "a", "b")]
            + ["v" if "v" in c.fields else "[0; 4]"]
        )
        doc = c.fields.get("doc", "").replace("`", "")
        out.append(f"\n    /// `{c.name}`: {doc}")
        out.append(f"    pub fn {c.name.lower()}(&mut self{sig}) -> &mut Self {{")
        out.append(f"        self.record({args})\n    }}")
    for p in m.schema.entries("properties"):
        type_ = p.fields["type"]
        kind = prop_kind(type_)
        doc = p.fields.get("doc", "").replace("`", "")
        out.append(f"\n    /// `{p.name}`: {doc}")
        if kind in ("string", "data"):
            arg = "&str" if kind == "string" else "&[u8]"
            conv = ".as_bytes()" if kind == "string" else ""
            out.append(
                f"    pub fn set_{p.name}(&mut self, node: u32, value: {arg}, state: u32) -> &mut Self {{"
            )
            out.append(f"        let [offset, len] = self.data(value{conv});")
            out.append(
                f"        self.record(op::SET_DATA, prop::{p.name.upper()}, node, 0, state, [offset, len, 0, 0])\n    }}"
            )
            continue
        ty, words = RS_KINDS[kind]
        out.append(
            f"    pub fn set_{p.name}(&mut self, node: u32, value: {ty}, state: u32) -> &mut Self {{"
        )
        out.append(
            f"        self.record(op::SET, prop::{p.name.upper()}, node, 0, state, {words})\n    }}"
        )
    out.append("""
    /// Sets property `id` with a value known at run time.
    ///
    /// # Errors
    ///
    /// [`WrongType`] when the value does not fit the property's type.
    pub fn set_property(&mut self, node: u32, id: u16, value: Value<'_>, state: u32) -> Result<&mut Self, WrongType> {
        Ok(match (id, value) {""")
    for p in m.schema.entries("properties"):
        kind = prop_kind(p.fields["type"])
        pat = RS_VALUE[kind]
        call = {"length": "(v, u)", "gridline": "(s, e, n)"}.get(kind, "v")
        out.append(
            f"            (prop::{p.name.upper()}, Value::{pat}) => self.set_{p.name}(node, {call}, state),"
        )
    out.append("            _ => return Err(WrongType(id)),\n        })\n    }")
    out.append("}")
    out.append(RS_VALUE_ENUM)
    return "\n".join(out) + "\n"


def rs_reader(m: Model) -> str:
    """Rust layer 1: the event reader."""
    data_events = m.data_events()
    always = sorted(k for k, v in data_events.items() if v == "always")
    query_result = next(e.id for e in m.schema.entries("events") if e.name == "QUERY_RESULT")
    arms = " | ".join(f"0x{t:04X}" for t in always)
    queries = " | ".join(str(q) for q in m.data_queries())
    return (
        m.header("//")
        + f"""//! Layer 1 event reader (spec 23.3): events from an event buffer.

use super::ids;

/// The event buffer is malformed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadError(pub &'static str);

/// An event; `data` holds the bytes its DataRef points to, copied from the buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {{
    /// Event type.
    pub ty: u16,
    /// `sub` field.
    pub sub: u16,
    /// Node.
    pub node: u32,
    /// `a` field.
    pub a: u32,
    /// `b` field.
    pub b: u32,
    /// `v` as four words.
    pub v: [u32; 4],
    /// Data area bytes, for events with a DataRef.
    pub data: Option<Vec<u8>>,
}}

impl Event {{
    /// `v` as four f32.
    pub fn v_f32(&self) -> [f32; 4] {{
        self.v.map(f32::from_bits)
    }}

    /// Schema name of the event type.
    pub fn name(&self) -> Option<&'static str> {{
        ids::event_name(self.ty)
    }}
}}

fn has_data(ty: u16, sub: u16) -> bool {{
    matches!(ty, {arms}) || (ty == 0x{query_result:04X} && matches!(sub, {queries}))
}}

fn word(b: &[u8], at: usize) -> u32 {{
    b.get(at..at + 4)
        .map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
}}

/// Decodes an event buffer (spec 03.1, 03.4): the header flags and the events.
///
/// # Errors
///
/// [`ReadError`] for a malformed buffer.
pub fn read_events(buf: &[u8]) -> Result<(u16, Vec<Event>), ReadError> {{
    if buf.len() < ids::HEADER_SIZE {{
        return Err(ReadError("buffer shorter than the header"));
    }}
    if buf[..4] != ids::EVENT_MAGIC {{
        return Err(ReadError("not an event buffer"));
    }}
    if u16::from_le_bytes([buf[4], buf[5]]) != ids::FORMAT_VERSION {{
        return Err(ReadError("unsupported format version"));
    }}
    let flags = u16::from_le_bytes([buf[6], buf[7]]);
    let count = word(buf, 8) as usize;
    let (offset, len) = (word(buf, 12) as usize, word(buf, 16) as usize);
    // spec 03.1: the buffer ends exactly with the data area
    if Some(offset) != count.checked_mul(ids::RECORD_SIZE).and_then(|r| r.checked_add(ids::HEADER_SIZE))
        || offset.checked_add(len) != Some(buf.len())
    {{
        return Err(ReadError("record count and data area do not match the buffer"));
    }}
    let area = &buf[offset..offset + len];
    let mut events = Vec::with_capacity(count);
    for i in 0..count {{
        let at = ids::HEADER_SIZE + ids::RECORD_SIZE * i;
        let ty = u16::from_le_bytes([buf[at], buf[at + 1]]);
        let sub = u16::from_le_bytes([buf[at + 2], buf[at + 3]]);
        let v = [word(buf, at + 16), word(buf, at + 20), word(buf, at + 24), word(buf, at + 28)];
        let data = if has_data(ty, sub) {{
            let (start, size) = (v[2] as usize, v[3] as usize);
            // spec 03.5: with length 0 the offset is ignored
            if size == 0 {{
                Some(Vec::new())
            }} else {{
                let bytes = start
                    .checked_add(size)
                    .and_then(|end| area.get(start..end))
                    .ok_or(ReadError("DataRef outside the data area"))?;
                Some(bytes.to_vec())
            }}
        }} else {{
            None
        }};
        events.push(Event {{
            ty,
            sub,
            node: word(buf, at + 4),
            a: word(buf, at + 8),
            b: word(buf, at + 12),
            v,
            data,
        }});
    }}
    Ok((flags, events))
}}
"""
    )


def rs_files(m: Model) -> dict[str, str]:
    """All files of the Rust backend."""
    mod = m.header("//") + (
        "//! Generated layers 0 and 1 (spec 23.2).\n\n"
        "pub mod ids;\npub mod reader;\npub mod writer;\n"
    )
    return {
        "mod.rs": mod,
        "ids.rs": rs_ids(m),
        "writer.rs": rs_writer(m),
        "reader.rs": rs_reader(m),
    }


BACKENDS = {"python": py_files, "rust": rs_files, "typescript": strata_gen_ts.files}


def generate(lang: str, model: Model) -> dict[str, str]:
    """The files of one backend, by file name."""
    return BACKENDS[lang](model)


def write(out: pathlib.Path, files: dict[str, str]) -> None:
    """Writes generated files into `out`."""
    out.mkdir(parents=True, exist_ok=True)
    for name, text in files.items():
        (out / name).write_text(text, encoding="utf-8", newline="\n")


def check(model: Model) -> list[str]:
    """Files whose content differs from what the generator produces."""
    stale: list[str] = []
    for lang, out in TARGETS.items():
        for name, text in generate(lang, model).items():
            path = out / name
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                stale.append(str(path.relative_to(ROOT)))
    return stale


def main(argv: list[str]) -> int:
    """Command line entry point."""
    parser = argparse.ArgumentParser(
        prog="strata-gen", description=(__doc__ or "strata-gen").splitlines()[0]
    )
    parser.add_argument("command", nargs="?", choices=["generate", "check"], default="generate")
    parser.add_argument("--lang", choices=sorted(BACKENDS))
    parser.add_argument("--out", type=pathlib.Path)
    args = parser.parse_args(argv)
    model = load_model()
    if args.command == "check":
        stale = check(model)
        for path in stale:
            print(f"stale generated file: {path} (run tools/strata_gen.py)")
        return 1 if stale else 0
    langs = [args.lang] if args.lang else sorted(BACKENDS)
    for lang in langs:
        out = args.out if args.out and args.lang else TARGETS[lang]
        write(out, generate(lang, model))
        print(f"generated {lang} into {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
