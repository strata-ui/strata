# 19 Embedding

Strata MUST be usable inside existing apps without rewriting them (D-014). A Strata surface behaves like an ordinary widget in the host. Typical use: a PySide6 app keeps its configuration, threading, dialogs and existing widgets and moves individual demanding views (large lists, log views, diff views, animated panels) to Strata.

## 19.1 Sequence

1. The host initializes Strata with `STRATA_INIT_EMBEDDED`. The core then opens no event loop of its own and never blocks in `strata_frame`.
2. For every Strata surface the adapter creates a `window` node and sets `host_surface` (SurfaceHandle) **before** `WINDOW_ACTION show`. `show` connects the node to the surface; no new window is created.
3. The adapter reports size and scale with `HOST_RESIZE` and visibility with `HOST_VISIBILITY`.
4. The adapter calls `strata_frame(…, 0, …)` from the host's event loop: after every forwarded event, after every `strata_submit`, and at the next display refresh when the core reported `REDRAW_REQUESTED` in the last call (Qt: `QWindow::requestUpdate`). Without `REDRAW_REQUESTED` the adapter does not call while idle.
5. Before the native surface is destroyed, the adapter MUST submit `DESTROY` for the window node and call `strata_frame` once, so that the core releases the surface before the handle becomes invalid.

An app MAY have any number of embedded surfaces. In embedded mode, standalone Strata windows MAY exist as well; their events are then also processed through the host's event loop.

## 19.2 Input

| Mode (`input_mode` in the SurfaceHandle) | How it works | Suitable for |
| --- | --- | --- |
| direct (1) | The core reads mouse, keyboard, touch and IME itself from the native surface (its own child window or view). | Windows (child HWND), macOS (`NSView`), X11 (child window) |
| forwarded (0) | The host receives all events and forwards them with `HOST_POINTER`, `HOST_KEY`, `HOST_TEXT`, `HOST_IME`. | Wayland (subsurfaces receive no input of their own), hosts without native child windows, game engines |

In forwarded mode:

- Key presses that Strata does not consume come back as `KEY_UNHANDLED`, so that the host's shortcuts keep working.
- For IME placement the core reports `IME_CARET_RECT`.
- When the mouse cursor changes, the core reports `CURSOR_CHANGED`; the adapter sets it on the host widget.

In direct mode, the core passes key presses it does not consume on to the native parent window (Windows: forwarding the message to the parent window; macOS: responder chain), so host shortcuts work as well.

## 19.3 Focus

- The host hands over focus with `HOST_FOCUS`: `enter_first` (Tab from the front), `enter_last` (Shift+Tab from the back), `enter_restore` (click or window activation), `leave`.
- When Tab reaches the end of the surface's focus order, the core sends `FOCUS_EXIT` with direction `next` or `previous` and gives up focus. The adapter then moves it on in the host.
- For Tab, the root of the surface behaves like a focus scope without wrapping.

## 19.4 Rendering

- The core renders into the surface with its own swapchain, synchronized with the display refresh.
- Native child surfaces cannot lie transparently over host widgets. Overlays of an embedded surface that extend beyond its edge (menus, tooltips, toasts) are therefore shown as separate borderless OS windows where available ([16](16-windows-overlays.md)).
- Sizes in host and Strata MUST be measured in the same logical pixels. The adapter passes the host's scale factor.
- **Offscreen mode (after 1.0, proposal):** For hosts without native child surfaces (GTK 4, Qt Quick, game engines) the core renders into a shared texture or a DMA-BUF that the host presents itself. Until then, such hosts are supported through a native child window (X11, Windows, macOS) or not at all.

## 19.5 Accessibility

The semantics tree of the surface MUST appear in the host's accessibility tree at the position of the host widget. In direct mode with native child windows the platform takes care of this (UI Automation and NSAccessibility connect child windows automatically). Otherwise the adapter MUST provide a bridge (Qt: its own `QAccessibleInterface` that delegates to the Strata tree, implemented once in the shared Qt core, 19.8).

## 19.6 Shared appearance

For host and Strata to look the same, the theme SHOULD come from a shared source: one theme model with two outputs, one for the host (e.g. a Qt style sheet), one as a Strata style ([22](22-styles-themes.md)). The style **Fusion** is designed not to stand out next to Qt widgets in Fusion style.

## 19.7 Host adapters

| Adapter | Host | Packages | From milestone |
| --- | --- | --- | --- |
| `strata-qt` | Qt Widgets in C++, PySide6 and PyQt6 in Python, all on the shared Qt core (19.8) | PyPI `strata-ui-qt`; for C++ source, vcpkg, Conan | 2 (Python), 3 (public C++ API) |
| `strata-qt` for Qt Quick | Qt Quick through offscreen mode, on the same Qt core | as above | after 1.0 |
| `strata-wpf` | WPF (`HwndHost`), WinForms (`Control`) | NuGet | 3 |
| `strata-gtk` | GTK 4 (offscreen mode) | source | after 1.0 |

An adapter contains only: creating the surface, forwarding size, visibility, input (if needed) and focus, calling `strata_frame` from the host loop, the accessibility bridge, and clean release. The app builds the actual UI with the normal bindings.

## 19.8 Shared Qt core

All Qt integrations share one implementation, the **Qt core**: a C++ library `strata_qt` (D-020). C++ apps use it directly; the Python package uses it for PySide6 and PyQt6. Only the thin language glue differs, so event mapping, focus handling and the accessibility bridge exist exactly once.

### Content

