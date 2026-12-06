"""Writes conformance/reader/basic.bin, an event buffer built by hand (spec 03.1, 03.4).

The expected decoding is conformance/reader/basic.json; the values here and there are written
independently of any reader. Run from the repository root: python conformance/reader/make_basic.py
"""

import pathlib
import struct

HERE = pathlib.Path(__file__).parent
MORE = 1

message = b"node 5: unknown property"
settings = bytes(range(8))
data = bytearray()


def ref(raw: bytes) -> tuple[int, int]:
    """Appends bytes to the data area and returns offset and length."""
    offset = len(data)
    data.extend(raw)
    data.extend(b"\0" * (-len(data) % 4))
    return offset, len(raw)


def f32(x: float) -> int:
    """Bits of an f32."""
    return struct.unpack("<I", struct.pack("<f", x))[0]


msg_off, msg_len = ref(message)
set_off, set_len = ref(settings)
records = [
    # type, sub, node, a, b, v
    (0x0001, 0, 0, 7, 0, (0, 0, 0, 0)),  # BATCH_APPLIED batch 7, no errors
    (0x0002, 2, 5, 3, 7, (7, 0x0010, msg_off, msg_len)),  # DIAGNOSTIC error, code 7
    (0x0006, 1, 2, 0, 9, (f32(1.0), f32(2.5), f32(30.0), f32(40.0))),  # node_rect, no data
    (0x0006, 13, 0, 0, 10, (0, 0, set_off, set_len)),  # system_settings with data
    (0x0005, 0, 0, 42, 7, (0, 0, 0, 0)),  # MARK_REACHED
]
head = struct.pack(
    "<4sHHIIIIII", b"STRE", 1, MORE, len(records), 32 + 32 * len(records), len(data), 3, 0, 0
)
body = b"".join(struct.pack("<HHIIIIIII", t, s, n, a, b, *v) for t, s, n, a, b, v in records)
(HERE / "basic.bin").write_bytes(head + body + bytes(data))
