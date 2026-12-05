"""Layer 1 beyond writer and reader (spec 23.3, 24.2, 25.4): encoders, typed events, IDs,
queries, diagnostics and version checks; the diagnostics also against the real core when
`STRATA_LIBRARY` names a built library."""

from __future__ import annotations

import logging
import logging.handlers
import os
import struct
import threading
import unittest
from typing import TYPE_CHECKING, cast

from strata import (
    Batch,
    DiagnosticError,
    Diagnostics,
    Event,
    IdAllocator,
    Queries,
    ReadError,
    StrataError,
    VersionError,
    events,
    formats,
    ids,
    read_events,
)
from strata._generated import ffi
from strata.app import Context

if TYPE_CHECKING:
    import ctypes
    from collections.abc import Callable

RED = (1.0, 0.0, 0.0, 1.0)


def _raises(error: type[BaseException], call: Callable[[], object]) -> BaseException:
    try:
        call()
    except error as caught:
        return caught
    msg = f"expected {error.__name__}"
    raise AssertionError(msg)


def _event_buffer(*records: tuple[int, int, int, int, int, tuple[int, int, int, int]]) -> bytes:
    head = struct.pack(
        "<4sHHIIIIII", b"STRE", 1, 0, len(records), 32 + 32 * len(records), 0, 0, 0, 0
    )
    return head + b"".join(
        struct.pack("<HHIIIIIII", t, s, n, a, b, *v) for t, s, n, a, b, v in records
    )


# --- sub-format encoders


def test_sub_formats_refuse_what_the_spec_forbids() -> None:
    """Spec 04.4: sorted stops, one repeat per track list, four-letter tags, RGBA colors."""
    unsorted = [formats.Stop(1.0, RED), formats.Stop(0.0, RED)]
    _raises(formats.FormatError, lambda: formats.paint_list([formats.Linear(0, unsorted)]))
    two = [formats.repeat_fill(1, 0, 1, 3), formats.repeat_fit(1, 0, 1, 3)]
    _raises(formats.FormatError, lambda: formats.track_list(two))
    _raises(formats.FormatError, lambda: formats.font_features({"tnum1": 1}))
    _raises(formats.FormatError, lambda: formats.font_features({"tn\u00fc1": 1}))
    rgb = cast("formats.Color", (1.0, 0.0, 0.0))
    _raises(formats.FormatError, lambda: formats.shadow_list([formats.Shadow((0, 0), 1, 0, rgb)]))
    _raises(formats.FormatError, lambda: formats.fixed_value("color", "red"))


def test_a_fixed_count_repeat_is_expanded() -> None:
    """Spec 04.4: `repeat(3, ...)` is written as three tracks."""
    tracks = formats.repeat(3, [formats.track(1, ids.Unit.FR)])
    assert struct.unpack_from("<I", formats.track_list(tracks)) == (3,)


def test_command_specs_have_their_sizes() -> None:
    """TransitionSpec 32 bytes, AnimationSpec 56, Keyframes 8 + 48 per frame, PixelWrite."""
    assert len(formats.transition_spec(200.0)) == 32
    spec = formats.animation_spec("opacity", 0.5, 300.0, iterations=float("inf"))
    assert len(spec) == 56
    assert struct.unpack_from("<f", spec)[0] == 0.5
    frames = [formats.Keyframe(0.0, (0, 0)), formats.Keyframe(1.0, (10.0, 5.0))]
    assert len(formats.keyframes("vec2", frames)) == 8 + 2 * 48
    _raises(formats.FormatError, lambda: formats.keyframes("vec2", frames[::-1]))
    _raises(formats.FormatError, lambda: formats.keyframes("string", frames))
    pixels = formats.pixel_write((4, 4), (0, 0, 2, 2), 8, bytes(16))
    assert len(pixels) == 32 + 16
    _raises(formats.FormatError, lambda: formats.pixel_write((4, 4), (0, 0, 2, 2), 8, bytes(15)))


def test_nested_specs_point_into_the_data_area() -> None:
    """Spec 04.4: DataRefs inside a structure are offsets in the batch's data area."""
    batch = Batch()
    off, size = formats.write_notification_spec(
        batch, "Done", "All mods", actions=["Open"], tag="t"
    )
    batch.notify(node=1, v=formats.ref_v((off, size)))
    data = batch.finish()
    area = data[32 + 32 :]
    title, body, icon_flags, actions, tag = (
        struct.unpack_from("<II", area, off),
        struct.unpack_from("<II", area, off + 8),
        struct.unpack_from("<II", area, off + 16),
        struct.unpack_from("<II", area, off + 24),
        struct.unpack_from("<II", area, off + 32),
    )
    assert size == 40
    assert area[title[0] : title[0] + title[1]] == b"Done"
    assert area[body[0] : body[0] + body[1]] == b"All mods"
    assert icon_flags == (0, 0)
    assert area[tag[0] : tag[0] + tag[1]] == b"t"
    assert struct.unpack_from("<I", area, actions[0]) == (1,)
    off, size = formats.write_file_dialog_spec(batch, "Open", filters=[("Plugins", ["*.esp"])])
    assert size == 32
    _raises(
        formats.FormatError, lambda: formats.write_notification_spec(batch, "x", actions=["a"] * 4)
    )