| Part | Task |
| --- | --- |
| `strata::qt::Host` | one per Strata context: frame pump (19.1), handling of adapter events, delivery of the event buffers |
| `strata::qt::Surface` (a `QWidget`) | one per embedded surface: native child surface, `host_surface`, size, visibility, cursor, IME, focus handover |
| event mapping | Qt keys, modifiers, mouse buttons, wheel, touch, tablet and input method events to `HOST_*` commands (forwarded mode) |
| accessibility bridge | `QAccessibleInterface` implementations that place the semantics tree of each surface at its position in the Qt tree (19.5) |
| palette bridge (optional) | reads the Qt palette and reports it to the app as input for a shared theme source (19.6) |

- The Qt core never creates nodes; all node IDs stay with the app (D-004). The app MUST submit the `CREATE` of the window node before it creates the surface for it.
- The Qt core submits its own batches (`SET host_surface`, `WINDOW_ACTION`, `HOST_*`) with `strata_submit`. Their order relative to the app's batches follows [10](10-frame-model.md), section 10.1.

### C interface

The Qt core exports a small C interface (`strata_qt.h`), so that every language can use it without generated Qt bindings:

```c
typedef struct StrataQtHost StrataQtHost;

typedef struct StrataQtCoreApi {     /* functions of the Strata core that is already loaded */
    uint32_t struct_size;
    int32_t (*submit)(StrataContext* context, const uint8_t* buffer, size_t length);
    int32_t (*frame)(StrataContext* context, int32_t timeout_ms,
                     uint8_t* events, size_t capacity, size_t* written);
} StrataQtCoreApi;

uint32_t strata_qt_abi_version(void);
int32_t  strata_qt_host_create(StrataContext* context, const StrataQtCoreApi* api,
                               StrataQtHost** out_host);
void     strata_qt_host_destroy(StrataQtHost* host);
void*    strata_qt_host_qobject(StrataQtHost* host);     /* QObject* that carries the signals */
void     strata_qt_host_request_frame(StrataQtHost* host);
void*    strata_qt_surface_create(StrataQtHost* host, void* parent_qwidget,
                                  uint32_t window_node); /* QWidget*, owned by its parent */
```

- The Qt core does not link the Strata core. It calls it only through `StrataQtCoreApi`, which the binding fills with the functions of the library it has already loaded. This rules out a second copy of the core in the process.
- Return codes as in [02](02-c-abi.md), plus a clear message in the log on failure.
- `strata_qt_host_request_frame` is called by the language side after its own `strata_submit`. The host merges all requests of one event loop iteration into one pump.
- All functions MUST be called on the Qt UI thread.

### Event delivery

- The host calls `strata_frame` with timeout 0 as described in 19.1 and handles `REDRAW_REQUESTED`, `FOCUS_EXIT`, `KEY_UNHANDLED`, `CURSOR_CHANGED` and `IME_CARET_RECT` itself.
- It then emits the Qt signal `eventsReady(QByteArray)` on the UI thread, once per event buffer and in order. Adapter events stay in the buffer, so apps can observe them.
- The language side decodes the buffer with its normal layer-1 event reader ([23](23-bindings.md)).
- This is an ordinary Qt signal in the host's event loop, not a call from the Strata core; D-002 still holds.

### Python

- The package `strata-ui-qt` contains `strata_qt` per platform and a wrapper built on `ctypes`. It contains no compiled Python extension, so one wheel per platform serves every Python version.
- It turns returned pointers into Qt objects with `shiboken6.wrapInstance` (PySide6) or `sip.wrapinstance` (PyQt6). The Qt binding is chosen through an extra (`strata-ui-qt[pyside6]`, `strata-ui-qt[pyqt6]`) or detected from the modules already imported.
- The Python class `StrataWidget` is a `QWidget` container with zero margins whose only child and focus proxy is the C++ surface. Apps subclass it and put it into layouts like any other widget (19.9).

### Binary compatibility

- The Qt core is built against the oldest Qt 6 minor version that the release supports, using only the public Qt API (no private headers). It then runs with every newer Qt 6 minor version, because Qt keeps binary compatibility within a major version.
- It MUST use the Qt libraries that the host has already loaded and MUST NEVER load a second copy. The Python package loads it only after the host has imported its Qt binding. The loader configuration per platform makes sure the Qt symbols resolve to the loaded libraries (Linux: sonames without an rpath to Qt; macOS: the `@rpath` install names of the Qt frameworks; Windows: the DLL names of the loaded Qt modules).
- `strata_qt_host_create` MUST fail with a clear error when no `QApplication` exists, when the runtime Qt is older than the build version, or when its major version differs.
- A spike at the start of milestone 2 checks these loader rules on Windows, macOS and Linux with the PySide6 and PyQt6 wheels.

### C++

- C++ apps include `strata_qt.hpp` (classes on top of the C interface), link `strata_qt` and fill `StrataQtCoreApi` with the functions of the Strata core they link.
- Distribution as source, through vcpkg and through Conan; C++ apps build it against their own Qt.

## 19.9 Example (PySide6)

```python
from PySide6.QtWidgets import QApplication, QMainWindow, QSplitter, QTreeView
from strata_qt import StrataWidget
from strata.widgets import VirtualList, Text

class LogView(StrataWidget):
    def build(self, ui):
        return VirtualList(
            count=len(self.lines),
            row=lambda i: Text(self.lines[i], font_family=["monospace"]),
            stick_to_end=True,
        )

app = QApplication([])
win = QMainWindow()
split = QSplitter()
split.addWidget(QTreeView())      # existing Qt widget stays
split.addWidget(LogView())        # new view in Strata
win.setCentralWidget(split)
win.show()
app.exec()
```

`StrataWidget` is the Python container from 19.8; the C++ surface inside it does the actual embedding work.
