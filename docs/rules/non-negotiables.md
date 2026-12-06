# Non-negotiable rules

Purpose: the order of the sources of truth and the few rules that hold in every Strata repository without exception.
Agents must see them without following links, so every repository's `AGENTS.md` carries a machine-synced copy of the block below.

Scope: organisation-wide. This file is canonical. Edit only here, then run `python3 .github/scripts/strata_rules.py sync`; CI fails while a copy differs ([sync mechanism](repositories.md#sync-mechanism)).
The block contains no links because it is copied into other repositories; rationale and links follow below it.

## Rules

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

## Rationale and details

| Rules      | Why they exist                                                                                     | Details                                                                                                                                                 |
| ---------- | -------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Sources    | One normative source per fact; everything else is generated or links to it.                        | [schema-and-generated-code.md](schema-and-generated-code.md), [spec README](../../spec/README.md)                                                       |
| N1, N2     | Callbacks break with garbage collectors, threads and ownership; widgets in the core freeze design. | [architecture.md](architecture.md), [spec 01](../../spec/01-overview.md)                                                                                |
| N3, N4     | Hand-typed IDs and edited generated code drift silently between languages.                         | [schema-and-generated-code.md](schema-and-generated-code.md)                                                                                            |
| N5, N6, N7 | The core runs inside other people's processes and reads untrusted data.                            | [security.md](security.md), [spec 26](../../spec/26-security.md)                                                                                        |
| N8, N9     | Conformance tests are what makes "every language" true; platform behavior cannot be simulated.     | [testing.md](testing.md), [spec 27](../../spec/27-testing-tools.md), [spec 29.6](../../spec/29-project-roadmap.md#296-rules-for-working-with-ai-agents) |
