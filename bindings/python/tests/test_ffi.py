"""Layer 0 against the real core: runs when `STRATA_LIBRARY` names a built library."""

from __future__ import annotations

import ctypes
import os
import unittest

from strata import Batch, ids, read_events
from strata._generated import ffi

HEADLESS = 1 << 1


def test_hello_through_the_c_abi() -> None:
    """Init headless, submit a batch, read CAPABILITIES and BATCH_APPLIED, shut down."""
    if not os.environ.get("STRATA_LIBRARY"):
        msg = "STRATA_LIBRARY is not set"
        raise unittest.SkipTest(msg)
    lib = ffi.load()
    config = ffi.StrataConfig()
    config.struct_size = ctypes.sizeof(ffi.StrataConfig)
    config.abi_version = ids.ABI_VERSION
    config.flags = HEADLESS
    config.app_id = b"dev.strata.tests.python"
    config.app_name = b"Python tests"
    context = ctypes.c_void_p()
    assert lib.strata_init(ctypes.byref(config), ctypes.byref(context)) == 0
    batch = Batch(batch_id=5)
    batch.create(node=1, a=ids.NodeType.BOX)
    data = batch.finish()
    assert lib.strata_submit(context, data, len(data)) == 0
    events = ctypes.create_string_buffer(1 << 16)
    written = ctypes.c_size_t()
    # spec 02.2: strata_frame returns the number of events
    assert lib.strata_frame(context, 0, events, len(events), ctypes.byref(written)) >= 3
    _, decoded = read_events(events.raw[: written.value])
    names = [e.name for e in decoded]
    assert names[:2] == ["CAPABILITIES", "SYSTEM_SETTINGS"]
    assert ("BATCH_APPLIED", 5) in [(e.name, e.a) for e in decoded]
    lib.strata_shutdown(context)
