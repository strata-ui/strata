"""TypeScript backend of strata-gen (spec 23.2, 23.6): layers 0 and 1 for `@strata-ui/core`.

Imported by tools/strata_gen.py; kept apart so each backend stays reviewable. The output uses
`DataView` and typed arrays and allocates nothing per setter call (codestyle-typescript.md).
"""

from __future__ import annotations

import keyword
import re
from typing import TYPE_CHECKING

import strata_gen as gen
import strata_gen_ts_layer1 as layer1

if TYPE_CHECKING:
    from strata_gen import Model

_IDENT = re.compile(r"^[A-Za-z_$][A-Za-z0-9_$]*$")


def pascal(name: str) -> str:
    """`row_reverse` or `SET_DATA` as `RowReverse` or `SetData` (spec 23.5)."""
    return "".join(part[:1].upper() + part[1:] for part in name.lower().split("_") if part)


def camel(name: str) -> str:
    """`font_size` as `fontSize` (spec 23.5)."""
    p = pascal(name)
    return p[:1].lower() + p[1:]


def key(name: str) -> str:
    """An object key, quoted when it is no identifier."""
    return name if _IDENT.match(name) and not keyword.iskeyword(name) else f'"{name}"'


def _safe(text: str) -> str:
    """Text that cannot end a comment."""
    return text.replace("*/", "* /")


def _deprecated_tag(entry: gen.schema_tool.Entry, indent: str) -> list[str]:
    """The `@deprecated` line of an entry the schema marks deprecated (spec 25.3)."""
    note = gen.deprecated(entry)
    return [] if note is None else [f"{indent}@deprecated {_safe(note)}"]


class NameClashError(ValueError):
    """Two schema names map to one TypeScript name; renaming one of them needs an RFC."""


def unique(names: list[str], what: str, reserved: frozenset[str] = frozenset()) -> None:
    """Fails generation when generated names collide with each other or with `reserved`."""
    seen: set[str] = set()
    for name in names:
        if name in seen or name in reserved:
            msg = f"{what}: the TypeScript name {name} is taken twice"
            raise NameClashError(msg)
        seen.add(name)


# names the handwritten parts of the writer and the package already use
WRITER_RESERVED = frozenset(
    {"record", "data", "finish", "clear", "count", "head", "setBulkF32", "setBulkF32x4"}
    | {"commands"}
    | {"setBulkLength", "setBulkRaw", "batchId", "flags", "constructor"}
)
PACKAGE_RESERVED = frozenset(
    {"Batch", "BulkError", "Event", "EventName", "ReadError", "MessageKind", "Message"}
    | {"Queries", "Deframer", "FramingError", "HelloConfig", "Vec4", "Vec2", "GridLine"}
    | {"Op", "Prop", "EventType", "Diagnostic", "PROPERTIES", "EventRecord", "UnknownEvent"}
    | {"IdAllocator", "Diagnostics", "DiagnosticError", "DiagnosticsOptions", "Logger"}
    | {"VersionError", "checkSchemaVersion"}
)


def doc(text: str, indent: str = "") -> str:
    """A one-paragraph TSDoc comment."""
    text = gen.sentence(text.replace("*/", "* /")) or "Generated."
    return f"{indent}/** {text} */"


# kind: (parameter type, statements writing `value` at `at`)
TS_KINDS = {
    "f32": ("number", ["v.setFloat32(at, value, true);"]),
    "i32": ("number", ["v.setInt32(at, value, true);"]),
    "u32": ("number", ["v.setUint32(at, value >>> 0, true);"]),
    "bool": ("boolean", ["v.setUint32(at, value ? 1 : 0, true);"]),
    "color": (
        "Vec4",
        [f"v.setFloat32(at + {4 * i}, value[{i}], true);" for i in range(4)],
    ),
    "vec4": ("Vec4", [f"v.setFloat32(at + {4 * i}, value[{i}], true);" for i in range(4)]),
    "rect": ("Vec4", [f"v.setFloat32(at + {4 * i}, value[{i}], true);" for i in range(4)]),
    "vec2": (
        "Vec2",
        ["v.setFloat32(at, value[0], true);", "v.setFloat32(at + 4, value[1], true);"],
    ),
    "length": (
        "number",
        ["v.setFloat32(at, value, true);", "v.setUint32(at + 4, unit >>> 0, true);"],
    ),
    "gridline": (
        "GridLine",
        [
            "v.setInt32(at, value[0], true);",
            "v.setInt32(at + 4, value[1], true);",
            "v.setUint32(at + 8, value[2] >>> 0, true);",
        ],
    ),
}


