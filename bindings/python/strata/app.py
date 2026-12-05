"""A thin context on top of layer 0 (spec 23.4): init, submit, frame, shutdown.

Layer 2 builds on it (`strata.ui`). The core never calls into Python (rule N1): `frame`
returns the events and the app reacts to them.
"""

from __future__ import annotations

import ctypes
from typing import TYPE_CHECKING

from strata._generated import ffi, ids
from strata._generated.ffi import StrataError
from strata._generated.reader import read_events

if TYPE_CHECKING:
    from strata._generated.reader import Event
    from strata._generated.writer import Batch

# StrataInitFlags (spec 02.1) and the event buffer flags (spec 03.2) are not in the schema yet
# (docs/implementation-status.md); these mirror the spec until they are generated.
HEADLESS = 1 << 1
EMBEDDED = 1 << 2
_MORE = 1 << 0

_EVENT_BUFFER = 1 << 20
# an event larger than the buffer stays queued (spec 02.2); the buffer grows up to this size
_MAX_EVENT_BUFFER = 256 << 20
_INVALID_ARGUMENT = -1

__all__ = ["EMBEDDED", "HEADLESS", "Context", "StrataError"]


class Context:
    """One Strata context. Create it on the thread that runs `frame` (the UI thread)."""

    wait_poll_ms = 0
    """How long one frame of a seemingly synchronous query waits (spec 09.2: 0 in-process)."""

    def __init__(
        self,
        app_id: str,
        app_name: str,
        *,
        headless: bool = False,
        embedded: bool = False,
        library: str | None = None,
    ) -> None:
        """Loads the core and calls `strata_init`; `embedded` lets a host drive it (spec 19)."""
        self._lib = ffi.load(library)
        config = ffi.StrataConfig()
        config.struct_size = ctypes.sizeof(ffi.StrataConfig)
        config.abi_version = ids.ABI_VERSION
        config.flags = (HEADLESS if headless else 0) | (EMBEDDED if embedded else 0)
        config.app_id = app_id.encode()
        config.app_name = app_name.encode()
        self._handle = ctypes.c_void_p()
        code = self._lib.strata_init(ctypes.byref(config), ctypes.byref(self._handle))
        if code == ffi.UNSUPPORTED_VERSION:
            raise ffi.VersionError(ffi.error_text("strata_init", code))
        if code != 0:
            raise StrataError(ffi.error_text("strata_init", code))
        self._events = ctypes.create_string_buffer(_EVENT_BUFFER)
        self._written = ctypes.c_size_t()

    @property
    def library(self) -> ctypes.CDLL:
        """The loaded core, for adapters that call it themselves (spec 19.8)."""
        return self._lib

    @property
    def handle(self) -> ctypes.c_void_p:
        """The `StrataContext*`, for adapters (spec 19.8)."""
        return self._handle

    def submit(self, batch: Batch) -> None:
        """Queues a batch (any thread)."""
        data = batch.finish()
        code = self._lib.strata_submit(self._handle, data, len(data))
        if code == ffi.UNSUPPORTED_VERSION:
            raise ffi.VersionError(ffi.error_text("strata_submit", code))
        if code != 0:
            raise StrataError(ffi.error_text("strata_submit", code))

    def frame(self, timeout_ms: int = -1) -> list[Event]:
        """Runs a frame and returns its events (`-1` waits for at least one).

        While the core reports more waiting events (`MORE`, spec 03.2) it is called again
        with timeout 0, so one call returns all of them.
        """
        decoded: list[Event] = []
        while True:
            events = self._events
            code = self._lib.strata_frame(
                self._handle, timeout_ms, events, len(events), ctypes.byref(self._written)
            )
            if code == _INVALID_ARGUMENT and len(events) < _MAX_EVENT_BUFFER:
                self._events = ctypes.create_string_buffer(len(events) * 2)
                timeout_ms = 0
                continue
            if code < 0:
                raise StrataError(ffi.error_text("strata_frame", code))
            flags, batch = read_events(ctypes.string_at(events, self._written.value))
            decoded += batch
            if not flags & _MORE:
                return decoded
            timeout_ms = 0

    def close(self) -> None:
        """Shuts the context down and closes its windows."""
        if self._handle:
            self._lib.strata_shutdown(self._handle)
            self._handle = ctypes.c_void_p()

    def __enter__(self) -> Context:
        """The context itself."""
        return self

    def __exit__(self, *_: object) -> None:
        """Closes the context."""
        self.close()
