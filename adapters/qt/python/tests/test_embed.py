"""strata-qt in a real PySide6 app (spec 19.8, 29.4 milestone 2 gate): a Strata window drawn
inside a QWidget layout. Runs only where a display, PySide6, the core and strata_qt exist
(STRATA_LIBRARY, STRATA_QT_LIBRARY); it is a hardware check (spec 27.3), not a CI test."""

from __future__ import annotations

import os
import subprocess
import sys
import time
from pathlib import Path

import pytest

pytest.importorskip("PySide6")
if not (os.environ.get("STRATA_LIBRARY") and os.environ.get("STRATA_QT_LIBRARY")):
    pytest.skip("needs STRATA_LIBRARY and STRATA_QT_LIBRARY", allow_module_level=True)
if sys.platform != "win32":
    pytest.skip("host surfaces are drawn on Windows only so far", allow_module_level=True)

from PySide6.QtCore import QPoint, Qt
from PySide6.QtGui import QColor, QInputMethodEvent
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication, QLabel, QSplitter, QWidget
from strata._generated.ids import ActivateSource, EventType, NodeType, Role
from strata._generated.reader import read_events
from strata._generated.writer import Batch
from strata.app import Context
from strata_qt import QtHost, StrataWidget

RED = (255, 0, 0)


def _pixel(top: QWidget, widget: QWidget, at: QPoint) -> QColor:
    """The color at `at` in `widget` as the window manager composed `top`.

    Grabbed from the top-level window, not the screen, so other windows in front of the test
    window do not matter.
    """
    point = widget.mapTo(top, at)
    screen = top.screen()
    return screen.grabWindow(top.winId(), point.x(), point.y(), 1, 1).toImage().pixelColor(0, 0)


def _rgb(color: QColor) -> tuple[int, int, int]:
    return (color.red(), color.green(), color.blue())


def test_a_strata_view_runs_in_a_pyside6_app() -> None:
    """The window's red background shows inside the widget only; typing and an IME
    composition reach an input."""
    app = QApplication.instance() or QApplication([])
    context = Context("dev.strata.qt-test", "Qt test", embedded=True)
    host = QtHost(context)
    buffers: list[bytes] = []
    host.connect_events(buffers.append)
    batch = Batch(1)
    batch.create(1, NodeType.WINDOW)
    batch.set_background_color(1, (1.0, 0.0, 0.0, 1.0))
    batch.create(2, NodeType.INPUT)
    batch.set_width(2, 160.0)
    batch.set_height(2, 32.0)
    batch.set_background_color(2, (1.0, 1.0, 1.0, 1.0))
    batch.append(1, 2)
    context.submit(batch)
    host.request_frame()

    split = QSplitter()
    label = QLabel("Qt")
    split.addWidget(label)
    view = StrataWidget(host, 1)
    split.addWidget(view)
    split.resize(400, 240)
    split.show()
    split.activateWindow()
    QTest.qWaitForWindowExposed(split)

    deadline = time.monotonic() + 5
    color = QColor()
    while time.monotonic() < deadline:
        app.processEvents()
        time.sleep(0.02)
        color = _pixel(split, view, view.rect().center())
        if _rgb(color) == RED:
            break
    assert _rgb(color) == RED
    # the Strata window draws inside its widget and nowhere else
    assert _rgb(_pixel(split, label, label.rect().center())) != RED
    assert buffers, "the host delivered no event buffer"

    # click into the input, then type: the keys go through the surface to the core
    QTest.mouseClick(view.surface, Qt.MouseButton.LeftButton, pos=QPoint(20, 16))
    QTest.keyClicks(view.surface, "hi")
    text = None
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline and text != b"hi":
        app.processEvents()
        time.sleep(0.02)
        for buffer in buffers:
            for event in read_events(buffer)[1]:
                if event.type == EventType.TEXT_CHANGED and event.node == 2:
                    text = event.data
    assert text == b"hi"

    # an IME composition: preedit with its caret, then the committed text (HOST_IME)
    # the caret after the emoji: 2 UTF-16 units, 1 code point
    cursor = QInputMethodEvent.Attribute(QInputMethodEvent.AttributeType.Cursor, 2, 1)
    app.sendEvent(view.surface, QInputMethodEvent("😀a", [cursor]))
    commit = QInputMethodEvent()
    commit.setCommitString("か")
    app.sendEvent(view.surface, commit)
    want = "hiか".encode()
    phases: list[tuple[int, bytes | None]] = []
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline and text != want:
        app.processEvents()
        time.sleep(0.02)
        phases = []
        for buffer in buffers:
            for event in read_events(buffer)[1]:
                if event.type == EventType.TEXT_CHANGED and event.node == 2:
                    text = event.data
                if event.type == EventType.COMPOSITION and event.node == 2:
                    phases.append((event.sub, event.data))
    assert text == want
    assert phases[0] == (0, "😀a".encode())
    assert (2, "か".encode()) in phases

    split.close()
    host.close()
    context.close()


