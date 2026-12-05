"""Python template of strata-gen: the sub-format encoders of spec 04.4 and 14.7 (layer 1).

The layouts of the sub-formats are defined in the spec, not in the schema; this template
encodes them with the generated IDs (rule N3) and nothing else. Imported by
tools/strata_gen_py.py.
"""

from __future__ import annotations

# data:* property type -> (parameter type of the typed setter, encoder function)
SETTER_FORMATS = {
    "data:StringList": ("Iterable[str]", "write_string_list"),
    "data:PaintList": ("Iterable[formats.Paint]", "write_paint_list"),
    "data:ShadowList": ("Iterable[formats.Shadow]", "write_shadow_list"),
    "data:TrackList": ("Iterable[formats.Track]", "write_track_list"),
    "data:KeyChordList": ("Iterable[tuple[int, int]]", "write_key_chord_list"),
    "data:FontFeatures": ("Mapping[str, int]", "write_font_features"),
    "data:DashArray": ("formats.Dashes", "write_dash_array"),
    "data:RichText": ("formats.RichText", "write_rich_text"),
    "data:ClipboardData": ("Iterable[formats.ClipboardItem]", "write_clipboard_data"),
    "data:FormatList": ("Iterable[int | tuple[int, str]]", "write_format_list"),
    "data:SurfaceHandle": ("formats.SurfaceHandle", "write_surface_handle"),
    "data:DrawList": ("formats.DrawList", "write_draw_list"),
}

