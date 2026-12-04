"""strata-qt in a real PySide6 app (spec 19.8, 29.4 milestone 2 gate): a Strata window drawn
inside a QWidget layout. Runs only where a display, PySide6, the core and strata_qt exist
(STRATA_LIBRARY, STRATA_QT_LIBRARY); it is a hardware check (spec 27.3), not a CI test."""

from __future__ import annotations

import os
import sys
import time

import pytest

pytest.importorskip("PySide6")
if not (os.environ.get("STRATA_LIBRARY") and os.environ.get("STRATA_QT_LIBRARY")):
    pytest.skip("needs STRATA_LIBRARY and STRATA_QT_LIBRARY", allow_module_level=True)
if sys.platform != "win32":
    pytest.skip("host surfaces are drawn on Windows only so far", allow_module_level=True)

from PySide6.QtWidgets import QApplication, QLabel, QSplitter
from strata._generated.ids import NodeType
from strata._generated.writer import Batch
from strata.app import Context
from strata_qt import QtHost, StrataWidget


def test_a_strata_view_runs_in_a_pyside6_app() -> None:
    """The window's red background shows inside the widget; events reach the app."""
    app = QApplication.instance() or QApplication([])
    context = Context("dev.strata.qt-test", "Qt test", embedded=True)
    host = QtHost(context)
    buffers: list[bytes] = []
    host.connect_events(buffers.append)
    batch = Batch(1)
    batch.create(1, NodeType.WINDOW)
    batch.set_background_color(1, (1.0, 0.0, 0.0, 1.0))
    context.submit(batch)
    host.request_frame()

    split = QSplitter()
    split.addWidget(QLabel("Qt"))
    view = StrataWidget(host, 1)
    split.addWidget(view)
    split.resize(400, 200)
    split.show()
    deadline = time.monotonic() + 5
    color = None
    while time.monotonic() < deadline:
        app.processEvents()
        time.sleep(0.02)
        center = view.mapToGlobal(view.rect().center())
        screen = app.screenAt(center) or app.primaryScreen()
        image = screen.grabWindow(0, center.x(), center.y(), 1, 1).toImage()
        color = image.pixelColor(0, 0)
        if (color.red(), color.green(), color.blue()) == (255, 0, 0):
            break
    assert color is not None
    assert (color.red(), color.green(), color.blue()) == (255, 0, 0)
    assert buffers, "the host delivered no event buffer"
    split.close()
    host.close()
    context.close()
