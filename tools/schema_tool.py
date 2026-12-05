#!/usr/bin/env python3
"""Strata schema tool.

Validates ``schema/strata.schema.toml`` and generates the catalog tables in the
spec chapters. Generated regions sit between

    <!-- GENERATED:<name> -->
    ...
    <!-- /GENERATED:<name> -->

Usage:
    python3 tools/schema_tool.py check     # validate only
    python3 tools/schema_tool.py render    # validate and rewrite the tables
    python3 tools/schema_tool.py verify    # fail if the tables are out of date (CI)

Requires Python 3.11 or newer (tomllib) and nothing else.
"""

from __future__ import annotations

import pathlib
import re
import sys
import tomllib
from dataclasses import dataclass
from typing import TYPE_CHECKING, cast

if TYPE_CHECKING:
    from collections.abc import Callable

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCHEMA = ROOT / "schema" / "strata.schema.toml"
SPEC = ROOT / "spec"

U16_MAX = 0xFFFF
MAX_FLAGS = 32

SIMPLE_TYPES = frozenset(
    {
        "f32",
        "i32",
        "u32",
        "bool",
        "color",
        "length",
        "vec2",
        "vec4",
        "rect",
        "string",
        "resource",
        "node",
        "gridline",
    },
)
DATA_TYPES = frozenset(
    {
        "PaintList",
        "ShadowList",
        "TrackList",
        "StringList",
        "KeyChordList",
        "RichText",
        "DrawList",
        "ClipboardData",
        "FormatList",
        "SurfaceHandle",
        "FontFeatures",
        "DashArray",
    },
)
# Types that can never be animated.
NOT_ANIMATABLE = frozenset({"string", "resource", "node", "bool"})

# Property ID ranges per group.
RANGES: dict[str, tuple[int, int]] = {
    "Layout": (0x0001, 0x00FF),
    "Appearance": (0x0100, 0x01FF),
    "Transform": (0x0200, 0x027F),
    "Text": (0x0280, 0x02FF),
    "Interaction": (0x0300, 0x037F),
    "Semantics": (0x0380, 0x03FF),
    "Image": (0x0400, 0x040F),
    "Path": (0x0410, 0x041F),
    "Canvas": (0x0420, 0x047F),
    "Input": (0x0480, 0x04FF),
    "Scroll": (0x0500, 0x057F),
    "Window": (0x0580, 0x05FF),
    "Overlay": (0x0600, 0x067F),
    "Menu": (0x0680, 0x06BF),
    "Tray": (0x06C0, 0x06DF),
    "Application": (0x06E0, 0x06FF),
}

CATALOGS = ("node_types", "commands", "properties", "events", "queries", "diagnostics")

# spec 25.3: `deprecated = "since 1.4: use X instead"`; the note after the colon is optional.
DEPRECATED = re.compile(r"since (\d+\.\d+(?:\.\d+)?)(?:: (\S.*))?")
# The note reaches Rust, TypeScript and Python string literals and a Python docstring;
# these characters would need per-target escaping, so the schema may not use them.
UNSAFE_NOTE = re.compile(r'[\x00-\x1f\x7f\\]|"""')


class SchemaError(Exception):
    """The schema file has an unexpected structure."""


# ---------------------------------------------------------------------------
# Typed access to the parsed TOML
# ---------------------------------------------------------------------------


def _as_table(value: object, where: str) -> dict[str, object]:
    if not isinstance(value, dict):
        msg = f"{where}: expected a table"
        raise SchemaError(msg)
    return cast("dict[str, object]", value)


def _as_list(value: object, where: str) -> list[object]:
    if not isinstance(value, list):
        msg = f"{where}: expected an array"
        raise SchemaError(msg)
    return cast("list[object]", value)


def _str(table: dict[str, object], key: str, where: str, default: str | None = None) -> str:
    value = table.get(key, default)
    if not isinstance(value, str):
        msg = f"{where}: '{key}' must be a string"
        raise SchemaError(msg)
    return value


def _int(table: dict[str, object], key: str, where: str, default: int | None = None) -> int:
    value = table.get(key, default)
    if not isinstance(value, int) or isinstance(value, bool):
        msg = f"{where}: '{key}' must be an integer"
        raise SchemaError(msg)
    return value


