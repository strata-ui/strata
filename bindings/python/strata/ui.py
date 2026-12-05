"""Layer 2 for Python (spec 23.4, 23.6): elements, components with state, diffing, handlers.

An app describes its windows as a tree of elements; `App` turns the difference between two
descriptions into **one** batch per frame (spec 23.4) and keeps nodes alive through stable
keys, so focus, scroll positions and animations survive a re-render. Event handlers live in a
table node ID -> handler; the core never calls into Python (rule N1): `App` reads the events of
a frame and calls the handlers afterwards.

    from strata.ui import App, Component, h
    from strata import ids

    class Counter(Component):
        def __init__(self) -> None:
            super().__init__()
            self.count = 0

        def render(self):
            return h(ids.NodeType.WINDOW, title="Counter")(
                h(ids.NodeType.TEXT, text=str(self.count)),
                button("+1", on_activate=lambda _: self.set(count=self.count + 1)),
            )

    App("dev.example.counter", "Counter", Counter()).run()
"""

from __future__ import annotations

import asyncio
import inspect
import itertools
from collections.abc import Callable, Iterable, Mapping
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any, Union

from strata._generated import ids
from strata._generated.allocator import IdAllocator
from strata._generated.diagnostics import Diagnostics
from strata._generated.queries import Queries
from strata._generated.writer import Batch
from strata.app import Context

if TYPE_CHECKING:
    from concurrent.futures import Future

    from strata._generated.reader import Event, QueryResult
    from strata.transport import HostContext

__all__ = [
    "App",
    "Component",
    "Element",
    "Handler",
    "Variants",
    "button",
    "column",
    "h",
    "label",
    "row",
    "text_field",
]

Handler = Callable[["Event"], object]
"""An event handler: gets the event, its return value is ignored."""

Child = Union["Element", "Component", str, None, bool, Iterable[Any]]
"""What `h` and an element call take as children: elements, text (a `text` node), nothing."""

_FRAME_MS = 16  # spec 23.6: run_async waits at most this long for the core

# spec 08: the EventMask bit a node needs for each event type (the schema names the mask in
# the event's description; the matching end events share it)
_MASKS: dict[int, int] = {
    ids.EventType.POINTER_DOWN: ids.EventMask.POINTER_BUTTONS,
    ids.EventType.POINTER_UP: ids.EventMask.POINTER_BUTTONS,
    ids.EventType.POINTER_MOVE: ids.EventMask.POINTER_MOVE,
    ids.EventType.POINTER_ENTER: ids.EventMask.HOVER,
    ids.EventType.POINTER_LEAVE: ids.EventMask.HOVER,
    ids.EventType.WHEEL: ids.EventMask.WHEEL,
    ids.EventType.CLICK: ids.EventMask.CLICK,
    ids.EventType.CONTEXT_MENU: ids.EventMask.CONTEXT_MENU,
    ids.EventType.PINCH: ids.EventMask.GESTURES,
    ids.EventType.ROTATE: ids.EventMask.GESTURES,
    ids.EventType.KEY_DOWN: ids.EventMask.KEYS,
    ids.EventType.KEY_UP: ids.EventMask.KEYS,
    ids.EventType.TEXT_INPUT: ids.EventMask.TEXT_INPUT,
    ids.EventType.FOCUS: ids.EventMask.FOCUS,
    ids.EventType.BLUR: ids.EventMask.FOCUS,
    ids.EventType.SCROLL: ids.EventMask.SCROLL,
    ids.EventType.LAYOUT: ids.EventMask.LAYOUT,
}


class Variants(dict[int, Any]):
    """Values of one property per state variant (spec 07.2): `{0: base, State.HOVER: ...}`."""


@dataclass(frozen=True)
class Element:
    """One node (or component) of a description; immutable, cheap to create on every render.

    `type` is a `NodeType` or a `Component` subclass. Properties use the schema names
    (`background_color`, `font_size`); `on_<event>` entries are handlers for the event of
    that name (`on_activate`, `on_text_changed`).
    """

    type: int | type[Component]
    props: Mapping[str, Any] = field(default_factory=dict)
    children: tuple[Element | Component, ...] = ()
    key: object = None
    handlers: Mapping[int, Handler] = field(default_factory=dict)

    def __call__(self, *children: Child) -> Element:
        """The element with these children, so trees read like markup: `h(...)(a, b)`."""
        return Element(self.type, self.props, _flatten(children), self.key, self.handlers)


