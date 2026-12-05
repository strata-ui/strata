"""Benchmark `binding_write_rate` (spec 27.2) for Python: the write rate of layer 1.

    python bench/python_binding_write_rate.py [--writes 1000000] [--runs 5]

Writes `SET` into a reused `Batch` as single calls and through `SET_BULK` from an `array`,
and prints the median rate against the targets of spec 23.3 (2 million single `SET` and
20 million `SET_BULK` entries per second on the reference machine). Only layer 1 is
measured; the core is not loaded. Reports only; the regression gate of spec 27.2 is planned.
"""

from __future__ import annotations

import argparse
import pathlib
import statistics
import sys
import time
from array import array

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "bindings" / "python"))

from strata import Batch, ids

FIRST = 10
OPACITY = ids.Prop.OPACITY


def single(batch: Batch, nodes: range, values: array[float]) -> float:
    """Seconds for one `set_opacity` call per node."""
    batch.clear()
    set_opacity = batch.set_opacity
    start = time.perf_counter()
    for node, value in zip(nodes, values, strict=True):
        set_opacity(node, value)
    return time.perf_counter() - start


def bulk(batch: Batch, nodes: array[int], values: array[float]) -> float:
    """Seconds for one `SET_BULK` with an entry per node."""
    batch.clear()
    start = time.perf_counter()
    batch.set_bulk_f32(OPACITY, nodes, values)
    return time.perf_counter() - start


def main() -> int:
    """Runs the benchmark and prints the result."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--writes", type=int, default=1_000_000)
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    nodes = range(FIRST, FIRST + args.writes)
    node_array = array("I", nodes)
    values = array("f", [n % 100 / 100 for n in nodes])
    batch = Batch(batch_id=1)
    # one run to grow the buffers, as a reused batch would have
    single(batch, nodes, values)
    bulk(batch, node_array, values)
    single_times = [single(batch, nodes, values) for _ in range(max(1, args.runs))]
    bulk_times = [bulk(batch, node_array, values) for _ in range(max(1, args.runs))]
    print(f"binding_write_rate[python] ({args.writes} writes, {len(single_times)} runs)")
    for label, times, target in (
        ("single SET calls", single_times, 2e6),
        ("SET_BULK entries", bulk_times, 20e6),
    ):
        rate = args.writes / statistics.median(times)
        print(
            f"  {label:<18} {rate / 1e6:8.2f} M/s   "
            f"(target {target / 1e6:.0f} M/s, {'met' if rate >= target else 'missed'})"
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
