# strata-qt

The shared Qt core (spec 19.8): embeds Strata windows into Qt Widgets apps. `strata_qt` is a
C++ library with a C interface (`include/strata_qt.h`); the Python package `strata_qt` loads it
with `ctypes` for PySide6 and PyQt6. The Qt core never links the Strata core: the language side
passes the functions of the core it has already loaded.

This directory moves to its own repository at 1.0
([planned split](../../docs/rules/repositories.md#planned-split-at-10)).

## Build

Needs CMake 3.21 or newer, a C++17 compiler and Qt 6.5 or newer (Core, Gui, Widgets).

```sh
cmake -S adapters/qt -B build-qt -DCMAKE_PREFIX_PATH=<path to Qt, e.g. C:/Qt/6.7.3/msvc2022_64>
cmake --build build-qt --config Release
```

## Check on hardware

`python/tests/test_embed.py` runs a PySide6 app with a Strata view inside a `QSplitter` and
checks on screen that the Strata window's content shows in the widget (spec 27.3; it needs a
display and runs on Windows so far). Use the PySide6 version that matches the Qt the library
was built against.

```sh
STRATA_LIBRARY=<path to strata.dll> STRATA_QT_LIBRARY=<path to strata_qt.dll> \
PYTHONPATH="bindings/python;adapters/qt/python" \
uv run --with PySide6==6.7.3 --with pytest python -m pytest adapters/qt/python/tests
```
