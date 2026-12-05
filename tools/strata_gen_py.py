"""Python backend of strata-gen, layer 1 beyond writer and reader (spec 23.3, 23.6, 24.2).

Typed event classes, sub-format encoders, ID allocation, queries as futures and the
surfacing of diagnostics. Imported by tools/strata_gen.py; kept apart so each backend part
stays reviewable.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import strata_gen_events as events
import strata_gen_py_formats

if TYPE_CHECKING:
    import schema_tool


def pascal(name: str) -> str:
    """`TEXT_CHANGED` as `TextChanged` (spec 23.5)."""
    return "".join(part[:1].upper() + part[1:] for part in name.lower().split("_") if part)


def _sentence(text: str) -> str:
    """A docstring sentence: capitalized, ending with punctuation."""
    text = text.strip().replace('"""', "'''").replace("\\", "/")
    text = text[:1].upper() + text[1:]
    return text if not text or text[-1] in ".?!" else text + "."


_FLOATS_HINT = {2: "tuple[float, float]", 3: "tuple[float, float, float]"}


def _getter(f: events.Field) -> tuple[str, str]:
    """Return type and expression of a field's property."""
    if f.kind == "int":
        return "int", f"self.v[{f.index}]" if f.source == "v" else f"self.{f.source}"
    if f.kind == "bits":
        return "int", f"(self.{f.source} >> {f.shift}) & 0x{f.mask:X}"
    if f.kind == "u64":
        return "int", "self.a | self.b << 32"
    if f.kind == "float":
        return "float", f"_f32(self.v[{f.index}])"
    if f.kind == "floats":
        hint = _FLOATS_HINT.get(f.count, "tuple[float, float, float, float]")
        words = ", ".join(f"_f32(self.v[{f.index + i}])" for i in range(f.count))
        return hint, f"({words})"
    if f.kind == "text":
        return "str", "_text(self.data)"
    return "list[str]", "_strings(self.data)"


def py_events(schema: schema_tool.Schema) -> str:
    """Typed event classes (spec 23.3, 23.5) and the table `read_events` builds them from."""
    out = [
        "",
        "",
        "def _f32(word: int) -> float:",
        "    return _F32_1.unpack(_U32_1.pack(word))[0]",
        "",
        "",
        "def _text(data: bytes | None) -> str:",
        '    return data.decode(errors="replace") if data else ""',
        "",
        "",
        "def _strings(data: bytes | None) -> list[str]:",
        '    """Decodes a StringList (spec 04.4); a malformed one raises ReadError."""',
        "    if not data:",
        "        return []",
        "    out: list[str] = []",
        "    try:",
        "        (count,) = _U32_1.unpack_from(data)",
        "        at = 4",
        "        for _ in range(count):",
        "            (size,) = _U32_1.unpack_from(data, at)",
        "            if at + 4 + size > len(data):",
        '                msg = "StringList entry outside its data"',
        "                raise ReadError(msg)",
        '            out.append(data[at + 4 : at + 4 + size].decode(errors="replace"))',
        "            at += 4 + size + (-size % 4)",
        "    except struct.error as error:",
        '        msg = "malformed StringList"',
        "        raise ReadError(msg) from error",
        "    return out",
    ]
    table: list[str] = []
    for e in schema.entries("events"):
        cls = pascal(e.name)
        table.append(f"    0x{e.id:04X}: {cls},")
        out += ["", "", f"class {cls}(Event):"]
        out.append(f'    """`{e.name}`: {_sentence(e.fields.get("doc", ""))}"""')
        out += ["", "    __slots__ = ()"]
        for f in events.fields(e):
            hint, expr = _getter(f)
            out += ["", "    @property", f"    def {f.name}(self) -> {hint}:"]
            out.append(f'        """{_sentence(f.doc)}"""')
            out.append(f"        return {expr}")
    out += ["", "", "_CLASSES: dict[int, type[Event]] = {", *table, "}"]
    return "\n".join(out) + "\n"


