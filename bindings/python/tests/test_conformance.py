"""Conformance runner of the Python binding (spec 27.1): `writer/` and `reader/`.

Plain test functions without imports from pytest, so pyright checks them without pytest
installed; pytest collects and runs them.
"""

from __future__ import annotations

import json
import pathlib
from typing import Any, cast

from strata import Batch, ReadError, formats, ids, read_events

ROOT = pathlib.Path(__file__).resolve().parents[3] / "conformance"


def _cases(part: str) -> list[dict[str, Any]]:
    return [
        cast("dict[str, Any]", json.loads(path.read_text(encoding="utf-8")))
        for path in sorted((ROOT / part).glob("*.json"))
    ]


def _state(op: dict[str, Any]) -> int:
    name = cast("str | None", op.get("state"))
    return ids.State[name.upper()] if name else 0


def _enum(name: str, value: Any) -> int:
    """An enum value by number or name; flags as `a|b`."""
    if isinstance(value, int):
        return value
    enum = getattr(ids, name)
    out = 0
    for part in cast("str", value).split("|"):
        out |= enum[part.upper()]
    return out


def _unit(pair: list[Any]) -> tuple[float, int]:
    return float(pair[0]), _enum("Unit", pair[1])


def _color(value: list[float]) -> tuple[float, float, float, float]:
    return (value[0], value[1], value[2], value[3])


def _paint(p: dict[str, Any]) -> formats.Paint:
    opacity = float(p.get("opacity", 1.0))
    stops = [formats.Stop(s[0], _color(s[1])) for s in p.get("stops", [])]
    kind = p["kind"]
    if kind == "solid":
        return formats.Solid(_color(p["color"]), opacity)
    if kind == "linear":
        return formats.Linear(p["angle"], stops, opacity)
    if kind == "radial":
        return formats.Radial(tuple(p["center"]), tuple(p["radius"]), stops, opacity)
    if kind == "conic":
        return formats.Conic(tuple(p["center"]), p["start_angle"], stops, opacity)
    fit = _enum("ObjectFit", p["object_fit"])
    return formats.ImagePaint(p["resource"], fit, tuple(p["position"]), p["repeat"], opacity)


def _track(t: dict[str, Any]) -> formats.Track:
    kind = t["kind"]
    if kind == "single":
        return formats.track(*_unit(t["value"]))
    if kind == "fit_content":
        return formats.fit_content(*_unit(t["limit"]))
    build = {
        "minmax": formats.minmax,
        "repeat_fill": formats.repeat_fill,
        "repeat_fit": formats.repeat_fit,
    }[kind]
    return build(*_unit(t["min"]), *_unit(t["max"]))


def _key(key: Any) -> int:
    return key if isinstance(key, int) else ord(cast("str", key))


def _clipboard(item: dict[str, Any]) -> formats.ClipboardItem:
    content = item["list"] if "list" in item else item["text"]
    return formats.ClipboardItem(
        _enum("ClipboardFormat", item["format"]), content, item.get("mime", "")
    )


def _draw_list(ops: list[list[Any]]) -> formats.DrawList:
    draw = formats.DrawList()
    for name, *args in ops:
        if name == "fill":
            draw.fill(_color(args[0]), _enum("FillRule", args[1]))
        elif name == "fill_paint":
            draw.fill_paint(_paint(args[0]), _enum("FillRule", args[1]))
        elif name == "stroke":
            cap, join = _enum("StrokeCap", args[2]), _enum("StrokeJoin", args[3])
            draw.stroke(_color(args[0]), args[1], cap, join, args[4])
        elif name == "transform":
            draw.transform(tuple(args))
        elif name == "text":
            text, x, y, size, color, weight, family = args
            draw.text(text, (x, y), size, _color(color), weight=weight, family=family)
        else:
            getattr(draw, name)(*args)
    return draw


def _subformat(type_: str, value: Any) -> Any:
    """The typed layer 1 value of a sub-format in neutral JSON (spec 04.4)."""
    if type_ == "data:PaintList":
        return [_paint(p) for p in value]
    if type_ == "data:ShadowList":
        return [
            formats.Shadow(
                tuple(s["offset"]),
                s["blur"],
                s["spread"],
                _color(s["color"]),
                s.get("inset", False),
            )
            for s in value
        ]
    if type_ == "data:TrackList":
        return [_track(t) for t in value]
    if type_ == "data:KeyChordList":
        return [(_key(k), _enum("Modifiers", m)) for k, m in value]
    if type_ == "data:ClipboardData":
        return [_clipboard(item) for item in value]
    if type_ == "data:FormatList":
        out: list[int | tuple[int, str]] = []
        for item in value:
            fmt = _enum("ClipboardFormat", item["format"])
            out.append((fmt, item["mime"]) if "mime" in item else fmt)
        return out
    if type_ == "data:RichText":
        spans = [formats.Span(s["start"], s["end"], s["props"]) for s in value["spans"]]
        for span in spans:
            props = cast("dict[str, Any]", span.props)
            for name, v in props.items():
                if isinstance(v, list) and ids.PROPERTIES[name][1] != "data:StringList":
                    props[name] = tuple(cast("list[Any]", v))
        return formats.RichText(value["text"], spans)
    if type_ == "data:DashArray":
        return formats.Dashes(value["lengths"], value.get("offset", 0.0))
    if type_ == "data:SurfaceHandle":
        kind = _enum("SurfaceKind", value["kind"])
        return formats.SurfaceHandle(
            kind, value.get("handle0", 0), value.get("handle1", 0), value.get("direct_input", False)
        )
    if type_ == "data:DrawList":
        return _draw_list(value)
    return value