def h(
    kind: int | type[Component], *children: Child, key: object = None, **props: object
) -> Element:
    """An element of node type or component `kind`.

    `key` keeps the node when siblings move (spec 23.4). `on_<event>=handler` registers a
    handler and sets the node's `events` bit the event needs; other keywords are properties
    for node types and constructor arguments for components.
    """
    handlers: dict[int, Handler] = {}
    plain: dict[str, Any] = {}
    for name, value in props.items():
        if name.startswith("on_") and isinstance(kind, int):
            try:
                event = ids.EventType[name[3:].upper()]
            except KeyError:
                msg = f"{name}: the schema has no event {name[3:].upper()}"
                raise TypeError(msg) from None
            if not callable(value):
                msg = f"{name}: a handler must be callable"
                raise TypeError(msg)
            handlers[event] = value
        else:
            plain[name] = value
    return Element(kind, plain, _flatten(children), key, handlers)


def _flatten(children: Iterable[Child]) -> tuple[Element | Component, ...]:
    out: list[Element | Component] = []
    for child in children:
        if child is None or isinstance(child, bool):
            continue
        if isinstance(child, str):
            out.append(label(child))
        elif isinstance(child, (Element, Component)):
            out.append(child)
        else:
            out.extend(_flatten(child))
    return tuple(out)


class Component:
    """A piece of UI with state. Subclasses implement `render`; `set` changes state.

    A component that stays at the same place of the tree (same class, same key) is the same
    Python object on every render, so its attributes are its state. Created through
    `h(MyComponent, key=..., arg=...)`, it gets the keywords as constructor arguments once
    and as `props` on every render of its parent.
    """

    props: Mapping[str, Any]
    owner: App | None
    """The app the component is mounted in, or `None`."""

    def __init__(self, **props: object) -> None:
        """Stores `props`; subclasses set their state after calling this."""
        self.props = props
        self.owner: App | None = None

    def render(self) -> Element:
        """The description of this component; called whenever it or its parent changed."""
        raise NotImplementedError

    def set(self, **state: object) -> None:
        """Sets attributes and schedules a render (one batch for all changes of a frame)."""
        for name, value in state.items():
            setattr(self, name, value)
        self.update()

    def update(self) -> None:
        """Schedules a render after state changed by other means."""
        if self.owner is not None:
            self.owner.invalidate()

    def mounted(self) -> None:
        """Called once after the component's nodes were created."""

    def unmounted(self) -> None:
        """Called once after the component's nodes were destroyed."""


# --- convenience components with accessibility defaults (spec 23.4) -----------------------


def label(text: str, *, key: object = None, **props: object) -> Element:
    """A `text` node."""
    return h(ids.NodeType.TEXT, key=key, text=text, **props)


def button(text: str, *, key: object = None, **props: object) -> Element:
    """An activatable box with a caption; role `button` and the caption as its name."""
    props.setdefault("role", ids.Role.BUTTON)
    props.setdefault("label", text)
    props.setdefault("activatable", True)
    props.setdefault("focusable", ids.Focusable.TAB)
    props.setdefault("padding_left", 16.0)
    props.setdefault("padding_right", 16.0)
    props.setdefault("padding_top", 6.0)
    props.setdefault("padding_bottom", 6.0)
    return h(ids.NodeType.BOX, label(text), key=key, **props)


def text_field(*, key: object = None, **props: object) -> Element:
    """An `input`.

    Its `value` is written only when the app changes it, never mirrored back from
    `TEXT_CHANGED` (spec 23.4, 12.7).
    """
    return h(ids.NodeType.INPUT, key=key, **props)


def column(*children: Child, key: object = None, **props: object) -> Element:
    """A box laying its children out top to bottom."""
    props.setdefault("flex_direction", ids.FlexDirection.COLUMN)
    return h(ids.NodeType.BOX, *children, key=key, **props)


def row(*children: Child, key: object = None, **props: object) -> Element:
    """A box laying its children out left to right."""
    props.setdefault("flex_direction", ids.FlexDirection.ROW)
    return h(ids.NodeType.BOX, *children, key=key, **props)


# --- the reconciler ---------------------------------------------------------------------