def ts_ids(m: Model) -> str:
    """Layer 0: constants, enums as `as const` objects with a type of their values."""
    meta = m.meta
    out = [m.header("//"), "/** Layer 0 constants: every ID of the schema (spec 23.1). */\n"]
    out.append(f'/** Schema version. */\nexport const SCHEMA_VERSION = "{m.version}";')
    out.append(
        f"/** FNV-1a hash of the schema text. */\nexport const SCHEMA_HASH = 0x{m.hash:016x}n;"
    )
    out.append(
        f"/** Buffer format version. */\nexport const FORMAT_VERSION = {meta['format_version']};"
    )
    out.append(f"/** C ABI version. */\nexport const ABI_VERSION = {meta['abi_version']};")
    out.append(
        f'/** Command buffer magic. */\nexport const COMMAND_MAGIC = "{meta["command_magic"]}";'
    )
    out.append(f'/** Event buffer magic. */\nexport const EVENT_MAGIC = "{meta["event_magic"]}";')
    out.append(f"/** Header size in bytes. */\nexport const HEADER_SIZE = {meta['header_size']};")
    out.append(f"/** Record size in bytes. */\nexport const RECORD_SIZE = {meta['record_size']};")
    out.append(
        f"/** The app node. */\nexport const APP_NODE_ID = 0x{int(str(meta['app_node_id'])):08x};"
    )
    first, last = gen.app_id_range(m)
    out.append(
        f"/** The first node ID of the app range. */\nexport const APP_ID_FIRST = 0x{first:08x};"
    )
    out.append(
        f"/** The last node ID of the app range. */\nexport const APP_ID_LAST = 0x{last:08x};"
    )
    unique([gen.ENUM_RENAMES.get(n, n) for n in m.schema.enums], "enums", PACKAGE_RESERVED)
    for name, enum in sorted(m.schema.enums.items()):
        ts_name = gen.ENUM_RENAMES.get(name, name)
        unique([pascal(v) for v in enum.values], f"enum {name}")
        out.append("\n" + doc(enum.doc or f"`{name}` from the schema"))
        out.append(f"export const {ts_name} = {{")
        for i, value in enumerate(enum.values):
            out.append(f"  {key(pascal(value))}: {m.enum_value(enum, i)},")
        out.append("} as const;")
        out.append(doc(f"A value of `{name}`"))
        out.append(f"export type {ts_name} = (typeof {ts_name})[keyof typeof {ts_name}];")
    for catalog, ts_name, naming in (
        ("commands", "Op", pascal),
        ("properties", "Prop", camel),
        ("events", "EventType", pascal),
        ("diagnostics", "Diagnostic", pascal),
    ):
        unique(
            [naming(e.name) for e in m.schema.entries(catalog)],
            catalog,
            frozenset({"Unknown"}) if catalog == "events" else frozenset(),
        )
        out.append(f"\n/** IDs of the {catalog}. */")
        out.append(f"export const {ts_name} = {{")
        for e in m.schema.entries(catalog):
            out.extend(f"  /** {tag} */" for tag in _deprecated_tag(e, ""))
            out.append(f"  {key(naming(e.name))}: 0x{e.id:04x},")
        out.append("} as const;")
    out.append("\n/** Every property by ID: name and schema type (spec 04.1). */")
    out.append(
        "export const PROPERTIES: ReadonlyMap<number, readonly [string, string]> = new Map(["
    )
    out.extend(
        f'  [0x{e.id:04x}, ["{e.name}", "{e.fields["type"]}"]],'
        for e in m.schema.entries("properties")
    )
    out.append("]);")
    return "\n".join(out) + "\n"


