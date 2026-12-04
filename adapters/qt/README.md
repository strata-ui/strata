# strata-qt

The shared Qt core (spec 19.8): embeds Strata windows into Qt Widgets apps. `strata_qt` is a
C++ library with a C interface (`include/strata_qt.h`); the Python package `strata_qt` loads it
with `ctypes` for PySide6 and PyQt6. The Qt core never links the Strata core: the language side
passes the functions of the core it has already loaded.

This directory moves to its own repository at 1.0
([planned split](../../docs/rules/repositories.md#planned-split-at-10)).

## C++

C++ apps include `include/strata_qt.hpp`, link `strata_qt` and the Strata core, and fill the
core's functions in with `strata::qt::coreApi()` (spec 19.8 "C++"):

```cpp
strata::qt::QtHost host(context, strata::qt::coreApi()); // context: STRATA_INIT_EMBEDDED
QObject::connect(host.events(), &strata::qt::EventSource::eventsReady, receiver,
                 [](const QByteArray& buffer) { /* read the events */ });
QWidget* view = host.createSurface(parent, windowNode);
```

Do not list `strata_qt.hpp` in the app's own moc input (CMake AUTOMOC sources, qmake
`HEADERS`): the meta-object of `EventSource` lives in `strata_qt` once. `QtHost` is move-only and
destroys the host with it, also after the event loop has ended; errors are `strata::qt::Error` with the
return code. `tests/cpp_api.cpp` checks the API against a built core (configure with
`-DSTRATA_QT_TESTS=ON -DSTRATA_CORE_LIBRARY=<path to strata.dll.lib or libstrata.so>`).

## Lifetimes and threads

- Create the host on the thread of the `QApplication` (`strata_qt_host_create` refuses on any
  other thread) and destroy it before the Strata context: the Qt core calls the context until
  then. Destroying the host from an `eventsReady` slot is safe.
- A surface owns its window node once shown: destroying the widget destroys the node, so the
  core never draws on a native window that is gone (spec 19.1 step 5).
- Keys Strata does not use (`KEY_UNHANDLED`) go to the surface's parent widgets as if the
  surface had ignored them. Qt shortcuts (`QShortcut`, `QAction`) see a key before the
  surface does.
- Screen readers reach the Strata window on Windows through UI Automation on the surface's
  native child window (spec 19.5); a `QAccessibleInterface` bridge for the other platforms is
  still open.
- Surfaces are drawn on Windows so far; Wayland and the offscreen platform have no surface the
  core can draw on, and the surface stays empty with a warning.

## Build

Needs CMake 3.21 or newer, a C++17 compiler and Qt 6.5 or newer (Core, Gui, Widgets).

```sh
cmake -S adapters/qt -B build-qt -DCMAKE_PREFIX_PATH=<path to Qt, e.g. C:/Qt/6.7.3/msvc2022_64>
cmake --build build-qt --config Release
```

## Check on hardware

`python/tests/test_embed.py` runs a PySide6 app with a Strata view inside a `QSplitter` and
checks that the Strata window's content shows in the widget and nowhere else, and that typing
into the surface reaches a Strata `input` (spec 27.3; it needs a display and runs on Windows so
far). Use the PySide6 version that matches the Qt the library
was built against.

```sh
STRATA_LIBRARY=<path to strata.dll> STRATA_QT_LIBRARY=<path to strata_qt.dll> \
PYTHONPATH="bindings/python;adapters/qt/python" \
uv run --with PySide6==6.7.3 --with pytest python -m pytest adapters/qt/python/tests
```