@dataclass
class _Mounted:
    """What is on the core's side for one element."""

    element: Element | Component
    node: int = 0
    props: dict[str, Any] = field(default_factory=dict)
    events: int = 0
    children: list[_Mounted] = field(default_factory=list)
    component: Component | None = None
    rendered: _Mounted | None = None

    def node_id(self) -> int:
        """The core node of this element (a component's is its rendered root's)."""
        mounted = self
        while mounted.rendered is not None:
            mounted = mounted.rendered
        return mounted.node


def _kind(element: Element | Component) -> object:
    return type(element) if isinstance(element, Component) else element.type


def _key(element: Element | Component, index: int) -> object:
    # a component instance placed directly is the same child wherever it moves
    if isinstance(element, Component):
        return ("i", id(element))
    return ("#", index, _kind(element)) if element.key is None else ("k", element.key)


_SETTERS: dict[str, tuple[Callable[..., Batch], bool]] = {}


def _setter(name: str) -> tuple[Callable[..., Batch], bool]:
    """The layer 1 setter of property `name` and whether it takes `value=` by keyword."""
    found = _SETTERS.get(name)
    if found is None:
        function = getattr(Batch, f"set_{name}", None)
        if function is None or not hasattr(ids.Prop, name.upper()):
            msg = f"the schema has no property {name}"
            raise TypeError(msg)
        keyword = inspect.signature(function).parameters["value"].kind
        found = (function, keyword is inspect.Parameter.KEYWORD_ONLY)
        _SETTERS[name] = found
    return found


def _set(batch: Batch, node: int, name: str, value: object, state: int = 0) -> None:
    function, keyword = _setter(name)
    if keyword:
        function(batch, node, value=value, state=state)
    else:
        function(batch, node, value, state=state)


def _variants(value: object) -> Mapping[int, Any]:
    return value if isinstance(value, Variants) else {0: value}


def _lis(sequence: list[int]) -> set[int]:
    """Positions of a longest increasing subsequence; those children need no move."""
    tails: list[int] = []
    previous = [-1] * len(sequence)
    for i, value in enumerate(sequence):
        lo, hi = 0, len(tails)
        while lo < hi:
            mid = (lo + hi) // 2
            if sequence[tails[mid]] < value:
                lo = mid + 1
            else:
                hi = mid
        if lo > 0:
            previous[i] = tails[lo - 1]
        if lo == len(tails):
            tails.append(i)
        else:
            tails[lo] = i
    keep: set[int] = set()
    i = tails[-1] if tails else -1
    while i >= 0:
        keep.add(i)
        i = previous[i]
    return keep


