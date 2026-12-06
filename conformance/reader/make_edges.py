"""Writes the edge-case event buffers of conformance/reader, built by hand (spec 03.1, 03.5).

edges.bin decodes as edges.json says; the buffers listed in malformed.json must be rejected.
Run from the repository root: python conformance/reader/make_edges.py
"""

import pathlib
import struct

HERE = pathlib.Path(__file__).parent


def f32(x: float) -> int:
    """Bits of an f32."""
    return struct.unpack("<I", struct.pack("<f", x))[0]


Record = tuple[int, int, int, int, int, tuple[int, int, int, int]]


def buffer(records: list[Record], data: bytes = b"", count: int | None = None) -> bytes:
    """An event buffer; `count` overrides the record count in the header."""
    n = len(records) if count is None else count
    head = struct.pack("<4sHHIIIIII", b"STRE", 1, 0, n, 32 + 32 * len(records), len(data), 4, 0, 0)
    body = b"".join(struct.pack("<HHIIIIIII", t, s, nd, a, b, *v) for t, s, nd, a, b, v in records)
    return head + body + data


DIAGNOSTIC, QUERY_RESULT = 0x0002, 0x0006
PROPERTY_VALUE = 18
color = (f32(1.0), f32(0.5), f32(0.25), f32(1.0))
edges: list[Record] = [
    # spec 03.5: length 0 is empty, whatever the offset
    (DIAGNOSTIC, 1, 3, 0, 2, (5, 0x0010, 999, 0)),
    # property_value of a fixed-size property: v is the value, not a DataRef (spec 09.3)
    (QUERY_RESULT, PROPERTY_VALUE, 3, 0, 11, color),
]
(HERE / "edges.bin").write_bytes(buffer(edges))

text = b"hello\0\0\0"
ok: list[Record] = [(DIAGNOSTIC, 1, 3, 0, 2, (5, 0x0010, 0, 5))]
malformed = {
    # bytes after the data area
    "trailing.bin": buffer(ok, text) + b"\0\0\0\0",
    # a record count whose records do not fit the data offset
    "count.bin": buffer(ok, text, count=0x0800_0001),
    # a DataRef past the end of the data area
    "ref_range.bin": buffer([(DIAGNOSTIC, 1, 3, 0, 2, (5, 0x0010, 4, 8))], text),
    # a header whose data area reaches past the buffer
    "short.bin": buffer(ok, text)[:-4],
    # a DataRef whose end overflows 32 bits
    "ref_overflow.bin": buffer([(DIAGNOSTIC, 1, 3, 0, 2, (5, 0x0010, 0xFFFF_FFFC, 8))], text),
}
for name, raw in malformed.items():
    (HERE / name).write_bytes(raw)
