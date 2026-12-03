# AGENTS.md

Strata is one UI core for every programming language: apps write binary commands into a buffer, a Rust core computes layout, renders on the GPU and reports events back the same way.
This repository (`strata`) holds the spec, the schema, the core, `strata-host`, the generator, the Tier-1 bindings, the conformance suite and the organisation-wide rules.
Binding layer 2 for Python and TypeScript and the Qt adapter (`adapters/qt/`) move to their own repositories at 1.0 ([planned split](docs/rules/repositories.md#planned-split-at-10)); keep them in their own directories.

This file is the entry point for AI agents and humans, independent of the tool. Claude Code reads it through [CLAUDE.md](CLAUDE.md).
It is an index: details live in the linked files, so keep it short.

## Organisation-wide rules

Canonical for every Strata repository: [docs/rules/](docs/rules/README.md).
The block below is synced from [docs/rules/non-negotiables.md](docs/rules/non-negotiables.md). Edit it there, then run `python3 .github/scripts/strata_rules.py sync`.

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

### Rule documents

| Topic                                                           | File                                                                                                                             |
| --------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| Index, ownership, how to change a rule                          | [README.md](docs/rules/README.md)                                                                                                |
| Repositories, shared configs, rule sync (proposal)              | [repositories.md](docs/rules/repositories.md)                                                                                    |
| Naming, comments, dead code, TODOs, logging, size limits        | [codestyle-general.md](docs/rules/codestyle-general.md)                                                                          |
| Rust, Python, TypeScript                                        | [Rust](docs/rules/codestyle-rust.md), [Python](docs/rules/codestyle-python.md), [TypeScript](docs/rules/codestyle-typescript.md) |
| Return codes, diagnostics, panics, binding exceptions           | [error-handling.md](docs/rules/error-handling.md)                                                                                |
| Test kinds, conformance, determinism, coverage, hardware checks | [testing.md](docs/rules/testing.md)                                                                                              |
| Hot paths, benchmarks, regressions                              | [performance.md](docs/rules/performance.md)                                                                                      |
| `unsafe`, fuzzing, secrets                                      | [security.md](docs/rules/security.md)                                                                                            |
| Adding and updating dependencies, licenses                      | [dependencies.md](docs/rules/dependencies.md)                                                                                    |
| Branches, commits, pull requests, review, AI-assisted work      | [git-and-prs.md](docs/rules/git-and-prs.md)                                                                                      |
| Schema changes, RFCs, generated code                            | [schema-and-generated-code.md](docs/rules/schema-and-generated-code.md)                                                          |
| API docs, spec updates, changelog                               | [documentation.md](docs/rules/documentation.md)                                                                                  |

## This repository

- Layout, module boundaries and dependency direction: [architecture.md](docs/rules/architecture.md) (specific to this repository).
- Spec index: [spec/README.md](spec/README.md). The spec is English like everything else ([language rule](docs/rules/codestyle-general.md#language-and-naming)).
- Current work: Phase 2, in the order of the table in [implementation-status.md](docs/implementation-status.md#phase-2) (phase 1, [spec 29.5](spec/29-project-roadmap.md#295-phase-1-in-detail), is done).

### Workflow

1. Read the spec sections and schema entries the task touches before writing code.
2. Work in small, complete steps: one concern per pull request, each step ends with green checks ([pull requests](docs/rules/git-and-prs.md#pull-requests)).
3. Add or update tests with every change ([testing.md](docs/rules/testing.md)).
4. After editing `schema/`, run `python3 tools/schema_tool.py render` and commit the result ([changing the schema](docs/rules/schema-and-generated-code.md#changing-the-schema)).
5. Platform behavior changed: label the PR `needs-hardware-verification` and list the spec 27.3 items to check ([testing.md](docs/rules/testing.md#manual-hardware-verification)).
6. A check fails and you think the rule is wrong: say so and propose a rule change; never weaken the check ([suppressions](docs/rules/codestyle-general.md#dead-code-and-suppressions)).

### Before you finish

Run what applies; the CI workflow ([.github/workflows/ci.yml](.github/workflows/ci.yml)) runs all of it.

```sh
python3 tools/schema_tool.py verify               # spec tables match the schema
python3 .github/scripts/strata_rules.py check     # synced blocks, links, TODO format, unsafe placement
ruff format --check . && ruff check . && pyright  # Python
npx prettier --check .                            # Markdown, YAML, JSON, JS, TS formatting
# once the Cargo workspace exists:
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
# once bindings/typescript exists:
npx eslint --max-warnings 0 . && npx tsc -p bindings/typescript --noEmit
```