TS_WRITER_HEAD = """
/** Layer 1 buffer writer (spec 23.3): one method per command, one setter per property. */

import { encodeUtf8 } from "../utf8.js";
import { FORMAT_VERSION, HEADER_SIZE, PROPERTIES, RECORD_SIZE, Unit } from "./ids.js";

const SET = 0x{set:04x};
const SET_DATA = 0x{set_data:04x};
const SET_BULK = 0x{set_bulk:04x};
const MAGIC = encodeUtf8("STRA");
const NO_V: Vec4 = [0, 0, 0, 0];
const F32_VIEW = new DataView(new ArrayBuffer(4));

/** Four numbers: a color (RGBA, 0..1), a vec4 or a rect. */
export type Vec4 = readonly [number, number, number, number];
/** Two numbers. */
export type Vec2 = readonly [number, number];
/** A grid line: start, end, span. */
export type GridLine = readonly [number, number, number];

/**
 * A value word of a command: an integer in u32 or i32 range. Floats go in through
 * {@link f32Word}; anything else would be cut silently, so it is an error.
 * @param value - The word.
 * @returns The word as u32.
 * @throws {RangeError} For a non-integer or a value outside both ranges.
 */
function word(value: number): number {
  if (!Number.isInteger(value) || value < -0x80000000 || value > 0xffffffff) {
    throw new RangeError(`${String(value)} is no u32 or i32 word; use f32Word for floats`);
  }
  return value >>> 0;
}

/**
 * The bits of an f32, for command values that carry floats (`SCROLL_TO`, `HOST_RESIZE`, …).
 * @param value - The float.
 * @returns The word.
 */
export function f32Word(value: number): number {
  F32_VIEW.setFloat32(0, value, true);
  return F32_VIEW.getUint32(0, true);
}

/** A typed `SET_BULK` helper got a property of another type or arrays of unequal length. */
export class BulkError extends Error {
  /**
   * @param message - What is wrong.
   */
  constructor(message: string) {
    super(message);
    this.name = "BulkError";
  }
}

/**
 * Encodes a StringList (spec 04.4).
 *
 * @param items - The strings.
 * @returns The encoded list.
 */
export function stringList(items: readonly string[]): Uint8Array {
  const parts = items.map((item) => encodeUtf8(item));
  const size = parts.reduce((sum, p) => sum + 4 + Math.ceil(p.length / 4) * 4, 4);
  const out = new Uint8Array(size);
  const view = new DataView(out.buffer);
  view.setUint32(0, parts.length, true);
  let at = 4;
  for (const part of parts) {
    view.setUint32(at, part.length, true);
    out.set(part, at + 4);
    at += 4 + Math.ceil(part.length / 4) * 4;
  }
  return out;
}

/** A command buffer. Reusable: {@link Batch.finish} returns the bytes, {@link Batch.clear} starts over. */
export class Batch {
  /** Batch ID in the header. */
  batchId: number;
  /** Header flags. */
  flags: number;
  private records = new Uint8Array(4096);
  private view = new DataView(this.records.buffer);
  private used = 0;
  private area = new Uint8Array(256);
  private areaUsed = 0;

  /**
   * @param batchId - Batch ID in the header.
   * @param flags - Header flags.
   */
  constructor(batchId = 0, flags = 0) {
    this.batchId = batchId;
    this.flags = flags;
  }

  /**
   * The number of records.
   *
   * @returns The count.
   */
  get count(): number {
    return this.used / RECORD_SIZE;
  }

  /**
   * Opcode and property of every record so far, for diagnostics (spec 24.2).
   *
   * @returns One pair per record.
   */
  commands(): (readonly [number, number])[] {
    const out: (readonly [number, number])[] = [];
    for (let at = 0; at < this.used; at += RECORD_SIZE) {
      out.push([this.view.getUint16(at, true), this.view.getUint16(at + 2, true)]);
    }
    return out;
  }

  /** Empties the buffer for the next batch. */
  clear(): void {
    this.used = 0;
    this.areaUsed = 0;
  }

  /**
   * Starts a record and returns the offset of its value field.
   *
   * @param op - Opcode.
   * @param prop - Property ID or 0.
   * @param node - Node.
   * @param a - Argument A.
   * @param b - Argument B.
   * @returns The offset of `v` in the record buffer.
   */
  private head(op: number, prop: number, node: number, a: number, b: number): number {
    if (this.used + RECORD_SIZE > this.records.length) {
      const grown = new Uint8Array(this.records.length * 2);
      grown.set(this.records.subarray(0, this.used));
      this.records = grown;
      this.view = new DataView(grown.buffer);
    }
    const at = this.used;
    const v = this.view;
    v.setUint16(at, op, true);
    v.setUint16(at + 2, prop, true);
    v.setUint32(at + 4, node >>> 0, true);
    v.setUint32(at + 8, a >>> 0, true);
    v.setUint32(at + 12, b >>> 0, true);
    v.setBigUint64(at + 16, 0n, true);
    v.setBigUint64(at + 24, 0n, true);
    this.used += RECORD_SIZE;
    return at + 16;
  }

  /**
   * Appends a raw record.
   *
   * @param op - Opcode.
   * @param prop - Property ID or 0.
   * @param node - Node.
   * @param a - Argument A.
   * @param b - Argument B.
   * @param value - The value field as four words.
   * @returns The batch.
   */
  record(op: number, prop = 0, node = 0, a = 0, b = 0, value: Vec4 = NO_V): this {
    // checked before the record starts, so a refused value leaves no half record behind
    const v0 = word(value[0]);
    const v1 = word(value[1]);
    const v2 = word(value[2]);
    const v3 = word(value[3]);
    const at = this.head(op, prop, node, a, b);
    this.view.setUint32(at, v0, true);
    this.view.setUint32(at + 4, v1, true);
    this.view.setUint32(at + 8, v2, true);
    this.view.setUint32(at + 12, v3, true);
    return this;
  }

  /**
   * Appends bytes (or UTF-8 text) to the data area, 4-byte aligned.
   *
   * @param bytes - The content.
   * @returns The DataRef: offset and length.
   */
  data(bytes: Uint8Array | string): [number, number] {
    const raw = typeof bytes === "string" ? encodeUtf8(bytes) : bytes;
    const offset = this.areaUsed;
    const end = offset + Math.ceil(raw.length / 4) * 4;
    if (end > this.area.length) {
      const grown = new Uint8Array(Math.max(end, this.area.length * 2));
      grown.set(this.area.subarray(0, this.areaUsed));
      this.area = grown;
    }
    this.area.set(raw, offset);
    this.area.fill(0, offset + raw.length, end);
    this.areaUsed = end;
    return [offset, raw.length];
  }

  /**
   * The finished buffer: header, records, data area (spec 03.1).
   *
   * @returns A copy that stays valid after {@link Batch.clear}.
   */
  finish(): Uint8Array {
    const out = new Uint8Array(HEADER_SIZE + this.used + this.areaUsed);
    const view = new DataView(out.buffer);
    out.set(MAGIC, 0);
    view.setUint16(4, FORMAT_VERSION, true);
    view.setUint16(6, this.flags, true);
    view.setUint32(8, this.count, true);
    view.setUint32(12, HEADER_SIZE + this.used, true);
    view.setUint32(16, this.areaUsed, true);
    view.setUint32(20, this.batchId >>> 0, true);
    out.set(this.records.subarray(0, this.used), HEADER_SIZE);
    out.set(this.area.subarray(0, this.areaUsed), HEADER_SIZE + this.used);
    return out;
  }

  /**
   * `SET_BULK` for an `f32` property: one value per node (spec 06.2).
   *
   * @param prop - The property.
   * @param nodes - The nodes.
   * @param values - One value per node.
   * @param state - The state variant (0: base).
   * @returns The batch.
   * @throws {BulkError} For another property type or unequal lengths.
   */
  setBulkF32(prop: number, nodes: Uint32Array, values: Float32Array, state = 0): this {
    if (PROPERTIES.get(prop)?.[1] !== "f32") {
      throw new BulkError(`property 0x${prop.toString(16)} is not f32`);
    }
    if (nodes.length !== values.length) {
      throw new BulkError("every node needs one value");
    }
    const entries = new Uint8Array(nodes.length * 20);
    const view = new DataView(entries.buffer);
    for (let i = 0; i < nodes.length; i++) {
      view.setUint32(i * 20, nodes[i] ?? 0, true);
      view.setFloat32(i * 20 + 4, values[i] ?? 0, true);
    }
    return this.setBulkRaw(prop, nodes.length, entries, state);
  }

  /**
   * `SET_BULK` for a `color`, `vec4` or `rect` property: four values per node.
   *
   * @param prop - The property.
   * @param nodes - The nodes.
   * @param values - Four values per node, one node after the other.
   * @param state - The state variant (0: base).
   * @returns The batch.
   * @throws {BulkError} For another property type or unequal lengths.
   */
  setBulkF32x4(prop: number, nodes: Uint32Array, values: Float32Array, state = 0): this {
    const type = PROPERTIES.get(prop)?.[1];
    if (type !== "color" && type !== "vec4" && type !== "rect") {
      throw new BulkError(`property 0x${prop.toString(16)} is not color, vec4 or rect`);
    }
    if (nodes.length * 4 !== values.length) {
      throw new BulkError("every node needs four values");
    }
    const entries = new Uint8Array(nodes.length * 20);
    const view = new DataView(entries.buffer);
    for (let i = 0; i < nodes.length; i++) {
      view.setUint32(i * 20, nodes[i] ?? 0, true);
      for (let k = 0; k < 4; k++) {
        view.setFloat32(i * 20 + 4 + 4 * k, values[4 * i + k] ?? 0, true);
      }
    }
    return this.setBulkRaw(prop, nodes.length, entries, state);
  }

  /**
   * `SET_BULK` for a `length` property: one value per node, all in `unit`.
   *
   * @param prop - The property.
   * @param nodes - The nodes.
   * @param values - One value per node.
   * @param unit - The unit (`Unit`).
   * @param state - The state variant (0: base).
   * @returns The batch.
   * @throws {BulkError} For another property type or unequal lengths.
   */
  setBulkLength(
    prop: number,
    nodes: Uint32Array,
    values: Float32Array,
    unit: number = Unit.Px,
    state = 0,
  ): this {
    if (PROPERTIES.get(prop)?.[1] !== "length") {
      throw new BulkError(`property 0x${prop.toString(16)} is not a length`);
    }
    if (nodes.length !== values.length) {
      throw new BulkError("every node needs one value");
    }
    const entries = new Uint8Array(nodes.length * 20);
    const view = new DataView(entries.buffer);
    for (let i = 0; i < nodes.length; i++) {
      view.setUint32(i * 20, nodes[i] ?? 0, true);
      view.setFloat32(i * 20 + 4, values[i] ?? 0, true);
      view.setUint32(i * 20 + 8, unit >>> 0, true);
    }
    return this.setBulkRaw(prop, nodes.length, entries, state);
  }

  /**
   * `SET_BULK` with ready BulkEntries (spec 04.4).
   *
   * @param prop - The property.
   * @param count - The number of entries.
   * @param entries - Node and four value words per entry.
   * @param state - The state variant (0: base).
   * @returns The batch.
   */
  setBulkRaw(prop: number, count: number, entries: Uint8Array, state = 0): this {
    const [offset, length] = this.data(entries);
    return this.record(SET_BULK, prop, 0, count, state, [offset, length, 0, 0]);
  }
"""