def test_setters_take_typed_values_or_bytes() -> None:
    """A typed setter encodes into the data area; bytes pass through unchanged."""
    typed = Batch().set_background(1, [formats.Solid(RED)]).finish()
    raw = Batch().set_background(1, formats.paint_list([formats.Solid(RED)])).finish()
    assert typed == raw


# --- typed events


def test_events_are_typed_with_named_fields() -> None:
    """Spec 23.3, 23.5: one class per event type; unknown types stay `Event`."""
    buffer = _event_buffer(
        (0x0027, 2, 5, 2, 1, (0, 0, 0, 0)),
        (0x7FFF, 0, 0, 0, 0, (0, 0, 0, 0)),
    )
    _, decoded = read_events(buffer)
    click, unknown = decoded
    assert isinstance(click, events.Click)
    assert (click.mouse_button, click.click_count, click.modifiers) == (2, 2, 1)
    assert type(unknown) is Event
    assert unknown.name == "UNKNOWN_7FFF"


def test_a_malformed_string_list_is_a_read_error() -> None:
    """A StringList whose entry runs past its data raises ReadError on access."""
    urls = events.OpenUrls(0x000C, 0, 0, 0, 0, (0, 0, 0, 8), struct.pack("<II", 1, 99))
    _raises(ReadError, lambda: urls.urls)
    assert events.OpenUrls(0x000C, 0, 0, 0, 0, (0, 0, 0, 0), b"").urls == []


# --- IDs


def test_ids_are_monotonic_and_thread_safe() -> None:
    """Spec 05.2: no ID twice, in increasing order per thread."""
    allocator = IdAllocator()
    seen: list[list[int]] = [[] for _ in range(4)]

    def work(out: list[int]) -> None:
        out.extend(allocator.allocate() for _ in range(2000))

    threads = [threading.Thread(target=work, args=(out,)) for out in seen]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    flat = [i for out in seen for i in out]
    assert len(set(flat)) == len(flat) == 8000
    assert all(out == sorted(out) for out in seen)
    assert min(flat) == ids.APP_ID_FIRST


def test_ids_are_reused_only_after_the_whole_range() -> None:
    """Spec 05.2: after the last ID the range starts over, skipping IDs still in use."""
    live = {1, 3}
    allocator = IdAllocator(1, 4, in_use=live.__contains__)
    assert [allocator.allocate() for _ in range(4)] == [1, 2, 3, 4]
    assert allocator.wrapped
    assert allocator.allocate() == 2
    assert allocator.allocate() == 4
    full = IdAllocator(1, 2, in_use=lambda _: True)
    full.allocate()
    full.allocate()
    _raises(RuntimeError, full.allocate)
    _raises(ValueError, lambda: IdAllocator(0, 5))


# --- queries


def test_queries_match_their_request_ids() -> None:
    """Spec 09.1: the answer goes to the query with the same request ID, nothing else."""
    queries = Queries()
    batch = Batch()
    first = queries.ask(batch, ids.QueryKind.NODE_RECT, 3)
    second = queries.ask(batch, ids.QueryKind.NODE_STATE, 4)
    assert queries.pending == 2
    _, (answer, other) = read_events(
        _event_buffer(
            (0x0006, ids.QueryKind.NODE_STATE, 4, 0, 2, (8, 0, 0, 0)),
            (0x0005, 0, 0, 2, 0, (0, 0, 0, 0)),
        )
    )
    assert not queries.answer(other)
    assert queries.answer(answer)
    assert not queries.answer(answer)
    assert second.result().v[0] == 8
    assert second.result().query_kind == ids.QueryKind.NODE_STATE
    assert not first.done()
    queries.fail(RuntimeError("closed"))
    _raises(RuntimeError, first.result)
    assert queries.pending == 0
    # the QUERY records carry the request IDs 1 and 2
    records = batch.finish()[32:]
    assert struct.unpack_from("<HHIII", records) == (ids.Op.QUERY, 0, 3, ids.QueryKind.NODE_RECT, 1)
    assert struct.unpack_from("<I", records, 32 + 12) == (2,)


# --- diagnostics


def _diagnostic(severity: int, code: int, index: int, batch: int, opcode: int) -> events.Diagnostic:
    message = b"no such node"
    return events.Diagnostic(
        0x0002, severity, 9, index, code, (batch, opcode, 0, len(message)), message
    )


def test_diagnostics_name_command_node_and_property() -> None:
    """Spec 24.2: debug mode resolves the names from the schema and the batch sent."""
    batch = Batch(batch_id=7)
    batch.create(node=1, a=ids.NodeType.BOX).set_opacity(9, 0.5)
    diagnostics = Diagnostics(debug=True)
    diagnostics.sent(batch)
    event = _diagnostic(ids.Severity.ERROR, ids.Diagnostic.UNKNOWN_NODE, 1, 7, ids.Op.SET)
    text = diagnostics.describe(event)
    assert text == (
        "error UNKNOWN_NODE: command 1 SET of batch 7, node 9, property opacity: no such node"
    )
    release = Diagnostics(debug=False)
    release.sent(batch)
    assert "property" not in release.describe(event)