QUERIES = r'''
"""Layer 1 queries (spec 09, 23.3): `ask` writes `QUERY`, the future gets the answer.

Thread safe: a query may be asked on any thread; the UI thread hands the events of each
frame to `answer`. Request IDs count up from 1 and wrap after 2**32 - 1, skipping the IDs
still waiting for an answer.
"""

from __future__ import annotations

import threading
from concurrent.futures import Future
from typing import TYPE_CHECKING

from strata._generated.reader import QueryResult

if TYPE_CHECKING:
    from strata._generated.reader import Event
    from strata._generated.writer import Batch

_LAST_REQUEST = 0xFFFFFFFF


class Queries:
    """Open queries by request ID."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._next = 1
        self._open: dict[int, Future[QueryResult]] = {}

    def ask(
        self, batch: Batch, kind: int, node: int = 0, v: tuple[int, int, int, int] = (0, 0, 0, 0)
    ) -> Future[QueryResult]:
        """Writes `QUERY` into `batch` (the app submits it) and returns the future answer."""
        future: Future[QueryResult] = Future()
        with self._lock:
            if len(self._open) > _LAST_REQUEST:
                msg = "every request ID is waiting for an answer"
                raise RuntimeError(msg)
            while self._next in self._open:
                self._next = (self._next + 1) & _LAST_REQUEST
            request = self._next
            self._next = (self._next + 1) & _LAST_REQUEST
            self._open[request] = future
        try:
            batch.query(node=node, a=kind, b=request, v=v)
        except BaseException:
            # a record that could not be written leaves no open query behind
            with self._lock:
                del self._open[request]
            raise
        return future

    def answer(self, event: Event) -> bool:
        """Fulfills the query `event` answers; whether it did (the event is used up)."""
        if not isinstance(event, QueryResult):
            return False
        with self._lock:
            future = self._open.pop(event.request_id, None)
        if future is None:
            return False
        future.set_result(event)
        return True

    def fail(self, error: BaseException) -> None:
        """Fails every open query, e.g. when the context or the connection ended."""
        with self._lock:
            waiting = list(self._open.values())
            self._open.clear()
        for future in waiting:
            future.set_exception(error)

    @property
    def pending(self) -> int:
        """The number of queries without an answer yet."""
        with self._lock:
            return len(self._open)
'''

ALLOCATOR = r'''
"""Layer 1 ID allocation (spec 05.2, 23.3): monotonic and thread safe.

IDs count up through the app range of the schema. An ID is used again only after the whole
range has been handed out once (D-004), so a late event never meets a new node; after that
wrap `in_use` (when given) skips the IDs still alive.
"""

from __future__ import annotations

import threading
from typing import TYPE_CHECKING

from strata._generated import ids

if TYPE_CHECKING:
    from collections.abc import Callable


class IdAllocator:
    """Hands out node or resource IDs in increasing order."""

    def __init__(
        self,
        first: int = ids.APP_ID_FIRST,
        last: int = ids.APP_ID_LAST,
        *,
        in_use: Callable[[int], bool] | None = None,
    ) -> None:
        if not 0 < first <= last:
            msg = f"invalid ID range {first}..{last}"
            raise ValueError(msg)
        self._lock = threading.Lock()
        self._first = first
        self._last = last
        self._next = first
        self._wrapped = False
        self._in_use = in_use

    @property
    def wrapped(self) -> bool:
        """Whether the whole range was handed out once and IDs are used again."""
        return self._wrapped

    def allocate(self) -> int:
        """The next ID."""
        with self._lock:
            for _ in range(self._last - self._first + 1):
                node = self._next
                reuse = self._wrapped
                if node == self._last:
                    self._next = self._first
                    self._wrapped = True
                else:
                    self._next = node + 1
                if not reuse or self._in_use is None or not self._in_use(node):
                    return node
        msg = "every ID of the range is in use"
        raise RuntimeError(msg)
'''