def ts_writer(m: Model) -> str:
    """Layer 1: the buffer writer."""
    ops = {c.name: c.id for c in m.schema.entries("commands")}
    head = (
        TS_WRITER_HEAD.replace("{set:04x}", f"{ops['SET']:04x}")
        .replace("{set_data:04x}", f"{ops['SET_DATA']:04x}")
        .replace("{set_bulk:04x}", f"{ops['SET_BULK']:04x}")
    )
    out = [m.header("//") + head]
    unique(
        [camel(c.name) for c in m.schema.entries("commands")]
        + ["set" + pascal(p.name) for p in m.schema.entries("properties")],
        "writer methods",
        WRITER_RESERVED,
    )
    for c in m.schema.entries("commands"):
        params = [p for p in ("node", "prop", "a", "b") if p in c.fields]
        sig = ", ".join(f"{p} = 0" for p in params)
        tags = [f"   * @param {p} - {_safe(c.fields[p])}." for p in params]
        if "v" in c.fields:
            sig += (", " if sig else "") + "value: Vec4 = NO_V"
            tags.append(
                f"   * @param value - {_safe(c.fields['v'])} (integer words; floats through "
                "`f32Word`)."
            )
        args = ", ".join(p if p in params else "0" for p in ("prop", "node", "a", "b"))
        value = "value" if "v" in c.fields else "NO_V"
        out.append("\n  /**")
        out.append(f"   * `{c.name}`: {_safe(gen.sentence(c.fields.get('doc', '')))}")
        out.append("   *")
        out.extend(tags)
        out.append("   * @returns The batch.")
        out.extend(_deprecated_tag(c, "   * "))
        out.append("   */")
        out.append(f"  {camel(c.name)}({sig}): this {{")
        out.append(f"    return this.record(0x{c.id:04x}, {args}, {value});")
        out.append("  }")
    for p in m.schema.entries("properties"):
        type_ = p.fields["type"]
        kind = gen.prop_kind(type_)
        name = "set" + pascal(p.name)
        text = gen.sentence(p.fields.get("doc", "")).replace("*/", "* /")
        out.append("\n  /**")
        out.append(f"   * `{p.name}`: {text}")
        out.append("   *")
        out.append("   * @param node - The node.")
        if kind in ("string", "data"):
            hint = "string | Uint8Array" if kind == "string" else "Uint8Array"
            if type_ == "data:StringList":
                hint = "readonly string[] | Uint8Array"
            out.append("   * @param value - The value.")
            out.append("   * @param state - The state variant (0: base).")
            out.append("   * @returns The batch.")
            out.extend(_deprecated_tag(p, "   * "))
            out.append("   */")
            out.append(f"  {name}(node: number, value: {hint}, state = 0): this {{")
            conv = "value instanceof Uint8Array ? value : stringList(value)"
            arg = conv if type_ == "data:StringList" else "value"
            out.append(f"    const [offset, length] = this.data({arg});")
            out.append(
                f"    return this.record(SET_DATA, 0x{p.id:04x}, node, 0, state, [offset, length, 0, 0]);"
            )
            out.append("  }")
            continue
        hint, writes = TS_KINDS[kind]
        unit = ", unit: number = Unit.Px" if kind == "length" else ""
        out.append("   * @param value - The value.")
        if kind == "length":
            out.append("   * @param unit - The unit (`Unit`).")
        out.append("   * @param state - The state variant (0: base).")
        out.append("   * @returns The batch.")
        out.extend(_deprecated_tag(p, "   * "))
        out.append("   */")
        out.append(f"  {name}(node: number, value: {hint}{unit}, state = 0): this {{")
        out.append(f"    const at = this.head(SET, 0x{p.id:04x}, node, 0, state);")
        out.append("    const v = this.view;")
        out.extend(f"    {w}" for w in writes)
        out.append("    return this;")
        out.append("  }")
    out.append("}")
    return "\n".join(out) + "\n"


