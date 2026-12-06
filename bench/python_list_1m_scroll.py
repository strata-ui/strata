"""Benchmark `list_1m_scroll` (spec 27.2): a virtual list of 1 million rows, scrolled fast.

    python bench/python_list_1m_scroll.py [--frames 300] [--speed 80000] [--native]

Each frame scrolls `speed` px further (the default crosses the whole list in 300 frames);
when the core reports `VISIBLE_RANGE`, the app moves its row nodes to the new range
(spec 11.9) and recolors them, as a list view would. Rows are 24 or 36 px high, so the core
measures rows that differ from its estimate all the way down. Prints the
frame times and how many frames missed the 16.7 ms of 60 Hz. Needs STRATA_LIBRARY pointing
at a release build of the core.
"""

from __future__ import annotations

import argparse
import pathlib
import struct
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "bindings" / "python"))

from strata import Batch, ids
from strata.app import Context

ROWS = 1_000_000
ROW_HEIGHT = 24.0
VIEW = (400.0, 800.0)
WINDOW, LIST, FIRST_ROW = 1, 2, 100
# the view shows about 34 rows; overscan 4 on each side: the app keeps 44 row nodes
ROW_NODES = 44
FRAME_MS = 1000 / 60


def build() -> Batch:
    """A window with a virtual list of 1 million rows and its row nodes."""
    batch = Batch(batch_id=1)
    batch.create(node=WINDOW, a=ids.NodeType.WINDOW)
    batch.set_window_size(WINDOW, VIEW)
    batch.create(node=LIST, a=ids.NodeType.SCROLL)
    batch.set_width(LIST, VIEW[0])
    batch.set_height(LIST, VIEW[1])
    batch.set_virtual_count(LIST, ROWS)
    batch.set_virtual_estimated_size(LIST, ROW_HEIGHT)
    batch.append(node=WINDOW, a=LIST)
    for i in range(ROW_NODES):
        node = FIRST_ROW + i
        batch.create(node=node, a=ids.NodeType.BOX)
        batch.set_height(node, ROW_HEIGHT if i % 2 == 0 else ROW_HEIGHT * 1.5)
        batch.append(node=LIST, a=node)
    batch.window_action(node=WINDOW, a=ids.WindowAction.SHOW)
    return batch


def show_rows(batch: Batch, first: int) -> None:
    """Moves the row nodes to rows `first..` and colors them by row."""
    batch.set_virtual_first_index(LIST, first)
    for i in range(ROW_NODES):
        row = first + i
        shade = (row % 16) / 16
        batch.set_background_color(FIRST_ROW + i, (shade, 0.4, 1.0 - shade, 1.0))


def scroll_to(batch: Batch, y: float) -> None:
    """`SCROLL_TO` at once to `y`."""
    words = struct.unpack("<2I", struct.pack("<2f", 0.0, y))
    batch.scroll_to(node=LIST, a=ids.ScrollBehavior.INSTANT, v=(words[0], words[1], 0, 0))


def main() -> int:
    """Runs the benchmark and prints the result."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--frames", type=int, default=300)
    parser.add_argument("--speed", type=float, default=80000.0, help="px per frame")
    parser.add_argument("--native", action="store_true", help="a real window instead of headless")
    args = parser.parse_args()
    times: list[float] = []
    ranges = 0
    last_first = 0
    with Context("dev.strata.bench", "list_1m_scroll", headless=not args.native) as ctx:
        ctx.submit(build())
        ctx.frame(0)
        y = 0.0
        batch = Batch()
        for _ in range(args.frames):
            start = time.perf_counter()
            batch.clear()
            y += args.speed
            scroll_to(batch, y)
            ctx.submit(batch)
            for event in ctx.frame(0):
                if event.type == ids.EventType.VISIBLE_RANGE:
                    ranges += 1
                    last_first = event.a
                    batch.clear()
                    show_rows(batch, event.a)
                    ctx.submit(batch)
            times.append((time.perf_counter() - start) * 1000)
    times.sort()
    missed = sum(t > FRAME_MS for t in times)
    print(
        f"list_1m_scroll: {len(times)} frames at {args.speed:.0f} px per frame, "
        f"{ranges} range changes, last first row {last_first}"
    )
    print(
        f"frame time: median {times[len(times) // 2]:.2f} ms, "
        f"95th {times[int(len(times) * 0.95)]:.2f} ms, max {times[-1]:.2f} ms; "
        f"{missed} over {FRAME_MS:.1f} ms"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
