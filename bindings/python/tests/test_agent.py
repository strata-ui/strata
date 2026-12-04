"""The agent endpoint end to end (spec 18.7): an app with `agent_access true`, a client on the
named pipe or Unix socket, JSON-RPC lines both ways while the app runs its frames.

Runs when `STRATA_LIBRARY` names a built core.
"""

from __future__ import annotations

import json
import os
import pathlib
import queue
import sys
import threading
import time
import unittest
from typing import IO, Any, cast

from strata import Batch, ids
from strata.app import Context

APP_ID = "dev.strata.tests.agent"


def _address() -> str:
    name = f"{APP_ID}-{os.getpid()}"
    if sys.platform == "win32":
        return rf"\\.\pipe\strata-{name}"
    base = (
        pathlib.Path.home() / "Library" / "Caches"
        if sys.platform == "darwin"
        else pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/nonexistent"))
    )
    return str(base / "strata" / f"{name}.sock")


def _connect(address: str, ctx: Context) -> IO[bytes]:
    """Connects once the endpoint exists; frames keep running meanwhile."""
    deadline = time.monotonic() + 5
    while True:
        ctx.frame(0)
        try:
            if sys.platform == "win32":
                return open(address, "r+b", buffering=0)  # noqa: PTH123 - a pipe
            import socket  # noqa: PLC0415 - Unix only

            client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            client.connect(address)
            # a SocketIO is a binary stream, which the stubs do not say
            return cast("IO[bytes]", client.makefile("rwb", buffering=0))
        except OSError:
            if time.monotonic() > deadline:
                raise
            time.sleep(0.02)


def test_an_agent_reads_the_tree_and_presses_a_button() -> None:
    """hello, tree.find by test_id, node.action click, and the ACTIVATE with source agent."""
    if not os.environ.get("STRATA_LIBRARY"):
        msg = "STRATA_LIBRARY is not set"
        raise unittest.SkipTest(msg)
    if sys.platform not in ("win32", "darwin") and "XDG_RUNTIME_DIR" not in os.environ:
        msg = "no XDG_RUNTIME_DIR for the socket"
        raise unittest.SkipTest(msg)
    with Context(APP_ID, "Agent test", headless=True) as ctx:
        batch = Batch(batch_id=1)
        batch.create(node=1, a=ids.NodeType.WINDOW)
        batch.create(node=2, a=ids.NodeType.BOX)
        batch.set_role(2, ids.Role.BUTTON)
        batch.set_label(2, "Save")
        batch.set_test_id(2, "save")
        batch.set_activatable(2, value=True)
        batch.set_width(2, 60.0)
        batch.set_height(2, 30.0)
        batch.append(node=1, a=2)
        batch.set_agent_access(ids.APP_NODE_ID, ids.Checked.TRUE)
        batch.window_action(node=1, a=ids.WindowAction.SHOW)
        ctx.submit(batch)
        events: list[Any] = []
        events += ctx.frame(0)
        pipe = _connect(_address(), ctx)
        requests: queue.Queue[bytes | None] = queue.Queue()
        lines: queue.Queue[bytes] = queue.Queue()

        def client() -> None:
            # one request, then its answer: a pipe opened without overlapped I/O would hold a
            # write behind a pending read, so the client never does both at once
            while (request := requests.get()) is not None:
                pipe.write(request)
                lines.put(pipe.readline())

        threading.Thread(target=client, daemon=True).start()

        def call(request_id: int, method: str, params: dict[str, Any]) -> dict[str, Any]:
            body = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}
            requests.put(json.dumps(body).encode() + b"\n")
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                # the app keeps running its frames, which answer the endpoint
                events.extend(ctx.frame(0))
                try:
                    answer: dict[str, Any] = json.loads(lines.get(timeout=0.01))
                except queue.Empty:
                    continue
                if answer.get("id") == request_id:
                    return answer
            raise AssertionError(method)

        try:
            hello = call(1, "strata.hello", {"client": "test", "version": "1"})
            assert hello["result"]["app_id"] == APP_ID
            found = call(2, "tree.find", {"test_id": "save"})
            assert [n["id"] for n in found["result"]] == [2]
            pressed = call(3, "node.action", {"id": 2, "action": "click"})
            assert pressed["result"] is True
            for _ in range(10):
                events.extend(ctx.frame(0))
            assert any(
                e.type == ids.EventType.ACTIVATE and e.node == 2 and e.a == ids.ActivateSource.AGENT
                for e in events
            )
        finally:
            requests.put(None)
            pipe.close()


