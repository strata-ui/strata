"""Writes conformance/writer/subformats.bin: the sub-formats of spec 04.4 and 14.7, by hand.

The operations are in subformats.json. This script encodes them by hand with `struct`, taking
only the generated IDs (rule N3) and none of the writer. Nested data goes into the data area
in this order: per entry the parts in field order, then the structure itself; empty texts get
the empty DataRef and write nothing. Run from the repository root:
python conformance/writer/make_subformats.py
"""

import pathlib
import struct
import sys

HERE = pathlib.Path(__file__).parent
sys.path.insert(0, str(HERE.parents[1] / "bindings" / "python"))

from strata._generated import ids  # noqa: E402

P = {name: prop for name, (prop, _) in ids.PROPERTIES.items()}
records: list[bytes] = []
data = bytearray()


def u32(*words: int) -> bytes:
    """Little-endian u32 words."""
    return struct.pack(f"<{len(words)}I", *words)


def f32(*values: float) -> bytes:
    """Little-endian f32 values."""
    return struct.pack(f"<{len(values)}f", *values)


def rec(op: int, prop: int, node: int, a: int, b: int, v: tuple[int, int, int, int]) -> None:
    """Appends a command record (spec 03.3)."""
    records.append(struct.pack("<HHIIIIIII", op, prop, node, a, b, *v))


def ref(raw: bytes) -> tuple[int, int]:
    """Appends bytes to the data area and returns offset and length."""
    offset = len(data)
    data.extend(raw)
    data.extend(b"\0" * (-len(data) % 4))
    return offset, len(raw)


def text_ref(text: bytes) -> bytes:
    """A DataRef to text, the empty DataRef for an empty text."""
    return u32(*ref(text)) if text else u32(0, 0)


def string_list(items: list[str]) -> bytes:
    """StringList (spec 04.4)."""
    out = bytearray(u32(len(items)))
    for text in items:
        raw = text.encode()
        out += u32(len(raw)) + raw
        out += b"\0" * (-len(out) % 4)
    return bytes(out)


def set_data(node: int, prop: str, raw_ref: tuple[int, int]) -> None:
    """SET_DATA with a DataRef."""
    rec(ids.Op.SET_DATA, P[prop], node, 0, 0, (raw_ref[0], raw_ref[1], 0, 0))


def paint(kind: int, opacity: float, body: bytes) -> bytes:
    """One PaintList entry."""
    return u32(kind, 12 + len(body)) + f32(opacity) + body


def stops(*entries: tuple[float, tuple[float, float, float, float]]) -> bytes:
    """Gradient stops."""
    return u32(len(entries)) + b"".join(f32(pos, *rgba) for pos, rgba in entries)


for node, kind in ((1, "WINDOW"), (2, "BOX"), (3, "TEXT"), (4, "PATH"), (5, "CANVAS")):
    rec(ids.Op.CREATE, 0, node, ids.NodeType[kind], 0, (0, 0, 0, 0))
for parent, child in ((1, 2), (2, 3), (2, 4), (2, 5)):
    rec(ids.Op.APPEND, 0, parent, child, 0, (0, 0, 0, 0))

# PaintList: solid, linear, radial, conic, image
paints = [
    paint(0, 1.0, f32(1.0, 0.0, 0.0, 1.0)),
    paint(1, 0.5, f32(90.0) + stops((0.0, (0, 0, 0, 1)), (1.0, (1, 1, 1, 1)))),
    paint(2, 1.0, f32(0.5, 0.5, 0.5, 0.25) + stops((0.0, (0, 0, 1, 1)), (1.0, (0, 1, 0, 0)))),
    paint(3, 1.0, f32(0.25, 0.75, 45.0) + stops((0.5, (1, 1, 0, 1)))),
    paint(4, 1.0, u32(7, ids.ObjectFit.COVER) + f32(0.0, 1.0) + u32(1)),
]
set_data(2, "background", ref(u32(len(paints)) + b"".join(paints)))

# ShadowList: 40 bytes per shadow
shadows = f32(0, 2, 4, 1, 0, 0, 0, 0.5) + u32(0, 0) + f32(1, 1, 0, 0, 1, 1, 1, 1) + u32(1, 0)
set_data(2, "box_shadow", ref(u32(2) + shadows))

