"""The socket transport (spec 20.1 to 20.3): a context in a `strata-host` process.

`HostContext` has the methods of `strata.app.Context` (`submit`, `frame`, `close`), so layer 1
and layer 2 work unchanged on top of it; only the transport is swapped (spec 20.1).

    HostContext("dev.example.app", "Example")                       # strata-host --listen stdio
    HostContext("dev.example.app", "Example", address="tcp://127.0.0.1:8765", token="...")
"""

from __future__ import annotations

import contextlib
import json
import os
import queue
import socket
import struct
import subprocess
import threading
from typing import IO, TYPE_CHECKING, cast

from strata._generated import ffi, ids
from strata._generated.reader import read_events
from strata.app import HEADLESS, StrataError

if TYPE_CHECKING:
    from strata._generated.reader import Event
    from strata._generated.writer import Batch

__all__ = ["HostContext"]

# spec 20.3 message kinds
_HELLO, _HELLO_ACK, _COMMANDS, _EVENTS, _PING, _PONG, _CLOSE = range(1, 8)
_HEAD = struct.Struct("<IB3x")
_MORE = 1 << 0
_PROTOCOL = 1
# a frame with MORE is followed by the rest right away; this only bounds a dead host
_MORE_WAIT_S = 10.0
_HELLO_S = 10.0


class _Closed:
    """Put into the event queue when the connection ends."""

    def __init__(self, reason: str) -> None:
        self.reason = reason


def _read_exact(stream: IO[bytes], size: int) -> bytes | None:
    data = b""
    while len(data) < size:
        chunk = stream.read(size - len(data))
        if not chunk:
            return None
        data += chunk
    return data