def test_strata_mcp_operates_the_app() -> None:
    """Spec 27.4 `strata-mcp`: an MCP client lists the app, finds a node and presses it."""
    mcp = os.environ.get("STRATA_MCP")
    if not (mcp and os.environ.get("STRATA_LIBRARY")):
        msg = "STRATA_MCP and STRATA_LIBRARY are needed"
        raise unittest.SkipTest(msg)
    if sys.platform not in ("win32", "darwin") and "XDG_RUNTIME_DIR" not in os.environ:
        msg = "no XDG_RUNTIME_DIR for the socket"
        raise unittest.SkipTest(msg)
    import subprocess  # noqa: PLC0415 - only this test starts a process

    with Context(APP_ID, "Agent test", headless=True) as ctx:
        batch = Batch(batch_id=1)
        batch.create(node=1, a=ids.NodeType.WINDOW)
        batch.create(node=2, a=ids.NodeType.BOX)
        batch.set_role(2, ids.Role.BUTTON)
        batch.set_label(2, "Save")
        batch.set_test_id(2, "save")
        batch.set_activatable(2, value=True)
        batch.append(node=1, a=2)
        batch.set_agent_access(ids.APP_NODE_ID, ids.Checked.TRUE)
        batch.window_action(node=1, a=ids.WindowAction.SHOW)
        ctx.submit(batch)
        events: list[Any] = list(ctx.frame(0))
        server = subprocess.Popen(  # noqa: S603 - the built tool under test
            [mcp], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        )
        assert server.stdin is not None
        assert server.stdout is not None
        stdout = server.stdout
        answers: queue.Queue[dict[str, Any]] = queue.Queue()
        threading.Thread(
            target=lambda: [answers.put(json.loads(line)) for line in iter(stdout.readline, b"")],
            daemon=True,
        ).start()

        def call(request_id: int, method: str, params: dict[str, Any]) -> dict[str, Any]:
            assert server.stdin is not None
            body = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}
            server.stdin.write(json.dumps(body).encode() + b"\n")
            server.stdin.flush()
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                # the app answers its endpoint inside its frames
                events.extend(ctx.frame(0))
                try:
                    answer = answers.get(timeout=0.01)
                except queue.Empty:
                    continue
                if answer.get("id") == request_id:
                    return answer
            raise AssertionError(method)

        def tool(request_id: int, name: str, arguments: dict[str, Any]) -> Any:
            result = call(request_id, "tools/call", {"name": name, "arguments": arguments})
            assert not result["result"]["isError"], result
            return json.loads(result["result"]["content"][0]["text"])

        try:
            call(1, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}})
            apps = tool(2, "list_apps", {})
            mine = [a for a in apps if a.get("app_id") == APP_ID]
            assert len(mine) == 1, apps
            app = mine[0]["app"]
            found = tool(3, "find_nodes", {"app": app, "test_id": "save"})
            assert [n["id"] for n in found] == [2]
            assert tool(4, "act", {"app": app, "id": 2, "action": "click"}) is True
            for _ in range(10):
                events.extend(ctx.frame(0))
            assert any(
                e.type == ids.EventType.ACTIVATE and e.a == ids.ActivateSource.AGENT for e in events
            )
        finally:
            server.stdin.close()
            server.wait(timeout=10)


def test_mixed_access_refuses_when_nobody_can_be_asked() -> None:
    """`agent_access mixed` asks the user for every connection (spec 18.7); a headless app
    cannot ask, so the endpoint lets nobody in: the connection ends without an answer."""
    if not os.environ.get("STRATA_LIBRARY"):
        msg = "STRATA_LIBRARY is not set"
        raise unittest.SkipTest(msg)
    if sys.platform not in ("win32", "darwin") and "XDG_RUNTIME_DIR" not in os.environ:
        msg = "no XDG_RUNTIME_DIR for the socket"
        raise unittest.SkipTest(msg)
    with Context(APP_ID, "Agent test", headless=True) as ctx:
        batch = Batch(batch_id=1)
        batch.create(node=1, a=ids.NodeType.WINDOW)
        batch.set_agent_access(ids.APP_NODE_ID, ids.Checked.MIXED)
        batch.window_action(node=1, a=ids.WindowAction.SHOW)
        ctx.submit(batch)
        ctx.frame(0)
        pipe = _connect(_address(), ctx)
        ended: queue.Queue[bytes] = queue.Queue()

        def client() -> None:
            try:
                pipe.write(b'{"jsonrpc":"2.0","id":1,"method":"strata.hello","params":{}}\n')
                ended.put(pipe.readline())
            except OSError:
                ended.put(b"")

        threading.Thread(target=client, daemon=True).start()
        try:
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                ctx.frame(0)
                try:
                    line = ended.get(timeout=0.01)
                except queue.Empty:
                    continue
                assert line == b"", line
                return
            msg = "the connection stayed open"
            raise AssertionError(msg)
        finally:
            pipe.close()