def _bool(table: dict[str, object], key: str, where: str) -> bool:
    value = table.get(key, False)
    if not isinstance(value, bool):
        msg = f"{where}: '{key}' must be a boolean"
        raise SchemaError(msg)
    return value


def _str_list(value: object, where: str) -> tuple[str, ...]:
    items = _as_list(value, where)
    result: list[str] = []
    for item in items:
        if not isinstance(item, str):
            msg = f"{where}: expected strings only"
            raise SchemaError(msg)
        result.append(item)
    return tuple(result)


# ---------------------------------------------------------------------------
# Schema model
# ---------------------------------------------------------------------------


@dataclass(frozen=True, slots=True)
class Enum:
    """An enum or flag enum."""

    name: str
    values: tuple[str, ...]
    start: int
    flags: bool
    doc: str


@dataclass(frozen=True, slots=True)
class Entry:
    """One catalog entry. `fields` keeps all string-valued columns by name."""

    id: int
    name: str
    fields: dict[str, str]
    flags: frozenset[str]


@dataclass(frozen=True, slots=True)
class Schema:
    """The parsed schema."""

    dynamic_property_start: int
    node_groups: dict[str, tuple[str, ...]]
    enums: dict[str, Enum]
    catalogs: dict[str, tuple[Entry, ...]]

    def entries(self, catalog: str) -> tuple[Entry, ...]:
        """Return the entries of a catalog."""
        return self.catalogs[catalog]


def _parse_entry(raw: object, where: str) -> Entry:
    table = _as_table(raw, where)
    fields: dict[str, str] = {}
    flags: set[str] = set()
    for key, value in table.items():
        if isinstance(value, bool):
            if value:
                flags.add(key)
        elif isinstance(value, str):
            fields[key] = value
        elif key != "id":
            msg = f"{where}: unexpected value for '{key}'"
            raise SchemaError(msg)
    return Entry(
        id=_int(table, "id", where),
        name=_str(table, "name", where),
        fields=fields,
        flags=frozenset(flags),
    )


def load(path: pathlib.Path = SCHEMA) -> Schema:
    """Load and parse the schema file."""
    with path.open("rb") as handle:
        data = cast("dict[str, object]", tomllib.load(handle))
    meta = _as_table(data.get("meta"), "meta")
    dynamic = _as_list(meta.get("dynamic_property_range"), "meta.dynamic_property_range")
    groups_table = _as_table(data.get("node_groups"), "node_groups")
    groups = {name: _str_list(value, f"node_groups.{name}") for name, value in groups_table.items()}
    enums: dict[str, Enum] = {}
    for name, raw in _as_table(data.get("enums"), "enums").items():
        table = _as_table(raw, f"enums.{name}")
        enums[name] = Enum(
            name=name,
            values=_str_list(table.get("values"), f"enums.{name}.values"),
            start=_int(table, "start", f"enums.{name}", default=0),
            flags=_bool(table, "flags", f"enums.{name}"),
            doc=_str(table, "doc", f"enums.{name}", default=""),
        )
    catalogs: dict[str, tuple[Entry, ...]] = {}
    for catalog in CATALOGS:
        raw_entries = _as_list(_as_table(data.get(catalog), catalog).get("entries"), catalog)
        catalogs[catalog] = tuple(
            _parse_entry(raw, f"{catalog}[{index}]") for index, raw in enumerate(raw_entries)
        )
    start = dynamic[0]
    if not isinstance(start, int):
        msg = "meta.dynamic_property_range must contain integers"
        raise SchemaError(msg)
    return Schema(dynamic_property_start=start, node_groups=groups, enums=enums, catalogs=catalogs)


def deprecation(entry: Entry) -> tuple[str, str] | None:
    """The version and note of a deprecated entry (spec 25.3), or None."""
    text = entry.fields.get("deprecated")
    if text is None:
        return None
    match = DEPRECATED.fullmatch(text)
    if match is None or UNSAFE_NOTE.search(match.group(2) or ""):
        return None
    return match.group(1), match.group(2) or ""


