# AGENTS.md

<!-- Template for Strata satellite repositories (docs/rules/repositories.md in strata/strata).
     Replace every <...> placeholder, then delete this comment. -->

<One sentence: what this repository is.> It is part of Strata, one UI core for every programming language.

This file is the entry point for AI agents and humans, independent of the tool. Claude Code reads it through `CLAUDE.md`.
It is an index: details live in the linked files, so keep it short.

## Organisation-wide rules

The rules of the Strata organisation are canonical in one place: https://code.moddingforge.com/strata/strata/-/blob/master/docs/rules/README.md.
Link to them; never copy rule text into this repository.

The block below is a machine-synced copy of `docs/rules/non-negotiables.md` at the `strata` commit pinned in `.strata-rules.toml`. Do not edit it here; CI fails while it differs.

<!-- SYNCED:non-negotiables -->

### Sources of truth

1. `schema/strata.schema.toml` in `strata/strata`: every ID, type and default value.
2. The spec (`spec/`): behavior. If schema and spec disagree, the schema wins.
3. The rule documents (`docs/rules/` in `strata/strata`): how we work. Repository rules may add to them, never relax them.

Deviating from schema or spec requires an accepted RFC (spec 29.3), never a silent change in code.

### Non-negotiable rules

- **N1 No callbacks across the language boundary.** The core never calls into app code; everything flows back as events (spec 01, decision D-002). _Enforced by: the C ABI has no function-pointer parameters (spec 02), review._
- **N2 No widgets in the core.** Widgets are templates (spec 21). The only exceptions are the smart primitives `input` and `scroll` and the native components of spec 21 (today only `DataGrid`). _Enforced by: review; a new native component needs an RFC._
- **N3 IDs only from the schema.** Opcodes, property IDs, enum values and defaults are generated constants, never typed by hand. _Enforced by: generated code, conformance `writer` and `reader` tests, review._
- **N4 Generated code is never edited by hand.** Change the schema, the generator backend or binding layer 2 instead. _Enforced by: CI regenerates and fails on any diff; `schema_tool.py verify`._
- **N5 `unsafe` only at the edges.** Allowed only in FFI and platform modules (in `strata`: `core/src/ffi`, `core/src/platform`), every block with a `// SAFETY:` comment and covered by Miri where Miri can run. _Enforced by: lint `unsafe_code = "deny"`, `strata_rules.py check` (allowed paths), clippy `undocumented_unsafe_blocks`, Miri CI job._
- **N6 Parsers are total.** No input (buffer, sub-format, resource, template, style package) may cause a panic, an endless loop, unbounded memory use or undefined behavior (spec 26.2). _Enforced by: fuzzing and negative conformance tests in CI._
- **N7 No network access in the core, no telemetry anywhere.** Exceptions: resources the app explicitly requests in the web build, and the transport of `strata-host` (spec 26.2). _Enforced by: clippy `disallowed_types`, cargo-deny bans, review._
- **N8 Every behavior change ships with conformance tests.** Each test has a unique ID and names the spec section it checks (spec 27.1). _Enforced by: `strata_rules.py pr` (a `feat` or `fix` PR touching code needs a `conformance/` change or the reviewed `no-conformance-change` label), review._
- **N9 A human verifies platform behavior on real hardware before merge.** IME, screen readers, window gestures, materials (checklist in spec 27.3). _Enforced by: `strata_rules.py pr` fails while the `needs-hardware-verification` label is present, and the required status checks block the merge until a maintainer has verified and removed the label. Migration exception (2026-12-06): the check only warns and the items are tracked in the issue "Hardware verification backlog"._

<!-- /SYNCED:non-negotiables -->

## This repository

- <What lives here, the directory layout and module boundaries.>
- <Which organisation rule files apply, for example codestyle-rust.md and testing.md.>
- <Rules that hold only here. They may add to the organisation rules, never relax them.>

### Before you finish

```sh
<the formatter, lint and test commands of this repository, the same ones CI runs>
```