def test_strict_debug_mode_raises_and_release_logs() -> None:
    """Error diagnostics raise in strict debug mode; otherwise they are logged at their level."""
    event = _diagnostic(ids.Severity.ERROR, ids.Diagnostic.UNKNOWN_NODE, 0, 1, ids.Op.SET)
    caught = _raises(DiagnosticError, lambda: Diagnostics(debug=True, strict=True).handle(event))
    assert isinstance(caught, DiagnosticError)
    assert caught.event is event
    keep = logging.handlers.BufferingHandler(capacity=16)
    logger = logging.getLogger("strata.tests.diagnostics")
    logger.addHandler(keep)
    logger.propagate = False
    diagnostics = Diagnostics(debug=False, strict=True, logger=logger)
    assert diagnostics.handle(event)
    warning = _diagnostic(ids.Severity.WARNING, ids.Diagnostic.UNKNOWN_PROPERTY, 0, 1, ids.Op.SET)
    assert diagnostics.handle(warning)
    _, (applied,) = read_events(_event_buffer((0x0001, 0, 0, 1, 0, (0, 0, 0, 0))))
    assert not diagnostics.handle(applied)
    assert [r.levelno for r in keep.buffer] == [logging.ERROR, logging.WARNING]


def test_diagnostics_of_the_core_name_the_property() -> None:
    """Against the core: SET on a missing node reports UNKNOWN_NODE with the property name."""
    if not os.environ.get("STRATA_LIBRARY"):
        msg = "STRATA_LIBRARY is not set"
        raise unittest.SkipTest(msg)
    diagnostics = Diagnostics(debug=True)
    with Context("dev.strata.tests.layer1", "Layer 1", headless=True) as context:
        batch = Batch(batch_id=3).set_font_size(404, 12.0)
        diagnostics.sent(batch)
        context.submit(batch)
        found = [e for e in context.frame(0) if isinstance(e, events.Diagnostic)]
    assert found
    text = diagnostics.describe(found[0])
    assert "UNKNOWN_NODE" in text
    assert "command 0 SET of batch 3" in text
    assert "node 404" in text
    assert "property font_size" in text


# --- versions


def test_schema_versions_must_match_before_1_0() -> None:
    """Spec 25.4: a different pre-release schema is refused with a clear message."""
    ffi.check_schema_version(ids.SCHEMA_VERSION, "strata-host")
    caught = _raises(VersionError, lambda: ffi.check_schema_version("1.0.0-draft.1", "strata-host"))
    assert "spec 25.4" in str(caught)
    assert "STRATA_E_UNSUPPORTED_VERSION" in ffi.error_text("strata_submit", -3)
    assert ffi.error_text("strata_frame", -6) == "strata_frame returned STRATA_E_SHUT_DOWN (-6)"


class _Unsupported:
    """A stand-in core: init succeeds, submit answers STRATA_E_UNSUPPORTED_VERSION."""

    @staticmethod
    def strata_init(*_args: object) -> int:
        return 0

    @staticmethod
    def strata_submit(*_args: object) -> int:
        return ffi.UNSUPPORTED_VERSION


def test_a_query_that_cannot_be_written_is_not_left_open() -> None:
    """A failed `QUERY` record leaves no pending request behind."""
    queries = Queries()
    _raises(Exception, lambda: queries.ask(Batch(), 1, v=(1 << 32, 0, 0, 0)))
    assert queries.pending == 0


def test_typed_setters_take_every_bytes_type() -> None:
    """Raw bytes of any buffer type go to the data area as they are, not to the encoder."""
    raw = formats.paint_list([formats.Solid(RED)])
    want = Batch().set_background(4, raw).finish()
    assert Batch().set_background(4, bytearray(raw)).finish() == want
    assert Batch().set_background(4, memoryview(raw)).finish() == want
    words = memoryview(bytearray(raw)).cast("I")
    assert Batch().set_background(4, words).finish() == want


def test_a_version_error_is_a_strata_error() -> None:
    """Error handling rules: return codes raise subclasses of StrataError, -3 included."""
    original = ffi.load
    ffi.load = lambda _path=None: cast("ctypes.CDLL", _Unsupported())
    try:
        context = Context("dev.strata.tests.layer1", "Versions", headless=True)
    finally:
        ffi.load = original
    caught = _raises(StrataError, lambda: context.submit(Batch()))
    assert isinstance(caught, VersionError)
    assert "STRATA_E_UNSUPPORTED_VERSION" in str(caught)


def test_a_buffer_of_another_format_version_is_refused() -> None:
    """Spec 25.2: the reader refuses an event buffer of another format version."""
    buffer = bytearray(_event_buffer())
    buffer[4] = 2
    caught = _raises(ReadError, lambda: read_events(bytes(buffer)))
    assert "format version 2" in str(caught)
