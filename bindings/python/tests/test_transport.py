"""Layers 1 and 2 over `strata-host` (spec 20.1 to 20.3): only the transport changes.

Runs when `STRATA_HOST` names a built `strata-host`.
"""

from __future__ import annotations

import os
import pathlib
import re
import secrets
import struct
import subprocess
import tempfile
import unittest

from strata import ids
from strata._generated.writer import Batch
from strata.app import StrataError
from strata.transport import HostContext
from strata.ui import App, Element, button, h, label

APP_ID = "dev.strata.tests.transport"


def _host() -> str:
    host = os.environ.get("STRATA_HOST")
    if not host:
        msg = "STRATA_HOST is not set"
        raise unittest.SkipTest(msg)
    return host


def test_layer_2_runs_unchanged_over_stdio() -> None:
    """A counter clicked through HOST_POINTER over the host, as in-process."""
    host = _host()
    count = [0]
    apps: list[App] = []

    def plus(_: object) -> None:
        count[0] += 1
        apps[0].invalidate()

    def describe() -> Element:
        return h(ids.NodeType.WINDOW, key="window")(
            label(str(count[0]), key="count"),
            button("+1", key="plus", width=80.0, height=30.0, on_activate=plus),
        )

    context = HostContext(APP_ID, "Transport test", headless=True, host=host)
    with App(APP_ID, "Transport test", describe, context=context) as app:
        apps.append(app)
        window, plus_node = app.find("window"), app.find("plus")
        assert window
        assert plus_node
        rect = app.wait(app.query(ids.QueryKind.NODE_RECT, plus_node))
        x, y, w, height = rect.v_f32
        words = struct.unpack("<2I", struct.pack("<2f", x + w / 2, y + height / 2))
        click = Batch()
        for kind in (ids.HostPointerKind.DOWN, ids.HostPointerKind.UP):
            click.host_pointer(node=window, a=kind, b=ids.MouseButton.PRIMARY, v=(*words, 0, 0))
        context.submit(click)
        for _ in range(50):
            app.step(100)
            if count[0]:
                break
        assert count[0] == 1


def test_tcp_needs_the_token() -> None:
    """Spec 20.3: TCP with a token file; a wrong token is refused before any context."""
    host = _host()
    token = secrets.token_hex(16)
    with tempfile.TemporaryDirectory() as directory:
        token_file = pathlib.Path(directory) / "token.txt"
        token_file.write_text(token, encoding="utf-8")
        server = subprocess.Popen(  # noqa: S603 - the built host under test
            [host, "--listen", "tcp://127.0.0.1:0", "--token-file", str(token_file)],
            stderr=subprocess.PIPE,
            text=True,
        )
        try:
            assert server.stderr is not None
            line = server.stderr.readline()
            found = re.search(r"tcp://\S+", line)
            assert found, line
            address = found.group(0)
            refused = None
            try:
                HostContext(
                    APP_ID,
                    "Transport test",
                    headless=True,
                    address=address,
                    token="wrong",  # noqa: S106 - a deliberately wrong token
                )
            except StrataError as error:
                refused = error
            assert refused is not None
            assert "wrong token" in str(refused), refused
            with HostContext(
                APP_ID, "Transport test", headless=True, address=address, token=token
            ) as context:
                batch = Batch(batch_id=9)
                batch.create(node=1, a=ids.NodeType.BOX)
                context.submit(batch)
                applied = False
                for _ in range(50):
                    applied = any(
                        e.type == ids.EventType.BATCH_APPLIED and e.a == 9
                        for e in context.frame(100)
                    )
                    if applied:
                        break
                assert applied
        finally:
            server.kill()
            server.wait()