def deprecation_text(entry: Entry) -> str:
    """`Deprecated since 1.4: use X instead.` for a deprecated entry, else an empty string."""
    found = deprecation(entry)
    if found is None:
        return ""
    since, note = found
    text = f"Deprecated since {since}" + (f": {note}" if note else "")
    return text if text[-1] in ".?!" else text + "."


# ---------------------------------------------------------------------------
# Validation
# ---------------------------------------------------------------------------


def _check_unique(schema: Schema, errors: list[str]) -> None:
    for catalog in CATALOGS:
        ids: set[int] = set()
        names: set[str] = set()
        for entry in schema.entries(catalog):
            if entry.id in ids:
                errors.append(f"{catalog}: duplicate ID {entry.id:#06x} ({entry.name})")
            if entry.name in names:
                errors.append(f"{catalog}: duplicate name {entry.name}")
            ids.add(entry.id)
            names.add(entry.name)


def _check_enum_matches(schema: Schema, enum_name: str, catalog: str, errors: list[str]) -> None:
    enum = schema.enums[enum_name]
    for entry in schema.entries(catalog):
        if entry.name not in enum.values:
            errors.append(f"{enum_name}: missing value {entry.name}")
            continue
        value = enum.values.index(entry.name) + enum.start
        if value != entry.id:
            errors.append(f"{enum_name} {entry.name}: enum value {value} != ID {entry.id}")


def _check_property_type(schema: Schema, prop: Entry, errors: list[str]) -> None:
    kind_and_ref = prop.fields["type"]
    name = prop.name
    if ":" not in kind_and_ref:
        if kind_and_ref not in SIMPLE_TYPES:
            errors.append(f"property {name}: unknown type {kind_and_ref}")
        return
    kind, ref = kind_and_ref.split(":", 1)
    if kind == "data":
        if ref not in DATA_TYPES:
            errors.append(f"property {name}: unknown data type {ref}")
        return
    if kind not in {"enum", "flags"}:
        errors.append(f"property {name}: unknown type kind {kind}")
        return
    enum = schema.enums.get(ref)
    if enum is None:
        errors.append(f"property {name}: unknown enum {ref}")
    elif kind == "flags" and not enum.flags:
        errors.append(f"property {name}: {ref} is not a flag enum")
    elif kind == "enum" and enum.flags:
        errors.append(f"property {name}: {ref} is a flag enum, the type must be flags:")
    elif kind == "enum" and prop.fields["default"] not in enum.values:
        errors.append(f"property {name}: default {prop.fields['default']} is not in {ref}")


def _check_properties(schema: Schema, errors: list[str]) -> None:
    node_names = {entry.name for entry in schema.entries("node_types")}
    for prop in schema.entries("properties"):
        _check_property_type(schema, prop, errors)
        nodes = prop.fields["nodes"]
        if nodes not in schema.node_groups and nodes not in node_names:
            errors.append(f"property {prop.name}: unknown node reference {nodes}")
        group = prop.fields["group"]
        id_range = RANGES.get(group)
        if id_range is None:
            errors.append(f"property {prop.name}: unknown group {group}")
        elif not id_range[0] <= prop.id <= id_range[1]:
            errors.append(f"property {prop.name}: ID {prop.id:#06x} outside the range of {group}")
        prop_type = prop.fields["type"]
        if "anim" in prop.flags and (
            prop_type in NOT_ANIMATABLE or prop_type.split(":", 1)[0] in {"data", "enum", "flags"}
        ):
            errors.append(f"property {prop.name}: type {prop_type} cannot be animatable")
        if prop.id >= schema.dynamic_property_start:
            errors.append(f"property {prop.name}: ID inside the dynamic range")


