"""Counter: the Python example of spec 29.5 step 14.

    python examples/python/counter.py            # a window; close it to quit
    python examples/python/counter.py --auto 3   # headless: clicks the button 3 times and
                                                 # checks the count (exit status 1 if wrong)

Needs the built core: set STRATA_LIBRARY to strata.dll, libstrata.so or libstrata.dylib.
"""

from __future__ import annotations

import argparse
import pathlib
import struct
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / "bindings" / "python"))

from strata import Batch, ids
from strata.app import Context

WINDOW, LABEL, BUTTON, CAPTION = 1, 2, 3, 4
# headless runs give up after this many frames (a lost query or click fails instead of hanging)
AUTO_FRAMES = 1000
BLUE = (0.25, 0.45, 0.95, 1.0)
LIGHT_BLUE = (0.35, 0.55, 1.0, 1.0)
DARK_BLUE = (0.15, 0.3, 0.75, 1.0)


def build(batch: Batch) -> None:
    """The window: a label with the count and a button below it."""
    batch.create(node=WINDOW, a=ids.NodeType.WINDOW)
    batch.set_title(WINDOW, "Counter")
    batch.set_window_size(WINDOW, (320.0, 200.0))
    batch.set_background_color(WINDOW, (0.96, 0.96, 0.98, 1.0))
    batch.set_flex_direction(WINDOW, ids.FlexDirection.COLUMN)
    batch.set_justify_content(WINDOW, ids.JustifyContent.CENTER)
    batch.set_align_items(WINDOW, ids.AlignItems.CENTER)
    batch.set_gap_row(WINDOW, 16.0)
    batch.create(node=LABEL, a=ids.NodeType.TEXT)
    batch.set_text(LABEL, "0")
    batch.set_font_size(LABEL, 48.0)
    batch.create(node=BUTTON, a=ids.NodeType.BOX)
    batch.set_activatable(BUTTON, value=True)
    batch.set_background_color(BUTTON, BLUE)
    # state variants: the core switches them without the app (spec 07.2)
    batch.set_background_color(BUTTON, LIGHT_BLUE, state=ids.State.HOVER)
    batch.set_background_color(BUTTON, DARK_BLUE, state=ids.State.PRESSED)
    batch.set_corner_radius(BUTTON, (8.0, 8.0, 8.0, 8.0))
    for side in (batch.set_padding_left, batch.set_padding_right):
        side(BUTTON, 24.0)
    for side in (batch.set_padding_top, batch.set_padding_bottom):
        side(BUTTON, 10.0)
    batch.create(node=CAPTION, a=ids.NodeType.TEXT)
    batch.set_text(CAPTION, "+1")
    batch.set_color(CAPTION, (1.0, 1.0, 1.0, 1.0))
    batch.set_font_size(CAPTION, 20.0)
    batch.append(node=BUTTON, a=CAPTION)
    batch.append(node=WINDOW, a=LABEL)
    batch.append(node=WINDOW, a=BUTTON)
    batch.window_action(node=WINDOW, a=ids.WindowAction.SHOW)


def run(*, auto: int) -> int:
    """Runs the app; with `auto`, clicks headless and returns 0 when the count is right."""
    count = 0
    with Context("dev.strata.examples.counter", "Counter", headless=auto > 0) as ctx:
        batch = Batch(batch_id=1)
        build(batch)
        # where the button ended up after layout (spec 09.3 node_rect)
        batch.query(node=BUTTON, a=ids.QueryKind.NODE_RECT, b=1)
        ctx.submit(batch)
        center = (0.0, 0.0)
        clicks = 0
        frames = 0
        while True:
            frames += 1
            if auto and frames > AUTO_FRAMES:
                print(f"gave up after {AUTO_FRAMES} frames, count: {count}")
                return 1
            for event in ctx.frame(0 if auto else -1):
                if event.type == ids.EventType.QUERY_RESULT and event.b == 1:
                    if event.a != ids.QueryStatus.OK:
                        print(f"node_rect of the button failed with status {event.a}")
                        return 1
                    x, y, w, h = event.v_f32
                    center = (x + w / 2, y + h / 2)
                elif event.type == ids.EventType.ACTIVATE and event.node == BUTTON:
                    count += 1
                    update = Batch()
                    update.set_text(LABEL, str(count))
                    ctx.submit(update)
                elif event.type == ids.EventType.WINDOW_CLOSED:
                    return 0
            if auto:
                if clicks == auto:
                    print(f"count: {count}")
                    return 0 if count == auto else 1
                if center != (0.0, 0.0):
                    click = Batch()
                    for kind in (ids.HostPointerKind.DOWN, ids.HostPointerKind.UP):
                        f = ids.MouseButton.PRIMARY
                        click.host_pointer(node=WINDOW, a=kind, b=f, v=_point(center))
                    ctx.submit(click)
                    clicks += 1


def _point(center: tuple[float, float]) -> tuple[int, int, int, int]:
    x, y = struct.unpack("<2I", struct.pack("<2f", *center))
    return (x, y, 0, 0)


def main() -> int:
    """Command line entry point."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--auto", type=int, default=0, help="click headless N times and check")
    return run(auto=parser.parse_args().auto)


if __name__ == "__main__":
    sys.exit(main())
