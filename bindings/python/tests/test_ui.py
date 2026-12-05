"""Layer 2 (spec 23.4): signals and diffing without the core; components, keyed diffing,
handlers and queries against the real core when `STRATA_LIBRARY` names a built library."""

from __future__ import annotations

import asyncio
import json
import os
import struct
import unittest
from typing import TYPE_CHECKING, cast

from strata import IdAllocator, ids, ui
from strata._generated.writer import Batch
from strata.signal import Signal
from strata.ui import App, Component, Element, button, h, label

if TYPE_CHECKING:
    from collections.abc import Callable

    from strata._generated.reader import Event
    from strata.app import Context
    from typing_extensions import override
else:

    def override(function: object) -> object:
        """`typing.override` (3.12) for 3.10 and 3.11."""
        return function


QUERY_A11Y_SNAPSHOT = 17
APP_ID = "dev.strata.tests.ui"


def _needs_core() -> None:
    if not os.environ.get("STRATA_LIBRARY"):
        msg = "STRATA_LIBRARY is not set"
        raise unittest.SkipTest(msg)


def test_signals_call_their_slots_in_order() -> None:
    """connect, emit in connection order, disconnect; connect works as a decorator."""
    seen: list[str] = []
    clicked: Signal[int] = Signal()

    @clicked.connect
    def first(value: int) -> None:
        seen.append(f"first {value}")

    clicked.connect(lambda value: seen.append(f"second {value}"))
    clicked.emit(1)
    clicked.disconnect(first)
    clicked.emit(2)
    assert seen == ["first 1", "second 1", "second 2"]
    assert len(clicked) == 1


def test_elements_keep_handlers_and_reject_unknown_events() -> None:
    """`on_<event>` becomes a handler of that event type; a typo is an error, not silence."""
    element = h(ids.NodeType.BOX, on_activate=print, width=10.0)
    assert element.handlers == {ids.EventType.ACTIVATE: print}
    assert element.props == {"width": 10.0}
    # no pytest here: the python:core CI job runs these tests without it
    raised: TypeError | None = None
    try:
        h(ids.NodeType.BOX, on_activated=print)
    except TypeError as error:
        raised = error
    assert raised is not None
    assert "ACTIVATED" in str(raised)
    # text children become text nodes, None and False vanish, lists are flattened
    tree = h(ids.NodeType.BOX)("a", None, False, [label("b"), [label("c")]])
    assert [c.props["text"] for c in tree.children if isinstance(c, Element)] == ["a", "b", "c"]


class _NoCore:
    """A context that takes batches and has no events: diffing without the core."""

    wait_poll_ms = 0

    def submit(self, batch: Batch) -> None:
        batch.finish()

    def frame(self, _timeout_ms: int = -1) -> list[Event]:
        return []

    def close(self) -> None:
        pass


class _FourIds(IdAllocator):
    """The allocator of the app over the range 1..4, with the app's `in_use`."""

    def __init__(self, *, in_use: Callable[[int], bool] | None = None) -> None:
        super().__init__(1, 4, in_use=in_use)


def test_ids_of_live_nodes_are_not_reused_after_the_wrap() -> None:
    """Spec 05.2: after the whole range the app skips IDs its mounted nodes still hold."""
    keys = ["a", "b"]
    original = ui.IdAllocator
    ui.IdAllocator = _FourIds
    try:
        app = App(
            APP_ID,
            "IDs",
            lambda: [h(ids.NodeType.BOX, key=key) for key in keys],
            context=cast("Context", _NoCore()),
        )
    finally:
        ui.IdAllocator = original
    assert (app.find("a"), app.find("b")) == (1, 2)
    keys[:] = ["a", "c", "d"]
    app.render()
    assert (app.find("c"), app.find("d")) == (3, 4)
    # the range is used up: 1 still belongs to "a", 2 was freed with "b"
    keys.append("e")
    app.render()
    assert (app.find("a"), app.find("e")) == (1, 2)


