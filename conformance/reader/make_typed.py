"""Writes conformance/reader/typed.bin: events whose named fields typed.json expects.

Built by hand like basic.bin (spec 03.1, 03.4); the field names of typed.json follow the
event table of the schema (spec 23.3, 23.5). Run from the repository root:
python conformance/reader/make_typed.py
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


def string_list(items: list[str]) -> bytes:
    """StringList (spec 04.4)."""
    out = bytearray(struct.pack("<I", len(items)))
    for text in items:
        raw = text.encode()
        out += struct.pack("<I", len(raw)) + raw
        out += b"\0" * (-len(out) % 4)
    return bytes(out)


text_off, text_len = ref("Grüße".encode())
msg_off, msg_len = ref(b"unknown property")
urls_off, urls_len = ref(string_list(["file:///a.txt", "strata://open"]))
records = [
    # type, sub, node, a, b, v
    # POINTER_DOWN: pointer type 2 (pen) << 8 | button 1, pointer 7, modifiers 3
    (0x0020, 0x0201, 4, 7, 3, (f32(1.5), f32(2.0), f32(10.5), f32(20.0))),
    # KEY_DOWN repeated: key "a", modifiers 16, physical code 30, location 1
    (0x0030, 1, 4, 0x61, 16, (30, 1, 0, 0)),
    # TEXT_CHANGED
    (0x0050, 0, 9, 0, 0, (0, 0, text_off, text_len)),
    # WINDOW_RESIZED: 800 x 600 at scale 1.5
    (0x0012, 0, 1, 0, 0, (f32(800.0), f32(600.0), f32(1.5), 0)),
    # DIAGNOSTIC: warning, command 4, code 5, batch 12, opcode SET (0x10)
    (0x0002, 1, 3, 4, 5, (12, 0x0010, msg_off, msg_len)),
    # OPEN_URLS
    (0x000C, 0, 0, 0, 0, (0, 0, urls_off, urls_len)),
    # FRAME: timestamp 0x1_0000_0002 µs, 16.5 ms, frame 99
    (0x0004, 0, 1, 2, 1, (f32(16.5), 99, 0, 0)),
    # SELECTION_CHANGED 2..5
    (0x0051, 0, 9, 2, 5, (0, 0, 0, 0)),
    # LAYOUT rect
    (0x005A, 0, 4, 0, 0, (f32(1.0), f32(2.0), f32(3.0), f32(4.0))),
    # BACK: phase 1, progress 0.25 from the right edge at (5, 6)
    (0x0043, 1, 1, 0, 0, (f32(0.25), f32(1.0), f32(5.0), f32(6.0))),
]
head = struct.pack(
    "<4sHHIIIIII", b"STRE", 1, 0, len(records), 32 + 32 * len(records), len(data), 0, 0, 0
)
body = b"".join(struct.pack("<HHIIIIIII", t, s, n, a, b, *v) for t, s, n, a, b, v in records)
(HERE / "typed.bin").write_bytes(head + body + bytes(data))
