"""Recording and replay end to end (spec 27.4, 27.5): a headless session with
`STRATA_RECORD`, a password and a path resource, then `strata-replay`.

Runs when `STRATA_LIBRARY` names a built core and `STRATA_REPLAY` a built `strata-replay`.
"""

from __future__ import annotations

import json
import os
import pathlib
import struct
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[3]

SESSION = """
import sys
from strata import Batch, ids
from strata.app import Context

image = sys.argv[1]
with Context("dev.strata.tests.record", "Record test", headless=True) as ctx:
    batch = Batch(batch_id=1)
    batch.create(node=1, a=ids.NodeType.WINDOW)
    batch.create(node=2, a=ids.NodeType.INPUT)
    batch.set_input_kind(2, ids.InputKind.PASSWORD)
    batch.set_value(2, "hunter2")
    batch.append(node=1, a=2)
    offset, length = batch.data(image)
    batch.resource_create(
        node=7, a=ids.ResourceKind.IMAGE, b=ids.ResourceFlags.DATA_IS_PATH, v=(offset, length, 0, 0)
    )
    batch.window_action(node=1, a=ids.WindowAction.SHOW)
    ctx.submit(batch)
    for _ in range(5):
        ctx.frame(0)
"""


def _entries(data: bytes) -> list[tuple[int, bytes]]:
    assert data[:4] == b"STRR"
    out: list[tuple[int, bytes]] = []
    at = 16
    while at + 16 <= len(data):
        _, kind, length = struct.unpack_from("<QB3xI", data, at)
        out.append((kind, data[at + 16 : at + 16 + length]))
        at += 16 + length
    return out


def test_a_recording_hides_passwords_and_replays_without_the_files() -> None:
    """The password never reaches the file; the image content does; the replay runs clean."""
    library = os.environ.get("STRATA_LIBRARY")
    replay = os.environ.get("STRATA_REPLAY")
    if not (library and replay):
        msg = "STRATA_LIBRARY and STRATA_REPLAY are needed"
        raise unittest.SkipTest(msg)
    original = ROOT / "conformance" / "render" / "boxes.png"
    with tempfile.TemporaryDirectory() as directory:
        record = pathlib.Path(directory) / "session.strec"
        # a copy that is gone before the replay: the content must come from the recording
        image = pathlib.Path(directory) / "boxes.png"
        image.write_bytes(original.read_bytes())
        env = {
            **os.environ,
            "STRATA_RECORD": str(record),
            "PYTHONPATH": str(ROOT / "bindings" / "python"),
        }
        subprocess.run(  # noqa: S603 - this interpreter with a fixed script
            [sys.executable, "-c", SESSION, str(image)], env=env, check=True, timeout=60
        )
        data = record.read_bytes()
        assert b"hunter2" not in data
        entries = _entries(data)
        kinds = [kind for kind, _ in entries]
        assert kinds[0] == 1
        assert 2 in kinds
        assert 3 in kinds
        resources = [payload for kind, payload in entries if kind == 4]
        assert resources
        assert resources[0].endswith(original.read_bytes())
        image.unlink()
        result = subprocess.run(  # noqa: S603 - the built tool under test
            [replay, str(record), "--headless"],
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        assert result.returncode == 0, result.stderr
        assert "replayed 1 command buffers" in result.stderr


def test_a_trace_shows_the_frame_stages() -> None:
    """Spec 27.4 `STRATA_TRACE`: complete events per stage in Chrome's trace format."""
    library = os.environ.get("STRATA_LIBRARY")
    if not library:
        msg = "STRATA_LIBRARY is needed"
        raise unittest.SkipTest(msg)
    with tempfile.TemporaryDirectory() as directory:
        trace = pathlib.Path(directory) / "trace.json"
        image = pathlib.Path(directory) / "boxes.png"
        image.write_bytes((ROOT / "conformance" / "render" / "boxes.png").read_bytes())
        env = {
            **os.environ,
            "STRATA_TRACE": str(trace),
            "PYTHONPATH": str(ROOT / "bindings" / "python"),
        }
        subprocess.run(  # noqa: S603 - this interpreter with a fixed script
            [sys.executable, "-c", SESSION, str(image)], env=env, check=True, timeout=60
        )
        text = trace.read_text(encoding="utf-8").rstrip().rstrip(",")
        events = json.loads(text + "]")
        names = {e["name"] for e in events if e["ph"] == "X"}
        assert {"apply", "layout", "scene"} <= names, names
        assert any(e["ph"] == "C" and e["name"] == "events" for e in events)