# TrackList: kind, value1, unit1, value2, unit2
px, fr = ids.Unit.PX, ids.Unit.FR
tracks = [(0, 1.0, fr, 0.0, px), (1, 100.0, px, 1.0, fr), (2, 0.0, px, 200.0, px)]
tracks.append((3, 50.0, px, 1.0, fr))
set_data(
    2, "grid_template_columns", ref(u32(4) + b"".join(struct.pack("<IfIfI", *t) for t in tracks))
)

# KeyChordList: "s" with primary and shift, Enter (0x110000) with alt
mods = ids.Modifiers.PRIMARY | ids.Modifiers.SHIFT
set_data(2, "shortcut", ref(u32(2, ord("s"), mods, 0x110000, ids.Modifiers.ALT)))

# ClipboardData: per item the MIME type, then the content, then the list
items = [
    (ids.ClipboardFormat.TEXT, b"", b"Hi"),
    (ids.ClipboardFormat.CUSTOM, b"a/b", b"xyz"),
    (ids.ClipboardFormat.FILE_LIST, b"", string_list(["C:/a.txt", "b"])),
]
entries = b"".join(u32(fmt) + text_ref(mime) + text_ref(raw) for fmt, mime, raw in items)
set_data(2, "drag_data", ref(u32(len(items)) + entries))

# FormatList
formats = u32(ids.ClipboardFormat.TEXT) + text_ref(b"")
formats += u32(ids.ClipboardFormat.CUSTOM) + text_ref(b"image/x-strata")
set_data(2, "drop_target", ref(u32(2) + formats))

# FontFeatures
set_data(3, "font_features", ref(u32(2) + b"tnum" + u32(1) + b"liga" + u32(0)))

# RichText: the text, then the DataRef values of the spans in order, then the structure
text = text_ref("Grüße, Strata".encode())
span1 = u32(0, 5, 2, 0)
span1 += struct.pack("<HH", P["font_weight"], 0) + f32(700.0) + bytes(12)
span1 += struct.pack("<HH", P["color"], 0) + f32(1, 0, 0, 1)
link = struct.pack("<HH", P["span_link"], 1) + text_ref(b"https://strata.dev") + bytes(8)
family = struct.pack("<HH", P["font_family"], 1) + u32(*ref(string_list(["Inter", "serif"])))
span2 = u32(7, 13, 2, 0) + link + family + bytes(8)
set_data(3, "rich_text", ref(text + u32(2) + span1 + span2))

# DashArray
set_data(4, "stroke_dash", ref(u32(3) + f32(1.5, 4.0, 2.0, 1.0)))

# DrawList (spec 14.7): FILL_PAINT writes its PaintList, TEXT its text and then its family
draw = u32(1) + u32(2) + f32(0, 0) + u32(3) + f32(10, 0) + u32(4) + f32(10, 10, 0, 10)
draw += u32(7) + u32(11) + f32(1, 0, 0, 1) + u32(ids.FillRule.EVENODD)
draw += u32(1) + u32(8) + f32(1, 2, 3, 4) + u32(10) + f32(5, 5, 2, 1)
green = ref(u32(1) + paint(0, 1.0, f32(0, 1, 0, 1)))
draw += u32(12) + u32(*green) + u32(ids.FillRule.NONZERO)
draw += u32(13) + f32(0, 0, 0, 1, 2) + u32(ids.StrokeCap.ROUND, ids.StrokeJoin.BEVEL) + f32(4)
draw += u32(14) + u32(16) + f32(1, 0, 0, 1, 5, 5) + u32(20) + f32(0.5)
hi = text_ref(b"Hi")
inter = ref(string_list(["Inter"]))
draw += u32(19) + hi + f32(2, 12, 12, 0, 0, 0, 1) + u32(700) + u32(*inter)
draw += u32(15)
set_data(5, "draw_list", ref(draw))

# SurfaceHandle: kind, input mode, two u64 handles
surface = u32(ids.SurfaceKind.WIN32_HWND, 0) + struct.pack("<QQ", 4660, 0)
set_data(1, "host_surface", ref(surface))

head = struct.pack(
    "<4sHHIIIIII", b"STRA", 1, 0, len(records), 32 + 32 * len(records), len(data), 3, 0, 0
)
(HERE / "subformats.bin").write_bytes(head + b"".join(records) + bytes(data))
