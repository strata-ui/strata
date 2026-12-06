"""Conformance runner of the Python binding (spec 27.1): `writer/` and `reader/`.

Plain test functions without imports from pytest, so pyright checks them without pytest
installed; pytest collects and runs them.
"""

from __future__ import annotations

import json
import pathlib
from typing import Any, cast

from strata import Batch, ReadError, ids, read_events

ROOT = pathlib.Path(__file__).resolve().parents[3] / "conformance"


def _cases(part: str) -> list[dict[str, Any]]:
    return [
        cast("dict[str, Any]", json.loads(path.read_text(encoding="utf-8")))
        for path in sorted((ROOT / part).glob("*.json"))
    ]


def _state(op: dict[str, Any]) -> int:
    name = cast("str | None", op.get("state"))
    return ids.State[name.upper()] if name else 0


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