class _Reconciler:
    """Writes the difference between the mounted tree and a new description into a batch."""

    def __init__(self, app: App) -> None:
        self.app = app
        self.batch = Batch()
        self.unmounted: list[Component] = []
        self.mounted: list[Component] = []

    def mount(self, element: Element | Component) -> _Mounted:
        """Creates the nodes of `element` (not yet attached)."""
        if isinstance(element, Element) and not isinstance(element.type, int):
            mounted = self.mount(self.app.instance(element))
            # the element, not the instance, carries the key for the next diff
            mounted.element = element
            return mounted
        if isinstance(element, Component):
            element.owner = self.app
            rendered = self.mount(element.render())
            self.mounted.append(element)
            return _Mounted(element, component=element, rendered=rendered)
        node = self.app.allocate()
        self.batch.create(node=node, a=element.type)
        mounted = _Mounted(element, node=node)
        self.update_node(mounted, element)
        for child in element.children:
            child_mounted = self.mount(child)
            self.batch.append(node=node, a=child_mounted.node_id())
            mounted.children.append(child_mounted)
        if element.type == ids.NodeType.WINDOW:
            self.batch.window_action(node=node, a=ids.WindowAction.SHOW)
        return mounted

    def update_node(self, mounted: _Mounted, element: Element) -> None:
        """Sets changed properties, resets removed ones, keeps the handler table current."""
        node = mounted.node
        old = mounted.props
        for name, value in element.props.items():
            if name == "events":
                continue
            before = old.get(name, _MISSING)
            if before is not _MISSING and before == value:
                continue
            new_states = _variants(value)
            for state, state_value in new_states.items():
                if before is _MISSING or _variants(before).get(state, _MISSING) != state_value:
                    _set(self.batch, node, name, state_value, state)
            if before is not _MISSING:
                for state in _variants(before):
                    if state not in new_states:
                        self.batch.reset(node=node, prop=ids.Prop[name.upper()], b=state)
        for name, before in old.items():
            if name not in element.props and name != "events":
                for state in _variants(before):
                    self.batch.reset(node=node, prop=ids.Prop[name.upper()], b=state)
        mounted.props = dict(element.props)
        # the handlers' events plus any the app asks for itself (spec 07 `events`)
        events = int(element.props.get("events", 0))
        for event in element.handlers:
            events |= _MASKS.get(event, 0)
        if events != mounted.events:
            self.batch.set_events(node, events)
        mounted.events = events
        self.app.handlers(node, element.handlers)
        mounted.element = element

    def patch(self, mounted: _Mounted, element: Element | Component) -> _Mounted:
        """`element` where `mounted` was: updated in place when kind and key match."""
        if isinstance(element, Element) and not isinstance(element.type, int):
            component = mounted.component
            if component is not None and type(component) is element.type:
                component.props = element.props
                mounted.element = element
                assert mounted.rendered is not None  # noqa: S101 - components always render
                mounted.rendered = self.patch(mounted.rendered, component.render())
                return mounted
            return self.replace(mounted, element)
        if isinstance(element, Component):
            if mounted.component is element:
                assert mounted.rendered is not None  # noqa: S101 - components always render
                mounted.rendered = self.patch(mounted.rendered, element.render())
                return mounted
            return self.replace(mounted, element)
        before = mounted.element
        if (
            mounted.component is not None
            or not isinstance(before, Element)
            or before.type != element.type
        ):
            return self.replace(mounted, element)
        self.update_node(mounted, element)
        mounted.children = self.children(mounted.node, mounted.children, element.children)
        return mounted

    def replace(self, mounted: _Mounted, element: Element | Component) -> _Mounted:
        """A new node for `element`; the old one goes once the new one stands in its place."""
        fresh = self.mount(element)
        self.unmount(mounted)
        return fresh

    def children(
        self, parent: int, old: list[_Mounted], new: tuple[Element | Component, ...]
    ) -> list[_Mounted]:
        """Keyed diffing of a child list (spec 23.4): kept nodes keep their identity."""
        by_key = {_key(m.element, i): (i, m) for i, m in enumerate(old)}
        result: list[_Mounted] = []
        old_index: list[int] = []
        used: set[int] = set()
        for i, element in enumerate(new):
            found = by_key.get(_key(element, i))
            if (
                found is not None
                and found[0] not in used
                and _kind(found[1].element) == _kind(element)
            ):
                index, before = found
                node = before.node_id()
                mounted = self.patch(before, element)
                used.add(index)
                # a component that rendered a new root counts as a new child
                old_index.append(index if mounted.node_id() == node else -1)
            else:
                mounted = self.mount(element)
                old_index.append(-1)
            result.append(mounted)
        for i, mounted in enumerate(old):
            if i not in used:
                self.unmount(mounted)
        if parent:
            kept = [i for i, index in enumerate(old_index) if index >= 0]
            stay = {kept[j] for j in _lis([old_index[i] for i in kept])}
            following = 0
            for i in range(len(result) - 1, -1, -1):
                node = result[i].node_id()
                if i not in stay:
                    # 0 appends at the end (spec 06: INSERT_BEFORE with reference 0)
                    self.batch.insert_before(node=parent, a=node, b=following)
                following = node
        return result

    def unmount(self, mounted: _Mounted) -> None:
        """Destroys the nodes of `mounted` (one DESTROY for the subtree) and forgets them."""
        self.batch.destroy(node=mounted.node_id())
        self.forget(mounted)

    def forget(self, mounted: _Mounted) -> None:
        if mounted.rendered is not None:
            self.forget(mounted.rendered)
        if mounted.component is not None:
            self.app.drop_instance(mounted.component)
            self.unmounted.append(mounted.component)
        if mounted.node:
            self.app.handlers(mounted.node, {})
            self.app.forget_node(mounted.node)
        for child in mounted.children:
            self.forget(child)


_MISSING = object()


def _is_window(mounted: _Mounted) -> bool:
    while mounted.rendered is not None:
        mounted = mounted.rendered
    element = mounted.element
    return isinstance(element, Element) and element.type == ids.NodeType.WINDOW