def _snapshot(app: App, node: int) -> dict[str, object]:
    answer = app.wait(app.query(QUERY_A11Y_SNAPSHOT, node))
    assert answer.a == ids.QueryStatus.OK, answer
    assert answer.data is not None
    return json.loads(answer.data)


def _names(tree: dict[str, object]) -> list[str]:
    out: list[str] = []
    stack = [tree]
    while stack:
        node = stack.pop()
        name = node.get("name")
        if isinstance(name, str) and name:
            out.append(name)
        children = node.get("children")
        if isinstance(children, list):
            stack.extend(reversed(cast("list[dict[str, object]]", children)))
    return out


def _click(app: App, window: int, node: int) -> None:
    rect = app.wait(app.query(ids.QueryKind.NODE_RECT, node))
    x, y, w, height = rect.v_f32
    words = struct.unpack("<2I", struct.pack("<2f", x + w / 2, y + height / 2))
    batch = Batch()
    for kind in (ids.HostPointerKind.DOWN, ids.HostPointerKind.UP):
        batch.host_pointer(node=window, a=kind, b=ids.MouseButton.PRIMARY, v=(*words, 0, 0))
    app.context.submit(batch)


class Counter(Component):
    """The counter of spec 29.5 step 14 as a component."""

    def __init__(self) -> None:
        super().__init__()
        self.count = 0
        self.clicks = 0

    @override
    def render(self) -> Element:
        return h(ids.NodeType.WINDOW, key="window", title="Counter")(
            label(str(self.count), key="count"),
            button(
                "+1",
                key="plus",
                width=80.0,
                height=30.0,
                on_activate=lambda _: self.set(count=self.count + 1),
                on_click=lambda _: self.set(clicks=self.clicks + 1),
            ),
        )


def test_a_component_counts_clicks_through_the_core() -> None:
    """Handlers run after the frame, `set` renders once, the text node changes in place."""
    _needs_core()
    counter = Counter()
    with App(APP_ID, "UI test", counter, headless=True) as app:
        window, text = app.find("window"), app.find("count")
        plus = app.find("plus")
        assert window
        assert text
        assert plus
        for _ in range(3):
            _click(app, window, plus)
            for _ in range(20):
                app.step()
        assert counter.count == 3
        # CLICK needs the `events` bit, which the handler set by itself
        assert counter.clicks == 3
        assert app.find("count") == text
        assert "3" in _names(_snapshot(app, window))


def test_keyed_children_keep_their_nodes_and_move() -> None:
    """Spec 23.4: reordering keeps node IDs; removed keys destroy their nodes."""
    _needs_core()
    items = ["a", "b", "c"]

    def describe() -> Element:
        return h(ids.NodeType.WINDOW, key="window")(
            [label(f"item {item}", key=item) for item in items]
        )

    with App(APP_ID, "UI test", describe, headless=True) as app:
        window = app.find("window")
        assert window
        before = {item: app.find(item) for item in items}
        items[:] = ["c", "a"]
        app.render()
        assert app.find("c") == before["c"]
        assert app.find("a") == before["a"]
        assert app.find("b") is None
        assert _names(_snapshot(app, window)) == ["item c", "item a"]
        gone = before["b"]
        assert gone
        state = app.wait(app.query(ids.QueryKind.NODE_STATE, gone))
        assert state.a != ids.QueryStatus.OK


def test_waiting_for_a_query_keeps_other_events() -> None:
    """Spec 09.2: events that arrive while a query is awaited are dispatched later."""
    _needs_core()
    seen: list[Event] = []

    def describe() -> Element:
        return h(ids.NodeType.WINDOW, key="window")(
            button("go", key="go", width=60.0, height=30.0, on_activate=seen.append)
        )

    with App(APP_ID, "UI test", describe, headless=True) as app:
        window, go = app.find("window"), app.find("go")
        assert window
        assert go
        _click(app, window, go)
        # the click is applied while this query is awaited
        app.wait(app.query(ids.QueryKind.NODE_STATE, go))
        app.wait(app.query(ids.QueryKind.NODE_STATE, go))
        assert not seen
        app.step()
        assert [e.node for e in seen] == [go]