def _set(batch: Batch, op: dict[str, Any]) -> None:
    name = cast("str", op["prop"])
    value = op["value"]
    setter = getattr(batch, f"set_{name}")
    _, type_ = ids.PROPERTIES[name]
    state = _state(op)
    if type_ in ("color", "vec4", "rect", "vec2", "gridline"):
        setter(op["node"], tuple(value), state=state)
    elif type_ == "length":
        # a number in px, or {"value": number, "unit": name}
        length = cast("dict[str, Any]", value) if isinstance(value, dict) else {"value": value}
        unit = ids.Unit[cast("str", length.get("unit", "px")).upper()]
        setter(op["node"], length.get("value", 0.0), unit, state=state)
    elif type_ == "bool":
        setter(op["node"], value=value, state=state)
    elif type_.startswith("enum:"):
        enum = getattr(ids, type_.removeprefix("enum:"))
        setter(op["node"], enum[cast("str", value).upper()], state=state)
    elif type_.startswith("data:"):
        setter(op["node"], _subformat(type_, value), state=state)
    else:
        setter(op["node"], value, state=state)


def _set_bulk(batch: Batch, op: dict[str, Any]) -> None:
    prop, type_ = ids.PROPERTIES[op["prop"]]
    entries = cast("list[list[Any]]", op["entries"])
    nodes = [cast("int", e[0]) for e in entries]
    if type_ == "f32":
        batch.set_bulk_f32(prop, nodes, [e[1] for e in entries], state=_state(op))
    else:
        values = [cast("list[float]", e[1]) for e in entries]
        columns = tuple([v[i] for v in values] for i in range(4))
        r, g, b, a = columns
        batch.set_bulk_f32x4(prop, nodes, (r, g, b, a), state=_state(op))


def _write(case: dict[str, Any]) -> bytes:
    batch = Batch(case.get("batch_id", 0), case.get("flags", 0))
    for op in case["ops"]:
        kind = op["op"]
        if kind == "CREATE":
            batch.create(node=op["node"], a=ids.NodeType[op["type"].upper()])
        elif kind == "APPEND":
            batch.append(node=op["node"], a=op["child"], b=op.get("slot", 0))
        elif kind in ("SET", "SET_DATA"):
            _set(batch, op)
        elif kind == "SET_BULK":
            _set_bulk(batch, op)
        elif kind == "WINDOW_ACTION":
            batch.window_action(node=op["node"], a=ids.WindowAction[op["action"].upper()])
        else:
            msg = f"runner does not know {kind}"
            raise AssertionError(msg)
    return batch.finish()


def _raises(buffer: bytes) -> bool:
    try:
        read_events(buffer)
    except ReadError:
        return True
    return False


def test_writer() -> None:
    """The writer produces exactly the expected bytes."""
    cases = _cases("writer")
    assert cases
    for case in cases:
        name = case["id"].removeprefix("writer/")
        want = (ROOT / "writer" / f"{name}.bin").read_bytes()
        assert _write(case).hex() == want.hex(), case["id"]


def test_reader() -> None:
    """The reader decodes the expected events."""
    cases = [c for c in _cases("reader") if "buffer" in c]
    assert cases
    for case in cases:
        case_id = case["id"]
        flags, events = read_events((ROOT / "reader" / case["buffer"]).read_bytes())
        assert flags == case["flags"], case_id
        want = case["events"]
        assert len(events) == len(want), case_id
        for got, expected in zip(events, want, strict=True):
            assert got.name == expected["type"], case_id
            fields = (got.sub, got.node, got.a, got.b)
            assert fields == (expected["sub"], expected["node"], expected["a"], expected["b"])
            assert list(got.v) == expected["v"], case_id
            data = got.data.hex() if got.data is not None else None
            assert data == expected["data"], case_id
            # spec 23.3: the typed event's named fields
            assert type(got).__name__ == "".join(
                part.capitalize() for part in expected["type"].split("_")
            ), case_id
            for name, value in expected.get("fields", {}).items():
                found = getattr(got, name)
                if isinstance(found, tuple):
                    found = list(cast("tuple[object, ...]", found))
                assert found == value, f"{case_id}: {expected['type']}.{name}"
            # a malformed payload fails only its own field, never the buffer
            for name in expected.get("rejected_fields", []):
                try:
                    getattr(got, name)
                except ReadError:
                    continue
                msg = f"{case_id}: {expected['type']}.{name} accepted"
                raise AssertionError(msg)


def test_malformed_buffers_are_errors() -> None:
    """Short, foreign and inconsistent buffers raise ReadError."""
    assert _raises(b"STRE")
    for case in _cases("reader"):
        for name in case.get("rejected", []):
            assert _raises((ROOT / "reader" / name).read_bytes()), name
    buf = bytearray((ROOT / "reader" / "basic.bin").read_bytes())
    buf[8] = 200
    assert _raises(bytes(buf))


def test_bulk_helpers_check_type_and_lengths() -> None:
    """Wrong property types and columns of the wrong length raise ValueError."""
    batch = Batch()
    opacity = ids.PROPERTIES["opacity"][0]
    color = ids.PROPERTIES["background_color"][0]
    for call in (
        lambda: batch.set_bulk_f32(opacity, [1, 2], [0.5]),
        lambda: batch.set_bulk_f32(color, [1], [0.5]),
        lambda: batch.set_bulk_length(opacity, [1], [0.5]),
        lambda: batch.set_bulk_f32x4(opacity, [1], ([0.0], [0.0], [0.0], [0.0])),
    ):
        try:
            call()
        except ValueError:
            continue
        msg = "expected ValueError"
        raise AssertionError(msg)