TS_READER = """
/** Layer 1 event reader (spec 23.3): events as a discriminated union on `type` (spec 23.5). */

import { decodeUtf8 } from "../utf8.js";
import { EVENT_MAGIC, FORMAT_VERSION, HEADER_SIZE, RECORD_SIZE } from "./ids.js";

const DATA_ALWAYS: ReadonlySet<number> = new Set([{always}]);
const DATA_QUERIES: ReadonlySet<number> = new Set([{queries}]);
const QUERY_RESULT = 0x{query_result:04x};
const F32_VIEW = new DataView(new ArrayBuffer(4));

/** The name of an event type (spec 23.5: `TextChanged`). */
export type EventName =
{names};

/** The raw fields every event has; `data` holds a copy of the bytes its DataRef points to. */
export interface EventRecord {
  /** The event type's number. */
  readonly code: number;
  /** The `sub` field. */
  readonly sub: number;
  /** The node. */
  readonly node: number;
  /** Field `a`. */
  readonly a: number;
  /** Field `b`. */
  readonly b: number;
  /** `v` as four words. */
  readonly v: readonly [number, number, number, number];
  /** Data area bytes, for events with a DataRef. */
  readonly data: Uint8Array | undefined;
}

/** The event buffer is malformed. */
export class ReadError extends Error {
  /**
   * @param message - What is wrong.
   */
  constructor(message: string) {
    super(message);
    this.name = "ReadError";
  }
}

/**
 * A word as f32.
 *
 * @param word - The word.
 * @returns The float.
 */
function f32(word: number): number {
  F32_VIEW.setUint32(0, word, true);
  return F32_VIEW.getFloat32(0, true);
}

/**
 * Decodes a StringList (spec 04.4).
 *
 * @param data - The bytes, or undefined for none.
 * @returns The strings.
 * @throws {ReadError} For a malformed list.
 */
function strings(data: Uint8Array | undefined): readonly string[] {
  if (data === undefined || data.length === 0) {
    return [];
  }
  if (data.length < 4) {
    throw new ReadError("malformed StringList");
  }
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const count = view.getUint32(0, true);
  const out: string[] = [];
  let at = 4;
  for (let i = 0; i < count; i++) {
    if (at + 4 > data.length) {
      throw new ReadError("malformed StringList");
    }
    const size = view.getUint32(at, true);
    if (at + 4 + size > data.length) {
      throw new ReadError("StringList entry outside its data");
    }
    out.push(decodeUtf8(data.subarray(at + 4, at + 4 + size)));
    at += 4 + size + ((4 - (size % 4)) % 4);
  }
  return out;
}

/**
 * `v` of an event as four f32.
 *
 * @param event - The event.
 * @returns The four floats.
 */
export function vF32(event: EventRecord): [number, number, number, number] {
  const view = new DataView(new ArrayBuffer(16));
  event.v.forEach((word, i) => {
    view.setUint32(4 * i, word, true);
  });
  return [view.getFloat32(0, true), view.getFloat32(4, true), view.getFloat32(8, true), view.getFloat32(12, true)];
}

/**
 * The UTF-8 text of an event's data.
 *
 * @param event - The event.
 * @returns The text, empty without data.
 */
export function dataText(event: EventRecord): string {
  return event.data === undefined ? "" : decodeUtf8(event.data);
}

/**
 * Decodes an event buffer (spec 03.1, 03.4).
 *
 * @param buffer - The bytes of one event buffer.
 * @returns The header flags and the events.
 * @throws {ReadError} For a malformed buffer.
 */
export function readEvents(buffer: Uint8Array): { flags: number; events: Event[] } {
  if (buffer.length < HEADER_SIZE) {
    throw new ReadError("buffer shorter than the header");
  }
  const view = new DataView(buffer.buffer, buffer.byteOffset, buffer.byteLength);
  if (decodeUtf8(buffer.subarray(0, 4)) !== EVENT_MAGIC) {
    throw new ReadError("not an event buffer");
  }
  const version = view.getUint16(4, true);
  if (version !== FORMAT_VERSION) {
    throw new ReadError(`format version ${String(version)}, expected ${String(FORMAT_VERSION)}`);
  }
  const flags = view.getUint16(6, true);
  const count = view.getUint32(8, true);
  const offset = view.getUint32(12, true);
  const length = view.getUint32(16, true);
  // spec 03.1: the buffer ends exactly with the data area
  if (offset !== HEADER_SIZE + RECORD_SIZE * count || offset + length !== buffer.length) {
    throw new ReadError("record count and data area do not match the buffer");
  }
  const area = buffer.subarray(offset, offset + length);
  const events: Event[] = [];
  for (let i = 0; i < count; i++) {
    const at = HEADER_SIZE + RECORD_SIZE * i;
    const code = view.getUint16(at, true);
    const sub = view.getUint16(at + 2, true);
    const v: [number, number, number, number] = [
      view.getUint32(at + 16, true),
      view.getUint32(at + 20, true),
      view.getUint32(at + 24, true),
      view.getUint32(at + 28, true),
    ];
    let data: Uint8Array | undefined;
    if (DATA_ALWAYS.has(code) || (code === QUERY_RESULT && DATA_QUERIES.has(sub))) {
      const [, , start, size] = v;
      // spec 03.5: with length 0 the offset is ignored
      if (size > 0 && start + size > area.length) {
        throw new ReadError(`event ${String(i)}: DataRef outside the data area`);
      }
      data = size > 0 ? area.slice(start, start + size) : new Uint8Array(0);
    }
    events.push(
      typed({
        code,
      sub,
        node: view.getUint32(at + 4, true),
        a: view.getUint32(at + 8, true),
        b: view.getUint32(at + 12, true),
        v,
        data,
      }),
    );
  }
  return { flags, events };
}
"""