FORMATS = r'''
"""Layer 1 sub-format encoders (spec 04.4, 14.7): values for the data area.

Self-contained formats have an encoder returning bytes (`paint_list`). Formats with nested
DataRefs (spec 04.4: offsets relative to the data area) are written into a batch: their
encoder takes the batch (`area`), writes the nested parts first and returns the DataRef of
the structure. Every `write_*` function takes the typed value and returns its DataRef; the
typed setters of `Batch` call them, so `set_background(node, [Solid(RED)])` needs no manual
data area handling.
"""

from __future__ import annotations

import struct
from dataclasses import dataclass
from typing import TYPE_CHECKING, Protocol, cast

from strata._generated import ids

if TYPE_CHECKING:
    from collections.abc import Iterable, Mapping, Sequence

DataRef = tuple[int, int]
Color = tuple[float, float, float, float]
Vec2 = tuple[float, float]

_U32 = struct.Struct("<I")
_TYPES = dict(ids.PROPERTIES.values())
_NAMES = {name: (prop, type_) for name, (prop, type_) in ids.PROPERTIES.items()}


class DataArea(Protocol):
    """Where nested data goes: a `Batch`."""

    def data(self, raw: bytes | bytearray | memoryview | str) -> tuple[int, int]:
        """Appends bytes to the data area and returns the DataRef."""
        ...


class FormatError(ValueError):
    """A value does not fit its sub-format."""


def ref_v(ref: DataRef) -> tuple[int, int, int, int]:
    """The `v` of a command whose value is one DataRef (`NOTIFY`, `ANIMATE`, ...)."""
    return (ref[0], ref[1], 0, 0)


def _u32s(*words: int) -> bytes:
    return struct.pack(f"<{len(words)}I", *words)


def _f32s(*values: float) -> bytes:
    return struct.pack(f"<{len(values)}f", *values)


def _color(color: Sequence[float]) -> bytes:
    if len(color) != 4:  # noqa: PLR2004 - RGBA
        msg = "a color has four components (RGBA, 0..1)"
        raise FormatError(msg)
    return _f32s(*color)


def _text_ref(area: DataArea, text: str | bytes) -> bytes:
    """The 8 bytes of a DataRef to `text`; an empty text is the empty DataRef."""
    raw = text.encode() if isinstance(text, str) else text
    return _u32s(*area.data(raw)) if raw else _u32s(0, 0)


def string_list(items: Iterable[str]) -> bytes:
    """StringList (spec 04.4)."""
    parts = list(items)
    out = bytearray(_U32.pack(len(parts)))
    for text in parts:
        raw = text.encode()
        out += _U32.pack(len(raw)) + raw
        out += b"\x00" * (-len(out) % 4)
    return bytes(out)


def write_string_list(area: DataArea, value: Iterable[str]) -> DataRef:
    """Writes a StringList."""
    return area.data(string_list(value))


def fixed_value(type_: str, value: object) -> bytes:
    """The 16 value bytes of a fixed-size value of schema type `type_`, as with `SET` (04.1).

    `length` takes a number (px) or `(number, unit)`, `bool` a bool, `color`, `vec4`,
    `rect`, `vec2` and `gridline` sequences, every integer type an int.
    """
    base = type_.split(":", maxsplit=1)[0]
    if base == "f32" and isinstance(value, (int, float)):
        return _f32s(float(value)) + bytes(12)
    if base == "bool" and isinstance(value, bool):
        return _u32s(int(value), 0, 0, 0)
    if base == "i32" and isinstance(value, int):
        return struct.pack("<iIII", value, 0, 0, 0)
    if base in ("u32", "enum", "flags", "resource", "node") and isinstance(value, int):
        return _u32s(value & 0xFFFFFFFF, 0, 0, 0)
    if base == "length" and isinstance(value, (int, float)):
        return struct.pack("<fIII", float(value), ids.Unit.PX, 0, 0)
    items = _items(value)
    if items is not None:
        if base == "length" and len(items) == 2 and isinstance(items[1], int):  # noqa: PLR2004
            return struct.pack("<fIII", _number(items[0]), items[1], 0, 0)
        if base in ("color", "vec4", "rect") and len(items) == 4:  # noqa: PLR2004
            return _f32s(*(_number(x) for x in items))
        if base == "vec2" and len(items) == 2:  # noqa: PLR2004
            return _f32s(*(_number(x) for x in items)) + bytes(8)
        if base == "gridline" and len(items) == 3:  # noqa: PLR2004
            return struct.pack("<iiII", _int(items[0]), _int(items[1]), _int(items[2]), 0)
    msg = f"{value!r} is no value of type {type_}"
    raise FormatError(msg)


def _items(value: object) -> list[object] | None:
    """`value` as a list when it is a list or a tuple."""
    if isinstance(value, (list, tuple)):
        return list(cast("list[object] | tuple[object, ...]", value))
    return None


def _number(value: object) -> float:
    if isinstance(value, (int, float)):
        return float(value)
    msg = f"{value!r} is no number"
    raise FormatError(msg)


def _int(value: object) -> int:
    if isinstance(value, int):
        return value
    msg = f"{value!r} is no integer"
    raise FormatError(msg)


# --- PaintList, for background


@dataclass(frozen=True, slots=True)
class Stop:
    """A gradient stop: position 0..1 and color."""

    position: float
    color: Color


@dataclass(frozen=True, slots=True)
class Solid:
    """A solid fill."""

    color: Color
    opacity: float = 1.0


@dataclass(frozen=True, slots=True)
class Linear:
    """A linear gradient; the angle as in CSS (0 = to the top, 90 = to the right)."""

    angle: float
    stops: Sequence[Stop]
    opacity: float = 1.0


@dataclass(frozen=True, slots=True)
class Radial:
    """A radial gradient; center and radii as fractions of the box."""

    center: Vec2
    radius: Vec2
    stops: Sequence[Stop]
    opacity: float = 1.0


@dataclass(frozen=True, slots=True)
class Conic:
    """A conic gradient around `center` (fractions of the box)."""

    center: Vec2
    start_angle: float
    stops: Sequence[Stop]
    opacity: float = 1.0


@dataclass(frozen=True, slots=True)
class ImagePaint:
    """An image resource as a fill."""

    resource: int
    object_fit: int = ids.ObjectFit.FILL
    position: Vec2 = (0.5, 0.5)
    repeat: bool = False
    opacity: float = 1.0


Paint = Solid | Linear | Radial | Conic | ImagePaint


def _stops(stops: Sequence[Stop]) -> bytes:
    positions = [s.position for s in stops]
    if positions != sorted(positions):
        msg = "gradient stops must be sorted by position (spec 04.4)"
        raise FormatError(msg)
    return _U32.pack(len(stops)) + b"".join(_f32s(s.position) + _color(s.color) for s in stops)


def _paint(paint: Paint) -> bytes:
    if isinstance(paint, Solid):
        kind, body = 0, _color(paint.color)
    elif isinstance(paint, Linear):
        kind, body = 1, _f32s(paint.angle) + _stops(paint.stops)
    elif isinstance(paint, Radial):
        kind, body = 2, _f32s(*paint.center, *paint.radius) + _stops(paint.stops)
    elif isinstance(paint, Conic):
        kind, body = 3, _f32s(*paint.center, paint.start_angle) + _stops(paint.stops)
    else:
        kind = 4
        body = _u32s(paint.resource, paint.object_fit) + _f32s(*paint.position)
        body += _U32.pack(int(paint.repeat))
    return _u32s(kind, 12 + len(body)) + _f32s(paint.opacity) + body


def paint_list(paints: Iterable[Paint]) -> bytes:
    """PaintList (spec 04.4): fills painted bottom to top."""
    entries = [_paint(p) for p in paints]
    return _U32.pack(len(entries)) + b"".join(entries)


def write_paint_list(area: DataArea, value: Iterable[Paint]) -> DataRef:
    """Writes a PaintList."""
    return area.data(paint_list(value))


# --- ShadowList, for box_shadow


@dataclass(frozen=True, slots=True)
class Shadow:
    """A box shadow; the first of a list is on top."""

    offset: Vec2
    blur: float
    spread: float
    color: Color
    inset: bool = False


def shadow_list(shadows: Iterable[Shadow]) -> bytes:
    """ShadowList (spec 04.4)."""
    items = list(shadows)
    out = bytearray(_U32.pack(len(items)))
    for s in items:
        out += _f32s(*s.offset, s.blur, s.spread) + _color(s.color) + _u32s(int(s.inset), 0)
    return bytes(out)


def write_shadow_list(area: DataArea, value: Iterable[Shadow]) -> DataRef:
    """Writes a ShadowList."""
    return area.data(shadow_list(value))


# --- TrackList, for grid tracks

TRACK_SINGLE = 0
TRACK_MINMAX = 1
TRACK_FIT_CONTENT = 2
TRACK_REPEAT_FILL = 3
TRACK_REPEAT_FIT = 4


@dataclass(frozen=True, slots=True)
class Track:
    """A grid track (spec 04.4); build it with `track`, `minmax`, `fit_content`, `repeat_*`."""

    kind: int
    value1: float
    unit1: int
    value2: float = 0.0
    unit2: int = ids.Unit.PX


def track(value: float, unit: int = ids.Unit.PX) -> Track:
    """A single track, e.g. `track(1, Unit.FR)`."""
    return Track(TRACK_SINGLE, value, unit)


def minmax(low: float, low_unit: int, high: float, high_unit: int) -> Track:
    """`minmax(low, high)`."""
    return Track(TRACK_MINMAX, low, low_unit, high, high_unit)


def fit_content(limit: float, unit: int = ids.Unit.PX) -> Track:
    """`fit-content(limit)`."""
    return Track(TRACK_FIT_CONTENT, 0.0, ids.Unit.PX, limit, unit)


def repeat_fill(low: float, low_unit: int, high: float, high_unit: int) -> Track:
    """`repeat(auto-fill, minmax(low, high))`; at most one repeat per list."""
    return Track(TRACK_REPEAT_FILL, low, low_unit, high, high_unit)


def repeat_fit(low: float, low_unit: int, high: float, high_unit: int) -> Track:
    """`repeat(auto-fit, minmax(low, high))`; at most one repeat per list."""
    return Track(TRACK_REPEAT_FIT, low, low_unit, high, high_unit)


def repeat(count: int, tracks: Sequence[Track]) -> list[Track]:
    """`repeat(count, tracks)`: a fixed count is expanded by the binding (spec 04.4)."""
    return [t for _ in range(count) for t in tracks]


def track_list(tracks: Iterable[Track]) -> bytes:
    """TrackList (spec 04.4)."""
    items = list(tracks)
    if sum(t.kind >= TRACK_REPEAT_FILL for t in items) > 1:
        msg = "a track list has at most one auto-fill or auto-fit repeat (spec 04.4)"
        raise FormatError(msg)
    out = bytearray(_U32.pack(len(items)))
    for t in items:
        out += struct.pack("<IfIfI", t.kind, t.value1, t.unit1, t.value2, t.unit2)
    return bytes(out)


def write_track_list(area: DataArea, value: Iterable[Track]) -> DataRef:
    """Writes a TrackList."""
    return area.data(track_list(value))


# --- KeyChordList, FontFeatures, DashArray


def key_chord_list(chords: Iterable[tuple[int, int]]) -> bytes:
    """KeyChordList (spec 04.4): `(logical key, Modifiers)` alternatives."""
    items = list(chords)
    return _U32.pack(len(items)) + b"".join(_u32s(key, mods) for key, mods in items)


def write_key_chord_list(area: DataArea, value: Iterable[tuple[int, int]]) -> DataRef:
    """Writes a KeyChordList."""
    return area.data(key_chord_list(value))


def font_features(features: Mapping[str, int]) -> bytes:
    """FontFeatures (spec 04.4): OpenType tag (four ASCII characters) to value."""
    out = bytearray(_U32.pack(len(features)))
    for tag, value in features.items():
        try:
            raw = tag.encode("ascii")
        except UnicodeEncodeError:
            raw = b""  # refused below, never written as another tag
        if len(raw) != 4:  # noqa: PLR2004 - OpenType tags have four characters
            msg = f"{tag!r} is no OpenType feature tag"
            raise FormatError(msg)
        out += raw + _U32.pack(value)
    return bytes(out)


def write_font_features(area: DataArea, value: Mapping[str, int]) -> DataRef:
    """Writes FontFeatures."""
    return area.data(font_features(value))


@dataclass(frozen=True, slots=True)
class Dashes:
    """A dash pattern: alternating dash and gap lengths in view box units."""

    lengths: Sequence[float]
    offset: float = 0.0


def dash_array(dashes: Dashes) -> bytes:
    """DashArray (spec 04.4)."""
    return _U32.pack(len(dashes.lengths)) + _f32s(dashes.offset, *dashes.lengths)


def write_dash_array(area: DataArea, value: Dashes) -> DataRef:
    """Writes a DashArray."""
    return area.data(dash_array(value))


# --- RichText


@dataclass(frozen=True, slots=True)
class Span:
    """Properties for the code points `start` to `end` (exclusive), by schema name."""

    start: int
    end: int
    props: Mapping[str, object]


@dataclass(frozen=True, slots=True)
class RichText:
    """Formatted text (spec 04.4); later spans take precedence."""

    text: str
    spans: Sequence[Span] = ()


def _span_value(area: DataArea, name: str, value: object) -> bytes:
    found = _NAMES.get(name)
    if found is None:
        msg = f"unknown property {name}"
        raise FormatError(msg)
    prop, type_ = found
    if type_ == "string" and isinstance(value, str):
        return struct.pack("<HH", prop, 1) + _text_ref(area, value) + bytes(8)
    items = _items(value)
    if type_ == "data:StringList" and items is not None:
        texts = [str(x) for x in items]
        return struct.pack("<HH", prop, 1) + _u32s(*area.data(string_list(texts))) + bytes(8)
    if type_.startswith("data:") and isinstance(value, bytes):
        return struct.pack("<HH", prop, 1) + _u32s(*area.data(value)) + bytes(8)
    return struct.pack("<HH", prop, 0) + fixed_value(type_, value)


def write_rich_text(area: DataArea, value: RichText) -> DataRef:
    """Writes a RichText: the text, DataRef values of the spans, then the structure."""
    text = _text_ref(area, value.text)
    out = bytearray(text + _U32.pack(len(value.spans)))
    for span in value.spans:
        props = [_span_value(area, name, v) for name, v in span.props.items()]
        out += _u32s(span.start, span.end, len(props), 0) + b"".join(props)
    return area.data(bytes(out))


# --- ClipboardData, FormatList


@dataclass(frozen=True, slots=True)
class ClipboardItem:
    """One clipboard format: text, html and rtf as `str`, png as bytes, lists as `list`."""

    format: int
    content: str | bytes | Sequence[str]
    mime: str = ""


def write_clipboard_data(area: DataArea, value: Iterable[ClipboardItem]) -> DataRef:
    """Writes a ClipboardData (`CLIPBOARD_WRITE`, `drag_data`)."""
    items = list(value)
    out = bytearray(_U32.pack(len(items)))
    for item in items:
        content = item.content
        if isinstance(content, str):
            raw = content.encode()
        elif isinstance(content, bytes):
            raw = content
        else:
            raw = string_list(content)
        out += _U32.pack(item.format) + _text_ref(area, item.mime) + _text_ref(area, raw)
    return area.data(bytes(out))


def write_format_list(area: DataArea, value: Iterable[int | tuple[int, str]]) -> DataRef:
    """Writes a FormatList: `ClipboardFormat` values, `(custom, mime)` for custom ones."""
    items = list(value)
    out = bytearray(_U32.pack(len(items)))
    for item in items:
        fmt, mime = (item, "") if isinstance(item, int) else item
        out += _U32.pack(fmt) + _text_ref(area, mime)
    return area.data(bytes(out))


# --- SurfaceHandle, for host_surface


@dataclass(frozen=True, slots=True)
class SurfaceHandle:
    """A foreign surface (spec 19); `canvas_id` only with `SurfaceKind.WEB_CANVAS_ID`."""

    kind: int
    handle0: int = 0
    handle1: int = 0
    direct_input: bool = False
    canvas_id: str = ""


def write_surface_handle(area: DataArea, value: SurfaceHandle) -> DataRef:
    """Writes a SurfaceHandle."""
    head = _u32s(value.kind, int(value.direct_input))
    if value.kind == ids.SurfaceKind.WEB_CANVAS_ID:
        handles = _text_ref(area, value.canvas_id) + bytes(8)
    else:
        handles = struct.pack("<QQ", value.handle0, value.handle1)
    return area.data(head + handles)


# --- DrawList of spec 14.7


# what a draw command writes besides its arguments: a paint or a text with its family
_Nested = Paint | tuple[str, tuple[str, ...]] | None


class DrawList:
    """Drawing commands for a `canvas`, in px relative to its content box (spec 14.7)."""

    __slots__ = ("_ops",)

    def __init__(self) -> None:
        self._ops: list[tuple[int, bytes, _Nested]] = []

    def _add(self, op: int, args: bytes = b"", nested: _Nested = None) -> DrawList:
        self._ops.append((op, args, nested))
        return self

    def write(self, area: DataArea) -> DataRef:
        """Writes the list with the paints and texts it refers to; returns its DataRef."""
        out = bytearray()
        for op, args, nested in self._ops:
            out += _U32.pack(op)
            if isinstance(nested, tuple):
                # TEXT: DataRef to the text, the arguments, the family as a StringList
                text, family = nested
                text_ref = _text_ref(area, text)
                family_ref = area.data(string_list(family)) if family else (0, 0)
                out += text_ref + args + _u32s(*family_ref)
            elif nested is not None:
                # FILL_PAINT: DataRef to a PaintList with one entry, then the fill rule
                out += _u32s(*area.data(paint_list([nested]))) + args
            else:
                out += args
        return area.data(bytes(out))

    def begin_path(self) -> DrawList:
        """Starts a new path."""
        return self._add(1)

    def move_to(self, x: float, y: float) -> DrawList:
        """Moves the pen."""
        return self._add(2, _f32s(x, y))

    def line_to(self, x: float, y: float) -> DrawList:
        """A line to (x, y)."""
        return self._add(3, _f32s(x, y))

    def quad_to(self, cx: float, cy: float, x: float, y: float) -> DrawList:
        """A quadratic curve."""
        return self._add(4, _f32s(cx, cy, x, y))

    def cubic_to(
        self, c1: tuple[float, float], c2: tuple[float, float], to: tuple[float, float]
    ) -> DrawList:
        """A cubic curve through the control points `c1` and `c2`."""
        return self._add(5, _f32s(*c1, *c2, *to))

    def arc_to(
        self,
        radius: tuple[float, float],
        x_rotation: float,
        to: tuple[float, float],
        *,
        large_arc: bool = False,
        sweep: bool = False,
    ) -> DrawList:
        """An elliptic arc as in SVG."""
        args = _f32s(*radius, x_rotation) + _u32s(int(large_arc), int(sweep)) + _f32s(*to)
        return self._add(6, args)

    def close(self) -> DrawList:
        """Closes the path."""
        return self._add(7)

    def rect(self, x: float, y: float, w: float, h: float) -> DrawList:
        """Adds a rectangle to the path."""
        return self._add(8, _f32s(x, y, w, h))

    def rounded_rect(
        self, x: float, y: float, w: float, h: float, radii: tuple[float, float, float, float]
    ) -> DrawList:
        """Adds a rounded rectangle (radii top left, top right, bottom right, bottom left)."""
        return self._add(9, _f32s(x, y, w, h, *radii))

    def ellipse(self, cx: float, cy: float, rx: float, ry: float) -> DrawList:
        """Adds an ellipse to the path."""
        return self._add(10, _f32s(cx, cy, rx, ry))

    def fill(self, color: Color, fill_rule: int = ids.FillRule.NONZERO) -> DrawList:
        """Fills the path with a color."""
        return self._add(11, _color(color) + _U32.pack(fill_rule))

    def fill_paint(self, paint: Paint, fill_rule: int = ids.FillRule.NONZERO) -> DrawList:
        """Fills the path with a paint (gradient or image)."""
        return self._add(12, _U32.pack(fill_rule), paint)

    def stroke(
        self,
        color: Color,
        width: float,
        cap: int = ids.StrokeCap.BUTT,
        join: int = ids.StrokeJoin.MITER,
        miter_limit: float = 4.0,
    ) -> DrawList:
        """Strokes the path."""
        return self._add(13, _color(color) + _f32s(width) + _u32s(cap, join) + _f32s(miter_limit))

    def save(self) -> DrawList:
        """Saves transform, clip and opacity."""
        return self._add(14)

    def restore(self) -> DrawList:
        """Restores what `save` saved."""
        return self._add(15)

    def transform(self, matrix: tuple[float, float, float, float, float, float]) -> DrawList:
        """Appends an affine matrix (a, b, c, d, e, f)."""
        return self._add(16, _f32s(*matrix))

    def clip(self, fill_rule: int = ids.FillRule.NONZERO) -> DrawList:
        """Clips to the current path."""
        return self._add(17, _U32.pack(fill_rule))

    def image(
        self, resource: int, x: float, y: float, w: float, h: float, opacity: float = 1.0
    ) -> DrawList:
        """Draws an image resource."""
        return self._add(18, _U32.pack(resource) + _f32s(x, y, w, h, opacity))

    def text(
        self,
        text: str,
        origin: tuple[float, float],
        size: float,
        color: Color,
        *,
        weight: int = 400,
        family: Sequence[str] = (),
    ) -> DrawList:
        """Draws text with its baseline starting at `origin`."""
        args = _f32s(*origin, size) + _color(color) + _U32.pack(weight)
        return self._add(19, args, (text, tuple(family)))

    def set_opacity(self, opacity: float) -> DrawList:
        """Opacity of the following commands until `restore`."""
        return self._add(20, _f32s(opacity))


def write_draw_list(area: DataArea, value: DrawList) -> DataRef:
    """Writes a DrawList."""
    return value.write(area)


# --- the specs of commands, spec 04.4


def transition_spec(
    duration_ms: float,
    delay_ms: float = 0.0,
    easing: int = ids.Easing.EASE,
    flags: int = 0,
    params: tuple[float, float, float, float] = (0.0, 0.0, 0.0, 0.0),
) -> bytes:
    """TransitionSpec (`SET_TRANSITION`, 32 bytes)."""
    return _f32s(duration_ms, delay_ms) + _u32s(easing, flags) + _f32s(*params)


def animation_spec(
    prop: str,
    target: object,
    duration_ms: float,
    delay_ms: float = 0.0,
    easing: int = ids.Easing.EASE,
    flags: int = 0,
    params: tuple[float, float, float, float] = (0.0, 0.0, 0.0, 0.0),
    iterations: float = 1.0,
) -> bytes:
    """AnimationSpec (`ANIMATE`, 56 bytes); `target` has the type of property `prop`."""
    found = _NAMES.get(prop)
    if found is None:
        msg = f"unknown property {prop}"
        raise FormatError(msg)
    head = fixed_value(found[1], target) + _f32s(duration_ms, delay_ms) + _u32s(easing, flags)
    return head + _f32s(*params, iterations) + _U32.pack(0)


KEYFRAME_TYPES = {"f32": 0, "vec2": 1, "vec4": 2, "color": 3, "length": 4}


@dataclass(frozen=True, slots=True)
class Keyframe:
    """One keyframe: offset 0..1, value, easing towards the next one."""

    offset: float
    value: object
    easing: int = ids.Easing.LINEAR
    params: tuple[float, float, float, float] = (0.0, 0.0, 0.0, 0.0)


def keyframes(value_type: str, frames: Sequence[Keyframe]) -> bytes:
    """Keyframes (resource `keyframes`); `value_type` is f32, vec2, vec4, color or length."""
    kind = KEYFRAME_TYPES.get(value_type)
    if kind is None:
        msg = f"keyframes cannot animate {value_type}"
        raise FormatError(msg)
    offsets = [f.offset for f in frames]
    if offsets != sorted(offsets):
        msg = "keyframe offsets must ascend (spec 04.4)"
        raise FormatError(msg)
    out = bytearray(_u32s(kind, len(frames)))
    for f in frames:
        out += _f32s(f.offset) + _U32.pack(f.easing) + _f32s(*f.params)
        out += fixed_value(value_type, f.value) + bytes(8)
    return bytes(out)


def pixel_write(
    image_size: tuple[int, int],
    rect: tuple[int, int, int, int],
    stride: int,
    pixels: bytes,
) -> bytes:
    """PixelWrite (`RESOURCE_WRITE`): `rect` is x, y, width, height of the written part."""
    if len(pixels) != stride * rect[3]:
        msg = "pixels must hold stride * height bytes"
        raise FormatError(msg)
    return _u32s(*image_size, *rect, stride, 0) + pixels


def write_notification_spec(
    area: DataArea,
    title: str,
    body: str = "",
    *,
    icon: int = 0,
    silent: bool = False,
    sticky: bool = False,
    actions: Sequence[str] = (),
    tag: str = "",
) -> DataRef:
    """Writes a NotificationSpec (`NOTIFY`); at most three actions."""
    if len(actions) > 3:  # noqa: PLR2004 - spec 04.4
        msg = "a notification has at most three actions"
        raise FormatError(msg)
    refs = _text_ref(area, title) + _text_ref(area, body)
    flags = int(silent) | int(sticky) << 1
    acts = _u32s(*area.data(string_list(actions))) if actions else _u32s(0, 0)
    return area.data(refs + _u32s(icon, flags) + acts + _text_ref(area, tag))


def write_file_dialog_spec(
    area: DataArea,
    title: str = "",
    start_directory: str = "",
    default_name: str = "",
    filters: Sequence[tuple[str, Sequence[str]]] = (),
) -> DataRef:
    """Writes a FileDialogSpec (`FILE_DIALOG`); filters are `(name, ["*.esp", ...])`."""
    head = _text_ref(area, title) + _text_ref(area, start_directory)
    head += _text_ref(area, default_name)
    if filters:
        listing = bytearray(_U32.pack(len(filters)))
        for name, patterns in filters:
            listing += _text_ref(area, name) + _u32s(*area.data(string_list(patterns)))
        head += _u32s(*area.data(bytes(listing)))
    else:
        head += _u32s(0, 0)
    return area.data(head)


def write_message_box_spec(
    area: DataArea,
    title: str,
    message: str,
    detail: str = "",
    buttons: Sequence[str] = (),
    default_button: int = 0,
    cancel_button: int = 0,
) -> DataRef:
    """Writes a MessageBoxSpec (`MESSAGE_BOX`); no buttons means one OK button."""
    out = _text_ref(area, title) + _text_ref(area, message) + _text_ref(area, detail)
    out += _u32s(*area.data(string_list(buttons))) if buttons else _u32s(0, 0)
    return area.data(out + _u32s(default_button, cancel_button))


def write_ime_state(area: DataArea, preedit: str, cursor: tuple[int, int]) -> DataRef:
    """Writes an ImeState (`HOST_IME`): the preedit and the caret in code points."""
    return area.data(_text_ref(area, preedit) + _u32s(*cursor))

'''
