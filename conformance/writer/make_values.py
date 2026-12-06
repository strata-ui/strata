"""Writes conformance/writer/values.bin: one record per value encoding of spec 04.1, built by hand.

The operations are in values.json. This script encodes them by hand with `struct`, taking only
the generated IDs (rule N3) and none of the writer. Run from the repository root:
python conformance/writer/make_values.py
"""

import pathlib
import struct
import sys

HERE = pathlib.Path(__file__).parent
sys.path.insert(0, str(HERE.parents[1] / "bindings" / "python"))

from strata._generated import ids  # noqa: E402

OPS = {"CREATE": ids.Op.CREATE, "SET": ids.Op.SET, "SET_DATA": ids.Op.SET_DATA}
OPS["SET_BULK"] = ids.Op.SET_BULK

records: list[bytes] = []
data = bytearray()


def bits(x: float) -> int:
    """Bits of an f32."""
    return struct.unpack("<I", struct.pack("<f", x))[0]


def rec(op: str, prop: int, node: int, a: int, b: int, v: tuple[int, int, int, int]) -> None:
    """Appends a command record (spec 03.3)."""
    records.append(struct.pack("<HHIIIIIII", OPS[op], prop, node, a, b, *v))


def ref(raw: bytes) -> tuple[int, int]:
    """Appends bytes to the data area and returns offset and length."""
    offset = len(data)
    data.extend(raw)
    data.extend(b"\0" * (-len(data) % 4))
    return offset, len(raw)


def string_list(items: list[str]) -> bytes:
    """StringList (spec 04.4)."""
    out = bytearray(struct.pack("<I", len(items)))
    for text in items:
        raw = text.encode()
        out += struct.pack("<I", len(raw)) + raw
        out += b"\0" * (-len(out) % 4)
    return bytes(out)


hover = ids.State.HOVER
rec("CREATE", 0, 10, ids.NodeType.BOX, 0, (0, 0, 0, 0))
rec("CREATE", 0, 11, ids.NodeType.TEXT, 0, (0, 0, 0, 0))
rec("SET", ids.PROPERTIES["width"][0], 10, 0, 0, (bits(50.0), ids.Unit.PERCENT, 0, 0))
rec("SET", ids.PROPERTIES["grid_column"][0], 10, 0, 0, (-1 & 0xFFFFFFFF, -3 & 0xFFFFFFFF, 2, 0))
rec("SET", ids.PROPERTIES["z_index"][0], 10, 0, 0, (-7 & 0xFFFFFFFF, 0, 0, 0))
color = (bits(1.0), bits(0.5), bits(0.25), bits(0.75))
rec("SET", ids.PROPERTIES["background_color"][0], 10, 0, hover, color)
rec("SET", ids.PROPERTIES["translate"][0], 10, 0, 0, (bits(3.5), bits(-2.0), 0, 0))
rec("SET", ids.PROPERTIES["visible"][0], 10, 0, 0, (0, 0, 0, 0))
rec("SET", ids.PROPERTIES["selectable"][0], 11, 0, 0, (1, 0, 0, 0))
rec("SET", ids.PROPERTIES["flex_direction"][0], 10, 0, 0, (ids.FlexDirection.COLUMN, 0, 0, 0))
off, length = ref(string_list(["Inter", "sans-serif"]))
rec("SET_DATA", ids.PROPERTIES["font_family"][0], 11, 0, 0, (off, length, 0, 0))
bulk = b"".join(
    struct.pack("<IIIII", node, bits(value), 0, 0, 0) for node, value in ((10, 0.5), (11, 0.25))
)
off, length = ref(bulk)
rec("SET_BULK", ids.PROPERTIES["opacity"][0], 0, 2, 0, (off, length, 0, 0))
bulk = b"".join(
    struct.pack("<IIIII", node, *(bits(c) for c in rgba))
    for node, rgba in ((10, (0.0, 0.25, 0.5, 1.0)), (11, (1.0, 1.0, 0.0, 0.5)))
)
off, length = ref(bulk)
rec("SET_BULK", ids.PROPERTIES["background_color"][0], 0, 2, hover, (off, length, 0, 0))

head = struct.pack(
    "<4sHHIIIIII", b"STRA", 1, 0, len(records), 32 + 32 * len(records), len(data), 2, 0, 0
)
(HERE / "values.bin").write_bytes(head + b"".join(records) + bytes(data))