class HostContext:
    """A Strata context in `strata-host`, over stdio (a child process) or TCP (spec 20.2)."""

    wait_poll_ms = 10
    """One frame of a seemingly synchronous query waits this long for the answer to travel."""

    def __init__(
        self,
        app_id: str,
        app_name: str,
        *,
        headless: bool = False,
        address: str | None = None,
        token: str | None = None,
        host: str | None = None,
    ) -> None:
        """Starts `strata-host --listen stdio` (or connects to `address`) and says HELLO.

        `host` is the executable, by default `STRATA_HOST` or `strata-host` on the PATH.
        """
        self._process: subprocess.Popen[bytes] | None = None
        self._socket: socket.socket | None = None
        if address is None:
            executable = host or os.environ.get("STRATA_HOST") or "strata-host"
            self._process = subprocess.Popen(  # noqa: S603 - the app chose the executable
                [executable, "--listen", "stdio"],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
            )
            assert self._process.stdin is not None  # noqa: S101 - piped above
            assert self._process.stdout is not None  # noqa: S101 - piped above
            self._out: IO[bytes] = self._process.stdin
            self._in: IO[bytes] = self._process.stdout
        else:
            if not address.startswith("tcp://"):
                msg = f"{address}: only tcp:// addresses are supported"
                raise ValueError(msg)
            hostname, _, port = address[len("tcp://") :].rpartition(":")
            # the handshake may not hang on a host that does not answer
            self._socket = socket.create_connection((hostname, int(port)), timeout=_HELLO_S)
            # spec 20.3: TCP_NODELAY
            self._socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            self._out = self._socket.makefile("wb")
            self._in = self._socket.makefile("rb")
        self._lock = threading.Lock()
        self._queue: queue.Queue[bytes | _Closed] = queue.Queue()
        hello = {
            "protocol": _PROTOCOL,
            "format_version": ids.FORMAT_VERSION,
            "schema_version": ids.SCHEMA_VERSION,
            "token": token,
            "client": "strata-python",
            "config": {
                "app_id": app_id,
                "app_name": app_name,
                "flags": HEADLESS if headless else 0,
            },
        }
        try:
            self._send(_HELLO, json.dumps(hello).encode())
            answer = self._receive()
            ack = json.loads(answer[1]) if answer is not None and answer[0] == _HELLO_ACK else {}
        except (OSError, ValueError) as error:
            self.close()
            msg = f"strata-host did not answer HELLO: {error}"
            raise StrataError(msg) from error
        if not isinstance(ack, dict) or not ack.get("ok"):
            self.close()
            reason = ack.get("error") if isinstance(ack, dict) else None
            msg = f"strata-host refused: {reason or 'no HELLO_ACK'}"
            raise StrataError(msg)
        found = cast("dict[str, object]", ack).get("schema_version")
        try:
            # spec 20.3: the host connects anyway and warns; spec 25.4 refuses before 1.0
            if isinstance(found, str):
                ffi.check_schema_version(found, "strata-host")
        except ffi.VersionError:
            self.close()
            raise
        if self._socket is not None:
            self._socket.settimeout(None)
        self.warning: str | None = ack.get("warning")
        threading.Thread(target=self._read_loop, daemon=True).start()

    def _send(self, kind: int, payload: bytes) -> None:
        with self._lock:
            self._out.write(_HEAD.pack(len(payload) + 4, kind) + payload)
            self._out.flush()

    def _receive(self) -> tuple[int, bytes] | None:
        head = _read_exact(self._in, _HEAD.size)
        if head is None:
            return None
        length, kind = _HEAD.unpack(head)
        payload = _read_exact(self._in, length - 4)
        return None if payload is None else (kind, payload)

    def _read_loop(self) -> None:
        reason = "the connection ended"
        try:
            while (message := self._receive()) is not None:
                kind, payload = message
                if kind == _EVENTS:
                    self._queue.put(payload)
                elif kind == _PING:
                    self._send(_PONG, b"")
                elif kind == _CLOSE:
                    reason = payload.decode(errors="replace")
                    break
        except (OSError, ValueError) as error:
            # ValueError: the stream was closed under the reader
            reason = str(error)
        self._queue.put(_Closed(reason))

    def _next(self, timeout: float | None) -> bytes | None:
        try:
            item = self._queue.get(timeout=timeout) if timeout != 0 else self._queue.get_nowait()
        except queue.Empty:
            return None
        if isinstance(item, _Closed):
            # later calls see the end too
            self._queue.put(item)
            msg = f"strata-host closed the connection: {item.reason}"
            raise StrataError(msg)
        return item

    def submit(self, batch: Batch) -> None:
        """Sends a batch (spec 20.3 `COMMANDS`; any thread)."""
        try:
            self._send(_COMMANDS, batch.finish())
        except (OSError, ValueError) as error:
            msg = f"strata-host is gone: {error}"
            raise StrataError(msg) from error

    def frame(self, timeout_ms: int = -1) -> list[Event]:
        """The events of the host's next frame (`-1` waits for them), like `Context.frame`."""
        timeout = None if timeout_ms < 0 else timeout_ms / 1000
        decoded: list[Event] = []
        while True:
            buffer = self._next(timeout)
            if buffer is None:
                return decoded
            flags, events = read_events(buffer)
            decoded += events
            if not flags & _MORE:
                return decoded
            timeout = _MORE_WAIT_S

    def close(self) -> None:
        """Says CLOSE and ends the connection; the host closes the context's windows."""
        with contextlib.suppress(OSError, ValueError):
            self._send(_CLOSE, b"done")
        with contextlib.suppress(OSError):
            self._out.close()
        # end the other side first: closing a reader blocked in read waits for its lock
        if self._process is not None:
            try:
                self._process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self._process.kill()
                self._process.wait()
        if self._socket is not None:
            with contextlib.suppress(OSError):
                self._socket.shutdown(socket.SHUT_RDWR)
        with contextlib.suppress(OSError):
            self._in.close()
        if self._socket is not None:
            self._socket.close()

    def __enter__(self) -> HostContext:
        """The context itself."""
        return self

    def __exit__(self, *_: object) -> None:
        """Closes the connection."""
        self.close()