_UIA_SCRIPT = r"""
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr][long]HWND)
$name = [System.Windows.Automation.AutomationElement]::NameProperty
$cond = New-Object System.Windows.Automation.PropertyCondition($name, 'Strata OK')
$scope = [System.Windows.Automation.TreeScope]::Descendants
$el = $root.FindFirst($scope, $cond)
if ($el -eq $null) { 'missing'; exit 1 }
$el.Current.ControlType.ProgrammaticName
$el.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
'invoked'
"""


def test_the_semantics_tree_reaches_ui_automation() -> None:
    """Spec 19.5: a screen reader finds a Strata button in the Qt window's tree (searched
    from the top-level window) and can press it."""
    app = QApplication.instance() or QApplication([])
    context = Context("dev.strata.qt-a11y", "Qt a11y test", embedded=True)
    host = QtHost(context)
    buffers: list[bytes] = []
    host.connect_events(buffers.append)
    batch = Batch(1)
    batch.create(1, NodeType.WINDOW)
    batch.create(2, NodeType.BOX)
    batch.set_width(2, 120.0)
    batch.set_height(2, 32.0)
    batch.set_role(2, Role.BUTTON)
    batch.set_label(2, "Strata OK")
    batch.set_activatable(2, value=True)
    batch.append(1, 2)
    context.submit(batch)
    host.request_frame()

    split = QSplitter()
    try:
        split.addWidget(QLabel("Qt"))
        view = StrataWidget(host, 1)
        split.addWidget(view)
        split.resize(400, 240)
        split.show()
        QTest.qWaitForWindowExposed(split)
        for _ in range(10):
            app.processEvents()
            time.sleep(0.02)

        # UI Automation answers through the Qt thread, so Qt keeps running while the client asks
        client = subprocess.Popen(  # noqa: S603 - fixed system tool, no user input
            [
                str(
                    Path(os.environ.get("SYSTEMROOT", "C:/Windows"))
                    / "System32/WindowsPowerShell/v1.0/powershell.exe"
                ),
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                _UIA_SCRIPT.replace("HWND", str(int(split.winId()))),
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            errors="replace",
        )
        deadline = time.monotonic() + 60
        while client.poll() is None and time.monotonic() < deadline:
            app.processEvents()
            time.sleep(0.02)
        if client.poll() is None:
            client.kill()
        output = client.communicate()[0]
        assert "ControlType.Button" in output, output
        assert "invoked" in output, output

        activated = False
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not activated:
            app.processEvents()
            time.sleep(0.02)
            activated = any(
                event.type == EventType.ACTIVATE
                and event.node == 2
                and event.a == ActivateSource.A11Y
                for buffer in buffers
                for event in read_events(buffer)[1]
            )
        assert activated

    finally:
        split.close()
        host.close()
        context.close()