# --- the app -----------------------------------------------------------------------------


class App:
    """Runs a description in a Strata context: renders, submits, dispatches (spec 23.4).

    `root` is a component or a function returning the windows (an element or a list of
    them). Every frame the app reads the events, calls the handlers, and if anything called
    `invalidate` it renders once and submits the difference as one batch.
    """

    def __init__(
        self,
        app_id: str,
        app_name: str,
        root: Component | Callable[[], Element | Iterable[Element]],
        *,
        headless: bool = False,
        library: str | None = None,
        context: Context | HostContext | None = None,
        diagnostics: Diagnostics | None = None,
    ) -> None:
        """Creates the context (or uses `context`) and renders the first description.

        `diagnostics` surfaces the core's `DIAGNOSTIC` events (spec 24.2); by default they
        are logged to the logger `strata`, with command, node and property names in debug
        mode.
        """
        # spec 20.1: a HostContext swaps the transport, nothing else
        self.context: Context | HostContext = context or Context(
            app_id, app_name, headless=headless, library=library
        )
        self.diagnostics = diagnostics or Diagnostics()
        self._root = root
        # spec 05.2: after the wrap the allocator skips the IDs of nodes still alive
        self._live: set[int] = set()
        self._ids = IdAllocator(in_use=self._live.__contains__)
        self._handlers: dict[int, Mapping[int, Handler]] = {}
        self._instances: dict[tuple[int, object], Component] = {}
        self._queries = Queries()
        self._pending: list[Event] = []
        self._mounted: list[_Mounted] = []
        self._windows: set[int] = set()
        self._closed: set[int] = set()
        self._had_windows = False
        self._dirty = True
        self._stopped = False
        self._batch_ids = itertools.count(1)
        if isinstance(root, Component):
            root.owner = self
        self.render()
        if isinstance(root, Component):
            root.mounted()

    # -- IDs, handlers, instances

    def allocate(self) -> int:
        """A new node ID: monotonic and thread safe (spec 05.2, 23.3)."""
        node = self._ids.allocate()
        self._live.add(node)
        return node

    def handlers(self, node: int, table: Mapping[int, Handler]) -> None:
        """Sets the handlers of a node (empty removes them)."""
        if table:
            self._handlers[node] = table
        else:
            self._handlers.pop(node, None)

    def forget_node(self, node: int) -> None:
        """A node was destroyed."""
        self._live.discard(node)
        self._windows.discard(node)
        self._closed.discard(node)

    def instance(self, element: Element) -> Component:
        """A new component for an element of component type."""
        kind = element.type
        assert not isinstance(kind, int)  # noqa: S101 - callers check
        return kind(**element.props)

    def drop_instance(self, component: Component) -> None:
        """A component left the tree."""
        component.owner = None

    def find(self, key: object) -> int | None:
        """The node ID of the mounted element with this explicit key.

        The first in tree order; for queries and commands the description does not cover.
        """
        stack = list(reversed(self._mounted))
        while stack:
            mounted = stack.pop()
            element = mounted.element
            if isinstance(element, Element) and element.key is not None and element.key == key:
                return mounted.node_id()
            if mounted.rendered is not None:
                stack.append(mounted.rendered)
            stack.extend(reversed(mounted.children))
        return None

    def invalidate(self) -> None:
        """Renders again before the next frame (several calls, one render)."""
        self._dirty = True

    # -- rendering

    def _describe(self) -> tuple[Element | Component, ...]:
        root = self._root
        described = root.render() if isinstance(root, Component) else root()
        if isinstance(described, (Element, Component)):
            return (described,)
        return _flatten(described)

    def render(self) -> None:
        """Renders now and submits the difference as one batch (nothing when unchanged)."""
        self._dirty = False
        reconciler = _Reconciler(self)
        self._mounted = reconciler.children(0, self._mounted, self._describe())
        for mounted in self._mounted:
            if _is_window(mounted):
                self._windows.add(mounted.node_id())
                self._had_windows = True
        batch = reconciler.batch
        if batch.finish()[8:12] != b"\0\0\0\0":
            batch.batch_id = next(self._batch_ids)
            self._submit(batch)
        for component in reconciler.unmounted:
            component.unmounted()
        for component in reconciler.mounted:
            component.mounted()

    # -- queries (spec 09)

    def query(
        self, kind: int, node: int = 0, v: tuple[int, int, int, int] = (0, 0, 0, 0)
    ) -> Future[QueryResult]:
        """Sends `QUERY` now; the future gets the `QUERY_RESULT` during a later frame.

        A render still due goes first, so the query sees the nodes the description has now.
        """
        if self._dirty:
            self.render()
        batch = Batch(batch_id=next(self._batch_ids))
        future = self._queries.ask(batch, kind, node, v)
        self._submit(batch)
        return future

    def _submit(self, batch: Batch) -> None:
        self.diagnostics.sent(batch)
        self.context.submit(batch)

    def wait(self, future: Future[QueryResult], *, max_frames: int = 10_000) -> QueryResult:
        """Seemingly synchronous query (spec 09.2).

        Runs frames with timeout 0 until the answer; other events are kept and dispatched in
        the next frame.
        """
        frames = 0
        # in-process a frame with timeout 0 runs the core; over a transport the answer
        # travels, so a frame there may wait a little for it
        poll_ms = self.context.wait_poll_ms
        while not future.done():
            frames += 1
            if frames > max_frames:
                msg = f"no answer after {max_frames} frames"
                raise TimeoutError(msg)
            for event in self.context.frame(poll_ms):
                if not self._queries.answer(event):
                    self._pending.append(event)
        return future.result()

    # -- the event loop

    def dispatch(self, events: Iterable[Event]) -> None:
        """Calls the handlers of `events` (and earlier kept ones), then renders if needed."""
        queue = [*self._pending, *events]
        self._pending = []
        for i, event in enumerate(queue):
            if self._queries.answer(event):
                continue
            if event.type == ids.EventType.WINDOW_CLOSED and event.node in self._windows:
                self._closed.add(event.node)
            table = self._handlers.get(event.node)
            handler = table.get(event.type) if table else None
            try:
                # spec 24.2: logged, or raised in strict debug mode
                self.diagnostics.handle(event)
                if handler is not None:
                    handler(event)
            except BaseException:
                # the rest is still delivered, after what a wait in the handler kept
                self._pending += queue[i + 1 :]
                raise
        if self._dirty:
            self.render()
        # every window closed, or removed from the description
        if self._had_windows and self._windows <= self._closed:
            self.quit()

    def step(self, timeout_ms: int = 0) -> None:
        """One frame: waits up to `timeout_ms` (-1: for an event), dispatches, renders.

        Events a `wait` kept are due now, so the frame does not wait then.
        """
        self.dispatch(self.context.frame(0 if self._pending else timeout_ms))

    def run(self) -> None:
        """Runs until `quit` or until every window is closed (blocking).

        After an earlier `quit`, or with every window already gone, it returns at once.
        """
        while not self._stopped:
            self.step(-1)

    async def run_async(self) -> None:
        """Runs inside `asyncio` (spec 23.6).

        Frames wait at most until the next due timer of the loop (at most 16 ms), then the
        loop gets one pass.
        """
        loop = asyncio.get_running_loop()
        while not self._stopped:
            self.step(_asyncio_timeout(loop))
            await asyncio.sleep(0)

    async def query_async(
        self, kind: int, node: int = 0, v: tuple[int, int, int, int] = (0, 0, 0, 0)
    ) -> QueryResult:
        """`query` for `run_async`: the answer arrives while `run_async` keeps running."""
        return await asyncio.wrap_future(self.query(kind, node, v))

    def quit(self) -> None:
        """Ends `run` or `run_async` after the current frame, or makes a later one return."""
        self._stopped = True

    def close(self) -> None:
        """Shuts the context down."""
        self.context.close()

    def __enter__(self) -> App:
        """The app itself."""
        return self

    def __exit__(self, *_: object) -> None:
        """Closes the context."""
        self.close()


def _asyncio_timeout(loop: asyncio.AbstractEventLoop) -> int:
    """Milliseconds until the loop has something to do, between 0 and 16.

    CPython's loops keep their ready callbacks and timers in `_ready` and `_scheduled`; other
    loops get the full 16 ms.
    """
    if getattr(loop, "_ready", None):
        return 0
    scheduled = getattr(loop, "_scheduled", None)
    if scheduled:
        due = (scheduled[0].when() - loop.time()) * 1000
        return max(0, min(_FRAME_MS, int(due)))
    return _FRAME_MS
