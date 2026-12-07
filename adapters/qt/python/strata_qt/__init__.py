"""Strata views in Qt Widgets apps (spec 19.8): `QtHost` and `StrataWidget`.

The shared Qt core (`strata_qt`, C++) does the embedding; this module only loads it with
`ctypes`, hands it the functions of the Strata core already loaded and turns its pointers into
Qt objects. PySide6 is used through `shiboken6.wrapInstance`, PyQt6 through
`sip.wrapinstance`, whichever the app imported (spec 19.8 "Python").
"""

from __future__ import annotations

import ctypes
import functools
import os
import sys
from typing import TYPE_CHECKING, NamedTuple

if TYPE_CHECKING:
    from collections.abc import Callable
    from types import ModuleType

    from strata.app import Context

__all__ = ["QtHost", "StrataQtError", "StrataWidget"]

_OK = 0


class StrataQtError(RuntimeError):
    """The Qt core refused (spec 19.8: no QApplication, unfitting Qt, bad arguments)."""


class _CoreApi(ctypes.Structure):
    _fields_ = [
        ("struct_size", ctypes.c_uint32),
        ("submit", ctypes.c_void_p),
        ("frame", ctypes.c_void_p),
    ]


class _Qt(NamedTuple):
    core: ModuleType
    widgets: ModuleType
    wrap: Callable[[int, type], object]
    address: Callable[[object], int]


def _qt() -> _Qt:
    """The Qt binding the app imported: PyQt6 when only it is loaded, else PySide6.

    The binding is chosen at run time (spec 19.8), so it is imported here and not at the top.
    """
    if "PyQt6" in sys.modules and "PySide6" not in sys.modules:
        from PyQt6 import QtCore, QtWidgets, sip  # type: ignore[import-not-found]  # noqa: PLC0415

        return _Qt(QtCore, QtWidgets, sip.wrapinstance, sip.unwrapinstance)
    import shiboken6  # type: ignore[import-not-found]  # noqa: PLC0415
    from PySide6 import QtCore, QtWidgets  # type: ignore[import-not-found]  # noqa: PLC0415

    def address(widget: object) -> int:
        return int(shiboken6.getCppPointer(widget)[0])

    return _Qt(QtCore, QtWidgets, shiboken6.wrapInstance, address)


def _default_name() -> str:
    if sys.platform == "win32":
        return "strata_qt.dll"
    if sys.platform == "darwin":
        return "libstrata_qt.dylib"
    return "libstrata_qt.so"


def _load(path: str | None) -> ctypes.CDLL:
    lib = ctypes.CDLL(path or os.environ.get("STRATA_QT_LIBRARY") or _default_name())
    lib.strata_qt_abi_version.restype = ctypes.c_uint32
    if lib.strata_qt_abi_version() != 1:
        msg = "strata_qt has an ABI version this package does not know"
        raise StrataQtError(msg)
    lib.strata_qt_host_create.argtypes = [
        ctypes.c_void_p,
        ctypes.POINTER(_CoreApi),
        ctypes.POINTER(ctypes.c_void_p),
    ]
    lib.strata_qt_host_create.restype = ctypes.c_int32
    lib.strata_qt_host_destroy.argtypes = [ctypes.c_void_p]
    lib.strata_qt_host_destroy.restype = None
    lib.strata_qt_host_qobject.argtypes = [ctypes.c_void_p]
    lib.strata_qt_host_qobject.restype = ctypes.c_void_p
    lib.strata_qt_host_request_frame.argtypes = [ctypes.c_void_p]
    lib.strata_qt_host_request_frame.restype = None
    lib.strata_qt_surface_create.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint32]
    lib.strata_qt_surface_create.restype = ctypes.c_void_p
    return lib


class QtHost:
    """The Qt host of one embedded Strata context (spec 19.8).

    Its frame pump runs in Qt's event loop; `connect_events` gets every event buffer.
    """

    def __init__(self, context: Context, *, library: str | None = None) -> None:
        """Loads the Qt core after the Qt binding was imported and creates the host."""
        qt = _qt()
        self._lib = _load(library)
        core = context.library
        self._api = _CoreApi(
            ctypes.sizeof(_CoreApi),
            ctypes.cast(core.strata_submit, ctypes.c_void_p),
            ctypes.cast(core.strata_frame, ctypes.c_void_p),
        )
        self._host = ctypes.c_void_p()
        code = self._lib.strata_qt_host_create(
            context.handle, ctypes.byref(self._api), ctypes.byref(self._host)
        )
        if code != _OK:
            msg = f"strata_qt_host_create failed with {code}"
            raise StrataQtError(msg)
        self._context = context
        self.qobject = qt.wrap(self._lib.strata_qt_host_qobject(self._host), qt.core.QObject)

    def connect_events(self, slot: Callable[[bytes], None]) -> None:
        """Calls `slot` with every event buffer, in order, on the UI thread."""

        def deliver(buffer: object) -> None:
            slot(bytes(buffer))  # type: ignore[call-overload]

        # the binding finds the signal in the C++ object's meta-object
        signal = getattr(self.qobject, "eventsReady", None) if self.qobject else None
        if signal is None:
            msg = "the Qt binding does not expose the host's eventsReady signal"
            raise StrataQtError(msg)
        signal.connect(deliver)

    def request_frame(self) -> None:
        """After the app's own submit: one pump in this event loop iteration."""
        self._lib.strata_qt_host_request_frame(self._host)

    def surface(self, parent: object, window: int) -> object:
        """The native child widget that shows window node `window` inside `parent`."""
        qt = _qt()
        pointer = self._lib.strata_qt_surface_create(self._host, qt.address(parent), window)
        if not pointer:
            msg = "strata_qt_surface_create failed"
            raise StrataQtError(msg)
        return qt.wrap(pointer, qt.widgets.QWidget)

    def close(self) -> None:
        """Destroys the host; the context stays.

        Destroy the host before the context: the Qt core calls the context until then.
        """
        if self._host:
            self._lib.strata_qt_host_destroy(self._host)
            self._host = ctypes.c_void_p()
            self.qobject = None


@functools.cache
def _strata_widget() -> type:
    """`StrataWidget`, built on the `QWidget` of the binding the app imported.

    It is made on first use, so importing this package imports no Qt binding itself.
    """
    qt = _qt()

    class StrataWidget(qt.widgets.QWidget):  # type: ignore[misc, name-defined]
        """A `QWidget` container for one Strata window (spec 19.8).

        Its only child and focus proxy is the C++ surface; put it into layouts like any
        widget. Destroying the widget destroys the window node (spec 19.1 step 5).
        """

        def __init__(self, host: QtHost, window: int, parent: object = None) -> None:
            """Shows window node `window` (created by the app before) in this widget."""
            super().__init__(parent)
            layout = qt.widgets.QVBoxLayout(self)
            layout.setContentsMargins(0, 0, 0, 0)
            self.surface = host.surface(self, window)
            layout.addWidget(self.surface)
            self.setFocusProxy(self.surface)

    return StrataWidget


def __getattr__(name: str) -> object:
    """`StrataWidget` on first access (PEP 562)."""
    if name == "StrataWidget":
        return _strata_widget()
    msg = f"module {__name__!r} has no attribute {name!r}"
    raise AttributeError(msg)