def check(schema: Schema) -> list[str]:
    """Validate the schema and return a list of error messages."""
    errors: list[str] = []
    _check_unique(schema, errors)
    node_names = {entry.name for entry in schema.entries("node_types")}
    for group, members in schema.node_groups.items():
        errors.extend(
            f"node_groups.{group}: unknown node type {member}"
            for member in members
            if member not in node_names
        )
    for enum in schema.enums.values():
        if len(enum.values) != len(set(enum.values)):
            errors.append(f"enum {enum.name}: duplicate values")
        if enum.flags and len(enum.values) > MAX_FLAGS:
            errors.append(f"enum {enum.name}: more than {MAX_FLAGS} flags")
    _check_enum_matches(schema, "NodeType", "node_types", errors)
    _check_enum_matches(schema, "QueryKind", "queries", errors)
    _check_properties(schema, errors)
    for catalog in ("commands", "events"):
        errors.extend(
            f"{catalog} {entry.name}: ID does not fit into u16"
            for entry in schema.entries(catalog)
            if not 0 <= entry.id <= U16_MAX
        )
    for catalog in CATALOGS:
        errors.extend(
            f"{catalog} {entry.name}: deprecated must read 'since X.Y' or 'since X.Y: note'"
            " (the note without control characters, backslashes or triple quotes)"
            for entry in schema.entries(catalog)
            if ("deprecated" in entry.fields and deprecation(entry) is None)
            or "deprecated" in entry.flags
        )
    return errors


# ---------------------------------------------------------------------------
# Rendering
# ---------------------------------------------------------------------------


def _escape(text: str) -> str:
    return text.replace("|", "\\|").replace("\n", " ")


def _hex(number: int) -> str:
    return f"0x{number:04X}"


def _table(header: list[str], rows: list[list[str]]) -> str:
    lines = [
        "| " + " | ".join(header) + " |",
        "| " + " | ".join("---" for _ in header) + " |",
    ]
    lines.extend("| " + " | ".join(_escape(cell) for cell in row) + " |" for row in rows)
    return "\n".join(lines)


def _marked(text: str, entry: Entry) -> str:
    """`text` followed by the entry's deprecation in bold (spec 25.3), if it has one."""
    marker = deprecation_text(entry)
    return f"{text} **{marker}**" if marker else text


def _doc(entry: Entry) -> str:
    """The description column: the schema `doc` plus the deprecation."""
    return _marked(entry.fields["doc"], entry)


def _by_group(entries: tuple[Entry, ...]) -> dict[str, list[Entry]]:
    groups: dict[str, list[Entry]] = {}
    for entry in entries:
        groups.setdefault(entry.fields["group"], []).append(entry)
    return groups


def render_node_types(schema: Schema) -> str:
    """Render the node type table and the node groups."""
    rows = [
        [str(e.id), f"`{e.name}`", e.fields["children"], _doc(e)]
        for e in schema.entries("node_types")
    ]
    groups = "\n".join(
        f"- `{name}`: " + ", ".join(f"`{member}`" for member in members)
        for name, members in schema.node_groups.items()
    )
    return (
        _table(["Value", "Type", "Children", "Description"], rows)
        + "\n\nNode groups (used in the column “Nodes” of the property catalog):\n\n"
        + groups
    )


def render_commands(schema: Schema) -> str:
    """Render the command catalog, one table per group."""
    columns = ("node", "prop", "a", "b", "v")
    parts: list[str] = []
    for group, commands in _by_group(schema.entries("commands")).items():
        rows = [
            [
                _hex(c.id),
                f"`{c.name}`",
                *(c.fields.get(col, "") for col in columns),
                _doc(c),
            ]
            for c in commands
        ]
        header = ["Opcode", "Name", *columns, "Effect"]
        parts.append(f"#### {group}\n\n" + _table(header, rows))
    return "\n\n".join(parts)


def render_properties(schema: Schema) -> str:
    """Render the property catalog, one table per group."""
    parts: list[str] = []
    for group, props in _by_group(schema.entries("properties")).items():
        low, high = RANGES[group]
        rows: list[list[str]] = []
        for p in props:
            marks = " ".join(
                mark for flag, mark in (("anim", "A"), ("inherit", "I")) if flag in p.flags
            )
            rows.append(
                [
                    _hex(p.id),
                    f"`{p.name}`",
                    f"`{p.fields['type']}`",
                    f"`{p.fields['default']}`",
                    f"`{p.fields['nodes']}`",
                    marks,
                    _doc(p),
                ],
            )
        header = ["ID", "Name", "Type", "Default", "Nodes", "A/I", "Description"]
        parts.append(f"#### {group} ({_hex(low)} to {_hex(high)})\n\n" + _table(header, rows))
    return "Legend: A = animatable, I = inherited.\n\n" + "\n\n".join(parts)