DIAGNOSTICS = r'''
"""Layer 1 diagnostics (spec 24.2): `DIAGNOSTIC` events surfaced with schema names.

In debug mode (`__debug__`, the default of CPython without `-O`) the batches sent are
remembered (`sent`, the last `keep` of them), so a diagnostic names the command, the node and
the property; `strict` turns error diagnostics into `DiagnosticError`. In release mode
diagnostics are only logged, with the names the event itself carries.
"""

from __future__ import annotations

import logging
from collections import OrderedDict
from typing import TYPE_CHECKING

from strata._generated import ids
from strata._generated.reader import Diagnostic

if TYPE_CHECKING:
    from enum import IntEnum

    from strata._generated.reader import Event
    from strata._generated.writer import Batch

_PROPERTY_NAMES = {prop: name for name, (prop, _) in ids.PROPERTIES.items()}
_LEVELS: dict[int, int] = {
    ids.Severity.INFO: logging.INFO,
    ids.Severity.WARNING: logging.WARNING,
    ids.Severity.ERROR: logging.ERROR,
}


def _name(enum: type[IntEnum], value: int) -> str:
    try:
        return enum(value).name
    except ValueError:
        return f"0x{value:X}"


class DiagnosticError(RuntimeError):
    """An error diagnostic in strict debug mode; `event` is the `DIAGNOSTIC`."""

    def __init__(self, message: str, event: Diagnostic) -> None:
        super().__init__(message)
        self.event = event


class Diagnostics:
    """Turns `DIAGNOSTIC` events into log records (or exceptions)."""

    def __init__(
        self,
        *,
        debug: bool = __debug__,
        strict: bool = False,
        keep: int = 16,
        logger: logging.Logger | None = None,
    ) -> None:
        self.debug = debug
        self.strict = strict
        self.logger = logger or logging.getLogger("strata")
        self._keep = keep
        self._batches: OrderedDict[int, list[tuple[int, int]]] = OrderedDict()

    def sent(self, batch: Batch) -> None:
        """Remembers the commands of a batch before it is submitted (debug mode only)."""
        if not self.debug or self._keep <= 0:
            return
        self._batches[batch.batch_id] = batch.commands()
        self._batches.move_to_end(batch.batch_id)
        while len(self._batches) > self._keep:
            self._batches.popitem(last=False)

    def describe(self, event: Diagnostic) -> str:
        """The diagnostic in words: severity, code, command, node, property and message."""
        parts = [
            f"{_name(ids.Severity, event.severity).lower()} "
            f"{_name(ids.Diagnostic, event.diagnostic_code)}: "
            f"command {event.command_index} {_name(ids.Op, event.opcode)} "
            f"of batch {event.batch_id}"
        ]
        if event.node:
            parts.append(f"node {event.node}")
        commands = self._batches.get(event.batch_id)
        if commands is not None and event.command_index < len(commands):
            _, prop = commands[event.command_index]
            if prop:
                parts.append(f"property {_PROPERTY_NAMES.get(prop, f'0x{prop:04X}')}")
        text = ", ".join(parts)
        return f"{text}: {event.message}" if event.message else text

    def handle(self, event: Event) -> bool:
        """Logs a diagnostic (or raises in strict debug mode); whether `event` was one."""
        if not isinstance(event, Diagnostic):
            return False
        text = self.describe(event)
        if self.debug and self.strict and event.severity == ids.Severity.ERROR:
            raise DiagnosticError(text, event)
        self.logger.log(_LEVELS.get(event.severity, logging.ERROR), "%s", text)
        return True
'''


def files(head: str) -> dict[str, str]:
    """The layer 1 files beyond writer and reader; `head` is the generated header."""
    return {
        "formats.py": head + strata_gen_py_formats.FORMATS,
        "queries.py": head + QUERIES,
        "allocator.py": head + ALLOCATOR,
        "diagnostics.py": head + DIAGNOSTICS,
    }