def ts_reader(m: Model) -> str:
    """Layer 1: the event reader."""
    events = m.schema.entries("events")
    data_events = m.data_events()
    always = sorted(k for k, v in data_events.items() if v == "always")
    query_result = next(e.id for e in events if e.name == "QUERY_RESULT")
    text = (
        TS_READER.replace("{always}", ", ".join(f"0x{t:04x}" for t in always))
        .replace("{queries}", ", ".join(str(q) for q in m.data_queries()))
        .replace("{query_result:04x}", f"{query_result:04x}")
        .replace("{names}", "\n".join(f'  | "{pascal(e.name)}"' for e in events) + "")
    )
    text = text.replace(
        "\n/** The event buffer is malformed. */",
        layer1.ts_events(m.schema) + "\n/** The event buffer is malformed. */",
        1,
    )
    text = text.replace("export type EventName =\n  | ", "export type EventName =\n  | ", 1)
    return m.header("//") + text.replace(
        f'  | "{pascal(events[-1].name)}"\n', f'  | "{pascal(events[-1].name)}";\n', 1
    )


def files(m: Model) -> dict[str, str]:
    """All files of the TypeScript backend."""
    index = m.header("//") + (
        "/** Generated layers 0 and 1 (spec 23.2). */\n\n"
        'export * from "./allocator.js";\nexport * from "./diagnostics.js";\n'
        'export * from "./ids.js";\nexport * from "./queries.js";\nexport * from "./reader.js";\n'
        'export * from "./version.js";\nexport * from "./writer.js";\n'
    )
    out = {
        "index.ts": index,
        "ids.ts": ts_ids(m),
        "writer.ts": ts_writer(m),
        "reader.ts": ts_reader(m),
        **layer1.files(m.header("//")),
    }
    # TSDoc style of eslint.config.js: no blank line between the description and the tags
    return {name: _TAG_GAP.sub(r"\n\1", text) for name, text in out.items()}


_TAG_GAP = re.compile(r"\n[ ]*\*\n([ ]*\* @)")
