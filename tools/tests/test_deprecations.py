"""Spec 25.3: `deprecated` entries reach the spec tables and every generated binding.

The schema deprecates nothing yet, so these tests deprecate a few entries of a copy.
Run: python3 -c "import sys; sys.path[:0] = ['tools', 'tools/tests']; import test_deprecations; ..."
"""

from __future__ import annotations

import dataclasses
import pathlib
import subprocess
import sys
import tempfile

import schema_tool
import strata_gen

NOTE = 'since 1.4: use "SET" instead'


def _deprecate(
    model: strata_gen.Model, names: dict[str, str], text: str = NOTE
) -> strata_gen.Model:
    """A copy of `model` whose entries `names` (catalog -> name) say `deprecated = text`."""
    catalogs = dict(model.schema.catalogs)
    for catalog, name in names.items():
        catalogs[catalog] = tuple(
            dataclasses.replace(e, fields={**e.fields, "deprecated": text}) if e.name == name else e
            for e in catalogs[catalog]
        )
    schema = dataclasses.replace(model.schema, catalogs=catalogs)
    return dataclasses.replace(model, schema=schema)


def _model() -> strata_gen.Model:
    return _deprecate(
        strata_gen.load_model(),
        {"commands": "NOP", "properties": "width", "events": "MARK_REACHED"},
    )


def test_the_schema_tool_checks_and_renders_the_marker() -> None:
    """`check` accepts `since X.Y[: note]` only; the spec tables show the marker."""
    model = _model()
    assert schema_tool.check(model.schema) == []
    nop = next(e for e in model.schema.entries("commands") if e.name == "NOP")
    assert schema_tool.deprecation(nop) == ("1.4", 'use "SET" instead')
    assert '**Deprecated since 1.4: use "SET" instead.**' in schema_tool.render_commands(
        model.schema
    )
    message = (
        "commands NOP: deprecated must read 'since X.Y' or 'since X.Y: note'"
        " (the note without control characters, backslashes or triple quotes)"
    )
    for text in ("in 1.4", "since 1.4: a\bb", "since 1.4: a\\b", 'since 1.4: a"""b'):
        bad = _deprecate(strata_gen.load_model(), {"commands": "NOP"}, text)
        assert schema_tool.check(bad.schema) == [message], text
    flagged = strata_gen.load_model()
    catalogs = dict(flagged.schema.catalogs)
    catalogs["commands"] = tuple(
        dataclasses.replace(e, flags=e.flags | {"deprecated"}) if e.name == "NOP" else e
        for e in catalogs["commands"]
    )
    assert schema_tool.check(dataclasses.replace(flagged.schema, catalogs=catalogs)) == [message]
    plain = _deprecate(strata_gen.load_model(), {"diagnostics": "CYCLE"}, "since 2.0")
    assert "**Deprecated since 2.0.**" in schema_tool.render_diagnostics(plain.schema)


def test_rust_and_typescript_carry_the_marker() -> None:
    """Rust `#[deprecated]` and TypeScript `@deprecated` on the IDs and writer methods."""
    model = _model()
    rust = strata_gen.generate("rust", model)
    marker = '#[deprecated(since = "1.4.0", note = "use \\"SET\\" instead")]'
    assert f"    /// `NOP`.\n    {marker}\n    pub const NOP: u16" in rust["ids.rs"]
    assert f"    {marker}\n    pub const MARK_REACHED: u16" in rust["ids.rs"]
    writer = rust["writer.rs"]
    assert f"    {marker}\n    #[allow(deprecated," in writer
    assert writer.count(marker) == 2, "NOP and set_width"
    assert '#[allow(deprecated, reason = "reaches the deprecated setters too")]' in writer
    ts = strata_gen.generate("typescript", model)
    assert '  /** @deprecated since 1.4: use "SET" instead */\n  Nop: 0x' in ts["ids.ts"]
    assert ts["writer.ts"].count('   * @deprecated since 1.4: use "SET" instead\n') == 2
    # without deprecations the output is what is committed
    plain = strata_gen.load_model()
    assert "deprecated" not in strata_gen.generate("rust", plain)["writer.rs"]


def test_python_warns_when_a_deprecated_method_is_called() -> None:
    """Python: a docstring note and a `DeprecationWarning` from the writer method."""
    files = strata_gen.generate("python", _model())
    assert "    # Deprecated since 1.4: use" in files["ids.py"]
    assert "import warnings\n" in files["writer.py"]
    assert (
        "import warnings" not in strata_gen.generate("python", strata_gen.load_model())["writer.py"]
    )
    script = """
import sys
import warnings

sys.path.insert(0, sys.argv[1])
from strata._generated.writer import Batch
with warnings.catch_warnings(record=True) as caught:
    warnings.simplefilter("always")
    Batch().set_width(1, 10.0)
    Batch().set_height(1, 10.0)
    Batch().nop()
assert [str(w.message) for w in caught] == [
    'set_width is deprecated since 1.4: use "SET" instead',
    'nop is deprecated since 1.4: use "SET" instead',
], [str(w.message) for w in caught]
assert all(w.category is DeprecationWarning for w in caught)
assert "Deprecated since 1.4" in (Batch.nop.__doc__ or "")
"""
    with tempfile.TemporaryDirectory() as tmp:
        package = pathlib.Path(tmp) / "strata"
        (package / "_generated").mkdir(parents=True)
        (package / "__init__.py").write_text("", encoding="utf-8")
        for name, text in files.items():
            (package / "_generated" / name).write_text(text, encoding="utf-8")
        subprocess.run(  # noqa: S603 - this interpreter with a fixed script
            [sys.executable, "-I", "-c", script, tmp], check=True
        )
