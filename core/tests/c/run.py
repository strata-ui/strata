"""Builds and runs the C test program of the C interface (spec 29.5 step 6).

    python core/tests/c/run.py [--library PATH] [--cc COMPILER] [--sanitize [address|thread]]

Compiles `strata_c_test.c` next to this file against `core/include/strata.h` and the built
core, then runs it. The schema IDs the program needs come from `schema/strata.schema.toml`
as `-D` defines, so the C file holds no ID (rule N3).

`--library` (default: `STRATA_LIBRARY`) is the shared library of a core build:
`libstrata.so`, `libstrata.dylib` or `strata.dll` (MSVC links `strata.dll.lib` next to it).
The compiler is `--cc`, `CC`, or the first of `cc`, `gcc`, `clang` and `cl` found; on Windows
without a compiler on `PATH` the newest Visual Studio with C++ tools is located with
vswhere. The executable is written next to the library, never into the repository.
`--sanitize` or `--sanitize address` builds with AddressSanitizer and UndefinedBehaviorSanitizer,
`--sanitize thread` with ThreadSanitizer (gcc and clang, spec 26.3). A core built with the same
`-Zsanitizer` resolves the sanitizer runtime from the program.
"""

from __future__ import annotations

import argparse
import os
import pathlib
import shutil
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[3]
SOURCE = ROOT / "core" / "tests" / "c" / "strata_c_test.c"
INCLUDE = ROOT / "core" / "include"
SCHEMA = ROOT / "schema" / "strata.schema.toml"
SANITIZE_FLAGS = {"address": "-fsanitize=address,undefined", "thread": "-fsanitize=thread"}


def by_name(entries: list[dict[str, object]], name: str) -> int:
    """The `id` of the schema entry called `name`."""
    for entry in entries:
        if entry.get("name") == name:
            value = entry["id"]
            if isinstance(value, int):
                return value
    msg = f"{name} is not in the schema"
    raise SystemExit(msg)


def defines() -> dict[str, int]:
    """Every schema value the C program uses, by its define name."""
    schema = tomllib.loads(SCHEMA.read_text(encoding="utf-8"))
    meta = schema["meta"]
    node_types = schema["enums"]["NodeType"]
    return {
        "STRATA_TEST_FORMAT_VERSION": meta["format_version"],
        "STRATA_TEST_HEADER_SIZE": meta["header_size"],
        "STRATA_TEST_RECORD_SIZE": meta["record_size"],
        "STRATA_TEST_OP_CREATE": by_name(schema["commands"]["entries"], "CREATE"),
        "STRATA_TEST_NODE_TYPE_BOX": node_types.get("start", 0) + node_types["values"].index("box"),
        "STRATA_TEST_EVENT_BATCH_APPLIED": by_name(schema["events"]["entries"], "BATCH_APPLIED"),
        "STRATA_TEST_EVENT_DIAGNOSTIC": by_name(schema["events"]["entries"], "DIAGNOSTIC"),
        "STRATA_TEST_DIAG_NODE_EXISTS": by_name(schema["diagnostics"]["entries"], "NODE_EXISTS"),
    }


def visual_studio_env() -> dict[str, str] | None:
    """The environment of `vcvars64.bat` of the newest Visual Studio with C++ tools."""
    vswhere = (
        pathlib.Path(os.environ.get("PROGRAMFILES(X86)", r"C:\Program Files (x86)"))
        / "Microsoft Visual Studio"
        / "Installer"
        / "vswhere.exe"
    )
    if not vswhere.exists():
        return None
    found = subprocess.run(  # noqa: S603 - fixed tool path, fixed arguments
        [
            str(vswhere),
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
        ],
        capture_output=True,
        text=True,
        check=False,
    ).stdout.strip()
    vcvars = pathlib.Path(found) / "VC" / "Auxiliary" / "Build" / "vcvars64.bat"
    if not found or not vcvars.exists():
        return None
    dump = subprocess.run(  # noqa: S602 - a batch file needs cmd; the path comes from vswhere
        f'"{vcvars}" >nul && set',
        shell=True,
        capture_output=True,
        text=True,
        check=False,
    ).stdout
    env = dict(line.split("=", 1) for line in dump.splitlines() if "=" in line)
    return env if "INCLUDE" in env else None


def compiler(requested: str | None) -> tuple[str, dict[str, str]]:
    """The compiler command and the environment to run it in."""
    env = dict(os.environ)
    if requested:
        return requested, env
    for name in ("cc", "gcc", "clang", "cl"):
        if shutil.which(name):
            return name, env
    if sys.platform == "win32" and (vs := visual_studio_env()):
        # the child's PATH does not decide where Windows looks for the program
        cl = shutil.which("cl", path=vs.get("PATH") or vs.get("Path"))
        if cl:
            return cl, vs
    msg = "no C compiler found (set CC or pass --cc)"
    raise SystemExit(msg)


def command(cc: str, library: pathlib.Path, exe: pathlib.Path, sanitize: str | None) -> list[str]:
    """The compile and link command for `cc`."""
    flags = [f"-D{name}={value}" for name, value in defines().items()]
    if pathlib.Path(cc).stem.lower() == "cl":
        lib = library.with_name(library.name + ".lib")
        return [
            cc,
            "/nologo",
            "/W4",
            "/WX",
            "/std:c11",
            f"/I{INCLUDE}",
            *[f.replace("-D", "/D", 1) for f in flags],
            str(SOURCE),
            f"/Fe{exe}",
            f"/Fo{exe.with_suffix('.obj')}",
            "/link",
            str(lib),
        ]
    extra = [SANITIZE_FLAGS[sanitize], "-fno-omit-frame-pointer"] if sanitize else []
    return [
        cc,
        "-std=c11",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-g",
        *extra,
        f"-I{INCLUDE}",
        *flags,
        str(SOURCE),
        "-o",
        str(exe),
        f"-L{library.parent}",
        "-lstrata",
        f"-Wl,-rpath,{library.parent}",
    ]


def main() -> int:
    """Builds and runs the program; returns its exit code."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--library", default=os.environ.get("STRATA_LIBRARY"))
    parser.add_argument("--cc", default=os.environ.get("CC"))
    parser.add_argument("--sanitize", nargs="?", const="address", choices=sorted(SANITIZE_FLAGS))
    args = parser.parse_args()
    if not args.library:
        msg = "pass --library or set STRATA_LIBRARY to the built core"
        raise SystemExit(msg)
    library = pathlib.Path(args.library).resolve()
    if not library.exists():
        msg = f"{library} does not exist; build the core first (cargo build -p strata-core)"
        raise SystemExit(msg)
    cc, env = compiler(args.cc)
    exe = library.parent / ("strata_c_test.exe" if sys.platform == "win32" else "strata_c_test")
    build = command(cc, library, exe, sanitize=args.sanitize)
    subprocess.run(build, env=env, check=True)  # noqa: S603 - the arguments are built above
    run_env = dict(os.environ)
    # the loader finds strata.dll next to the program; elsewhere rpath points at the library
    run_env["PATH"] = f"{library.parent}{os.pathsep}{run_env.get('PATH', '')}"
    return subprocess.run([str(exe)], env=run_env, check=False).returncode  # noqa: S603


if __name__ == "__main__":
    sys.exit(main())
