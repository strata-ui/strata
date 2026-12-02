# Python code style

Purpose: versions, formatter, linters, type checking and idioms for all Python code (bindings, `strata-qt`, tools, conformance runners).
General rules are in [codestyle-general.md](codestyle-general.md), the error model in [error-handling.md](error-handling.md).

Scope: organisation-wide.

## Versions

- **Shipped code supports CPython 3.10+** (spec 23.6), and PyPy where possible. _Enforced by: ruff `target-version`, pyright `pythonVersion`, CI test matrix with 3.10 and the newest release._
- **Repository tooling may use 3.11+** (`tools/`, `.gitlab/scripts/`, for `tomllib`). _Enforced by: ruff `per-file-target-version`, pyright `executionEnvironments`._
- **Layers 0 and 1 use the standard library only** (`ctypes`, `struct`, spec 23.6); NumPy is an optional extra for `SET_BULK`. Why: installing Strata must not pull in a dependency tree. _Enforced by: review of `pyproject.toml` ([dependencies.md](dependencies.md))._

## Tools

- **Ruff formats and lints** with [ruff.toml](../../ruff.toml): line length 100, an explicit rule list with one comment per family. The pinned version is `required-version` in that file. _Enforced by: `ruff format --check .` and `ruff check .` in CI; ruff refuses to run in another version._
- **Pyright in strict mode** with [pyrightconfig.json](../../pyrightconfig.json), plus checks beyond strict (implicit overrides, import cycles, unnecessary `type: ignore`). The pinned version is the `pyright-version` input of [python.yml](../../.gitlab/ci/python.yml). _Enforced by: `pyright` in CI._

## Idioms

- **Complete types.** Every function is annotated; no `Any` in signatures (use `object`, protocols or generics); packages ship `py.typed`. _Enforced by: ruff `ANN`, pyright strict, review for `py.typed`._
- **Docstrings in Google style** for public modules, classes and functions. _Enforced by: ruff `D` with the Google convention._
- **Value types** are `@dataclass(frozen=True, slots=True)`; schema enums are `enum.IntEnum` and flags `enum.IntFlag` (spec 23.5). _Enforced by: generator, review._
- **Keyword-only options.** Optional and boolean parameters come after `*`. Why: call sites stay readable and parameters can be added safely. _Enforced by: ruff `FBT`, review._
- **Absolute imports only.** _Enforced by: ruff `TID252`._
- **`pathlib` and f-strings**, no `os.path` or `%` formatting (logging uses lazy `%s` arguments). _Enforced by: ruff `PTH`, `UP`, `G`._
- **Exceptions** are specific types, raised with `raise ... from err` when wrapping another error. _Enforced by: ruff `TRY`, `B`._
- **Tests** use pytest, live in `tests/` and are named `test_*.py`. _Enforced by: ruff `PT`, CI test job._
