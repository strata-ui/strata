"""Proof benchmark `python_10k_animate` (spec 27.2): 10,000 nodes animated from Python.

Position and color of every node change each frame; the target is 60 frames per second.

    python bench/python_10k_animate.py [--frames 120] [--native]

Prints the frames per second and the time of each part. Headless contexts render with the
bit-exact scalar CPU path (spec 14.8), native ones with SIMD and present to a window. Needs
STRATA_LIBRARY pointing at a release build of the core.
"""

from __future__ import annotations

import argparse
import math
import pathlib
import sys
import time
from array import array

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "bindings" / "python"))

from strata import Batch, ids
from strata.app import Context

NODES = 10_000
WINDOW = 1
FIRST = 10
SIZE = (1200.0, 800.0)


def build() -> Batch:
    """A window with 10,000 small absolutely positioned boxes."""
    batch = Batch(batch_id=1)
    batch.create(node=WINDOW, a=ids.NodeType.WINDOW)
    batch.set_window_size(WINDOW, SIZE)
    for i in range(NODES):
        node = FIRST + i
        batch.create(node=node, a=ids.NodeType.BOX)
        batch.set_position(node, ids.Position.ABSOLUTE)
        batch.set_width(node, 6.0)
        batch.set_height(node, 6.0)
        batch.append(node=WINDOW, a=node)
    batch.window_action(node=WINDOW, a=ids.WindowAction.SHOW)
    return batch


NODE_IDS = array("I", range(FIRST, FIRST + NODES))
INDEX = range(NODES)
INSET_LEFT = ids.PROPERTIES["inset_left"][0]
INSET_TOP = ids.PROPERTIES["inset_top"][0]
BACKGROUND = ids.PROPERTIES["background_color"][0]
RED = array("f", [i % 256 / 255 for i in INDEX])
GREEN = array("f", [0.5] * NODES)
ALPHA = array("f", [1.0] * NODES)


def animate(batch: Batch, t: float) -> None:
    """Position and color of every node for time `t`, as three `SET_BULK` commands."""
    w, h = SIZE
    sin, cos = math.sin, math.cos
    phases = [t + i * 0.001 for i in INDEX]
    left = array("f", [(sin(p * 1.3) * 0.5 + 0.5) * (w - 6) for p in phases])
    top = array("f", [(cos(p * 0.7) * 0.5 + 0.5) * (h - 6) for p in phases])
    blue = array("f", [p % 1.0 for p in phases])
    batch.set_bulk_length(INSET_LEFT, NODE_IDS, left)
    batch.set_bulk_length(INSET_TOP, NODE_IDS, top)
    batch.set_bulk_f32x4(BACKGROUND, NODE_IDS, (RED, GREEN, blue, ALPHA))


def main() -> int:
    """Runs the benchmark and prints the result."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--frames", type=int, default=120)
    parser.add_argument("--native", action="store_true", help="a real window instead of headless")
    args = parser.parse_args()
    with Context("dev.strata.bench", "python_10k_animate", headless=not args.native) as ctx:
        ctx.submit(build())
        ctx.frame(0)
        write = submit = frame = 0.0
        batch = Batch()
        start = time.perf_counter()
        for n in range(args.frames):
            t0 = time.perf_counter()
            batch.clear()
            animate(batch, n / 60)
            t1 = time.perf_counter()
            ctx.submit(batch)
            t2 = time.perf_counter()
            ctx.frame(0)
            t3 = time.perf_counter()
            write += t1 - t0
            submit += t2 - t1
            frame += t3 - t2
        total = time.perf_counter() - start
    frames = args.frames
    print(f"python_10k_animate: {frames / total:.1f} frames per second over {frames} frames")
    print(
        f"per frame: python write {1000 * write / frames:.2f} ms, "
        f"submit {1000 * submit / frames:.2f} ms, core frame {1000 * frame / frames:.2f} ms"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
