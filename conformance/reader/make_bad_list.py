"""Writes conformance/reader/bad_list.bin: a malformed StringList between valid events.

The buffer itself is well-formed (spec 03.1, 03.4); only the StringList of OPEN_URLS (spec
04.4) has an entry longer than its data. bad_list.json expects the reader to return all three
events and to reject only the `urls` field. Run from the repository root:
python conformance/reader/make_bad_list.py
"""

import pathlib
import struct

HERE = pathlib.Path(__file__).parent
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


# one entry that claims 100 bytes in a list of 8
urls_off, urls_len = ref(struct.pack("<II", 1, 100))
text_off, text_len = ref(b"ok")
records = [
    # type, sub, node, a, b, v
    # QUERY_RESULT node_rect (1), status ok, request 5
    (0x0006, 1, 4, 0, 5, (f32(1.0), f32(2.0), f32(3.0), f32(4.0))),
    # OPEN_URLS with the malformed list
    (0x000C, 0, 0, 0, 0, (0, 0, urls_off, urls_len)),
    # TEXT_CHANGED
    (0x0050, 0, 9, 0, 0, (0, 0, text_off, text_len)),
]
head = struct.pack(
    "<4sHHIIIIII", b"STRE", 1, 0, len(records), 32 + 32 * len(records), len(data), 0, 0, 0
)
body = b"".join(struct.pack("<HHIIIIIII", t, s, n, a, b, *v) for t, s, n, a, b, v in records)
(HERE / "bad_list.bin").write_bytes(head + body + bytes(data))