def render_events(schema: Schema) -> str:
    """Render the event catalog, one table per group."""
    columns = ("sub", "node", "a", "b", "v", "data")
    parts: list[str] = []
    for group, events in _by_group(schema.entries("events")).items():
        rows = [
            [
                _hex(e.id),
                f"`{e.name}`",
                *(e.fields.get(col, "") for col in columns),
                _doc(e),
            ]
            for e in events
        ]
        header = ["Type", "Name", *columns, "Meaning"]
        parts.append(f"#### {group}\n\n" + _table(header, rows))
    return "\n\n".join(parts)


def render_queries(schema: Schema) -> str:
    """Render the query kinds."""
    rows = [
        [
            str(q.id),
            f"`{q.name}`",
            q.fields["node"],
            q.fields["args"],
            _marked(q.fields["result"], q),
            "yes" if "layout" in q.flags else "no",
        ]
        for q in schema.entries("queries")
    ]
    return _table(["Value", "QueryKind", "node", "Arguments (v)", "Result", "After layout"], rows)


def render_enums(schema: Schema) -> str:
    """Render all enums and flag enums with their numeric values."""
    parts: list[str] = []
    for name in sorted(schema.enums):
        enum = schema.enums[name]
        if enum.flags:
            values = ", ".join(f"`{v}` = {1 << i:#x}" for i, v in enumerate(enum.values))
            kind = "flags (u32 bit mask)"
        else:
            values = ", ".join(f"`{v}` = {i + enum.start}" for i, v in enumerate(enum.values))
            kind = "enum (u32)"
        doc = f" {enum.doc}" if enum.doc else ""
        parts.append(f"- **{name}**, {kind}:{doc} {values}")
    return "\n".join(parts)


def render_diagnostics(schema: Schema) -> str:
    """Render the diagnostic codes."""
    rows = [
        [str(d.id), f"`{d.name}`", d.fields["severity"], _doc(d)]
        for d in schema.entries("diagnostics")
    ]
    return _table(["Code", "Name", "Severity", "Meaning"], rows)


RENDERERS: dict[str, Callable[[Schema], str]] = {
    "node_types": render_node_types,
    "commands": render_commands,
    "properties": render_properties,
    "events": render_events,
    "queries": render_queries,
    "enums": render_enums,
    "diagnostics": render_diagnostics,
}

BLOCK = re.compile(r"(<!-- GENERATED:(\w+) -->\n)(.*?)(<!-- /GENERATED:\2 -->)", re.DOTALL)


def render_files(schema: Schema, *, write: bool) -> list[str]:
    """Regenerate all GENERATED blocks; return the names of files that changed."""
    stale: list[str] = []
    for path in sorted(SPEC.glob("*.md")):
        text = path.read_text(encoding="utf-8")

        def replace(match: re.Match[str], path: pathlib.Path = path) -> str:
            name = match.group(2)
            renderer = RENDERERS.get(name)
            if renderer is None:
                msg = f"{path.name}: unknown generated block {name}"
                raise SchemaError(msg)
            return match.group(1) + "\n" + renderer(schema) + "\n\n" + match.group(4)

        new = BLOCK.sub(replace, text)
        if new != text:
            stale.append(path.name)
            if write:
                path.write_text(new, encoding="utf-8")
    return stale


def main(argv: list[str]) -> int:
    """Run the command given on the command line; return the exit code."""
    command = argv[1] if len(argv) > 1 else "check"
    if command not in {"check", "render", "verify"}:
        print(f"unknown command {command}; use check, render or verify")
        return 2
    schema = load()
    errors = check(schema)
    if errors:
        print("Schema errors:")
        for error in errors:
            print("  -", error)
        return 1
    counts = ", ".join(f"{name}={len(schema.entries(name))}" for name in CATALOGS)
    print(f"Schema OK: {counts}, enums={len(schema.enums)}")
    if command == "render":
        changed = render_files(schema, write=True)
        print("Updated:", ", ".join(changed) if changed else "nothing")
    elif command == "verify":
        stale = render_files(schema, write=False)
        if stale:
            print("Generated tables are out of date in:", ", ".join(stale))
            return 1
        print("Generated tables are up to date.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