def test_run_async_lets_asyncio_tasks_run() -> None:
    """Spec 23.6: the asyncio loop gets its turn between frames; a query can be awaited."""
    _needs_core()

    def describe() -> Element:
        return h(ids.NodeType.WINDOW, key="window")(label("hi", key="hi"))

    async def main(app: App) -> int:
        async def stop_later() -> int:
            await asyncio.sleep(0.05)
            hi = app.find("hi")
            assert hi
            answer = await app.query_async(ids.QueryKind.NODE_STATE, hi)
            app.quit()
            return answer.a

        task = asyncio.create_task(stop_later())
        await app.run_async()
        return await task

    with App(APP_ID, "UI test", describe, headless=True) as app:
        assert asyncio.run(main(app)) == ids.QueryStatus.OK


class Probe(Component):
    """Counts its hooks; placed directly as an instance."""

    def __init__(self) -> None:
        super().__init__()
        self.hooks: list[str] = []

    @override
    def render(self) -> Element:
        return label("probe")

    @override
    def mounted(self) -> None:
        self.hooks.append("mounted")

    @override
    def unmounted(self) -> None:
        self.hooks.append("unmounted")


def test_a_component_instance_keeps_its_node_when_it_moves() -> None:
    """An instance child moved by a sibling stays mounted once and keeps its owner."""
    _needs_core()
    probe = Probe()
    header = [True]

    def describe() -> Element:
        return h(ids.NodeType.WINDOW, key="window")(
            label("header", key="header") if header[0] else None, probe
        )

    with App(APP_ID, "UI test", describe, headless=True) as app:
        header[0] = False
        app.render()
        assert probe.owner is app
        assert probe.hooks == ["mounted"]


def test_the_app_quits_when_its_windows_go_and_kept_events_do_not_wait() -> None:
    """A window removed on WINDOW_CLOSED ends `run`; `step(-1)` delivers kept events now."""
    _needs_core()
    shown = [True]
    seen: list[int] = []
    apps: list[App] = []

    def close(_: Event) -> None:
        shown[0] = False
        apps[0].invalidate()

    def describe() -> list[Element]:
        if not shown[0]:
            return []
        return [
            h(ids.NodeType.WINDOW, key="window", on_window_closed=close)(
                button(
                    "go",
                    key="go",
                    width=60.0,
                    height=30.0,
                    on_activate=lambda e: seen.append(e.node),
                )
            )
        ]

    with App(APP_ID, "UI test", describe, headless=True) as app:
        apps.append(app)
        window, go = app.find("window"), app.find("go")
        assert window
        assert go
        _click(app, window, go)
        app.wait(app.query(ids.QueryKind.NODE_STATE, go))
        app.wait(app.query(ids.QueryKind.NODE_STATE, go))
        # the click is kept; a blocking step must not wait for another event
        app.step(-1)
        assert seen == [go]
        closing = Batch()
        closing.window_action(node=window, a=ids.WindowAction.CLOSE)
        app.context.submit(closing)
        app.run()
        assert app.find("window") is None


def test_big_events_grow_the_buffer_and_quit_before_run_returns() -> None:
    """A snapshot over 1 MiB arrives (spec 02.2); `run` after `quit` returns at once."""
    _needs_core()

    def describe() -> Element:
        return h(ids.NodeType.WINDOW, key="window")([label(f"label {i:05}") for i in range(20_000)])

    with App(APP_ID, "UI test", describe, headless=True) as app:
        window = app.find("window")
        assert window
        assert len(_names(_snapshot(app, window))) == 20_000
        app.quit()
        app.run()
