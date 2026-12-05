"""Named event fields for strata-gen (spec 23.3, 23.5): shared by the Python and TS backends.

The schema describes each field of an event in words (`a = "pointer ID"`, `v = "f32[0..1]
local, f32[2..3] window"`). This module turns those descriptions into named, typed fields with
one deterministic rule; `NAMES` covers the descriptions the rule cannot name well. A
description it cannot read stays reachable through the raw fields (`a`, `v`, `data`).
It also holds `sentence`, which every backend uses for docs; as a leaf module it keeps the
backends free of import cycles.
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    import schema_tool

# (event, field) -> name, for descriptions the rule below names badly. Field is `sub`, `a`,
# `b`, `data` or `v<i>` (the part of `v` starting at word i).
NAMES = {
    ("BATCH_APPLIED", "b"): "errors",
    ("CURSOR_CHANGED", "b"): "cursor_image",
    ("FRAME", "v0"): "frame_time_ms",
    ("RESOURCE_READY", "v0"): "natural_size",
    ("PINCH", "v0"): "scale",
    ("BACK", "v1"): "edge",
    ("DIALOG_RESULT", "v0"): "button",
    ("DIALOG_RESULT", "data"): "paths",
    ("OPEN_URLS", "data"): "urls",
    ("CONTEXT_MENU", "a"): "source",
    ("KEY_DOWN", "sub"): "repeat",
    ("FOCUS", "sub"): "focus_visible",
    ("WINDOW_FOCUS_CHANGED", "a"): "active",
    ("WINDOW_OCCLUSION_CHANGED", "a"): "visible",
    ("ANIMATION_END", "b"): "cancelled",
    ("NOTIFICATION_ACTIVATED", "a"): "action",
    ("ACTIVATE", "b"): "detail",
    ("A11Y_ACTION", "a"): "action",
    ("VISIBLE_RANGE", "a"): "first",
    ("VISIBLE_RANGE", "b"): "last",
}

# `sub` of the pointer events packs two values: (PointerType << 8) | MouseButton
_POINTER_SUB = "(PointerType << 8) | MouseButton"
_POINTER_TYPE_SUB = "(PointerType << 8)"
_WORDS = re.compile(r"^(f32|u32|i32)\[(\d)(?:\.\.(\d))?\]\s+(.*)$")
_CUT = (" (", " since ", " in ", " 0..1", " or ", " for ")
# names the generated classes already use for the raw fields and helpers
RESERVED = frozenset({"type", "code", "sub", "node", "a", "b", "v", "data", "name", "v_f32"})


@dataclass(frozen=True)
class Field:
    """A named event field.

    `kind` is `int` (a word of `source`), `float` (an f32 of `v`), `floats` (`count` f32 of
    `v`), `bits` (`(source >> shift) & mask`), `u64` (`a` low, `b` high), `text` (the data as
    UTF-8) or `strings` (the data as a StringList).
    """

    name: str
    source: str
    kind: str
    doc: str
    index: int = 0
    count: int = 1
    shift: int = 0
    mask: int = 0xFFFFFFFF


def sentence(text: str) -> str:
    """A schema `doc` as a docstring sentence: trimmed, ending with punctuation."""
    text = text.strip()
    return text if not text or text[-1] in ".?!" else text + "."


def snake(text: str) -> str:
    """`QueryStatus` as `query_status`, `pointer ID` as `pointer_id`."""
    if re.fullmatch(r"[A-Z][A-Za-z0-9]*", text):
        return re.sub(r"(?<!^)(?=[A-Z])", "_", text).lower()
    return re.sub(r"[^a-z0-9]+", "_", text.lower()).strip("_")


def _slug(text: str) -> str | None:
    """A name for a described value, or None when the words carry no plain name."""
    for cut in _CUT:
        text = text.split(cut, maxsplit=1)[0]
    text = text.strip()
    if not text or any(ch in text for ch in "=|<>0123456789"):
        return None
    return snake(text)


def _word_field(event: str, source: str, text: str) -> list[Field]:
    """Fields of `sub`, `a` or `b`."""
    if text == _POINTER_SUB:
        return [
            Field("pointer_type", source, "bits", "PointerType", shift=8, mask=0xFF),
            Field("button", source, "bits", "MouseButton", shift=0, mask=0xFF),
        ]
    if text == _POINTER_TYPE_SUB:
        return [Field("pointer_type", source, "bits", "PointerType", shift=8, mask=0xFF)]
    name = NAMES.get((event, source)) or _slug(text)
    return [] if name is None else [Field(name, source, "int", text)]


def _v_fields(event: str, text: str) -> list[Field]:
    """Fields of `v`: `f32[0..1] local, f32[2..3] window` or `rect in ...`."""
    if text.startswith("rect"):
        return [Field("rect", "v", "floats", text, count=4)]
    out: list[Field] = []
    # split only where a new typed part starts: words may contain ", " themselves
    for part in re.split(r", (?=(?:f32|u32|i32)\[)", text):
        found = _WORDS.match(part)
        if found is None:
            return []
        ty, first, last, words = found.groups()
        start = int(first)
        count = int(last) - start + 1 if last else 1
        if "DataRef" in words:
            # the reader copies what the DataRef points to into `data`
            out.append(Field(snake(words.split("DataRef to ")[-1]), "data", "text", part))
            continue
        name = NAMES.get((event, f"v{start}")) or _slug(words)
        if name is None:
            return []
        if ty == "f32":
            kind = "float" if count == 1 else "floats"
        elif count == 1:
            kind = "int"
        else:
            return []
        out.append(Field(name, "v", kind, part, index=start, count=count))
    return out


def _data_field(event: str, text: str) -> list[Field]:
    """The field of the data area: UTF-8 text or a StringList; other formats stay bytes."""
    if text.startswith("UTF-8"):
        return [Field(NAMES.get((event, "data"), "text"), "data", "text", text)]
    if text.startswith("StringList"):
        return [Field(NAMES.get((event, "data"), "strings"), "data", "strings", text)]
    return []


def fields(entry: schema_tool.Entry) -> list[Field]:
    """The named fields of one event, in record order."""
    out: list[Field] = []
    f = entry.fields
    if "sub" in f:
        out += _word_field(entry.name, "sub", f["sub"])
    if f.get("a", "").startswith("timestamp") and f.get("b", "").startswith("timestamp"):
        out.append(Field("timestamp_us", "a", "u64", "timestamp in µs"))
    else:
        for source in ("a", "b"):
            if source in f:
                out += _word_field(entry.name, source, f[source])
    if "v" in f:
        out += _v_fields(entry.name, f["v"])
    if "data" in f:
        out += _data_field(entry.name, f["data"])
    names = [field.name for field in out]
    clash = {n for n in names if names.count(n) > 1 or n in RESERVED}
    if clash:
        msg = f"event {entry.name}: field names {sorted(clash)} are taken; add them to NAMES"
        raise ValueError(msg)
    return out
