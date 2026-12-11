# Testing

Purpose: which kinds of tests exist, where they live and what every change brings.
The conformance suite is the main quality lever across languages (spec 27.1); N8 and N9 in [non-negotiables.md](non-negotiables.md) make it and hardware verification mandatory.

Scope: organisation-wide.

## Test kinds

| Kind                   | Where                                                   | Checks                                                              |
| ---------------------- | ------------------------------------------------------- | ------------------------------------------------------------------- |
| Unit                   | next to the code: `#[cfg(test)]`, `tests/`, `*.test.ts` | one module, including its error paths                               |
| Conformance            | `conformance/<part>/`, parts as in spec 27.1            | language-neutral behavior of the core and of every binding          |
| Layout                 | `conformance/layout/`                                   | node rectangles against the browser reference (spec 27.1)           |
| Render                 | `conformance/render/`                                   | images: CPU bit-exact, GPU within tolerance (spec 27.1)             |
| Interaction            | `conformance/interaction/`                              | headless input scripts: focus, keyboard, text input                 |
| Recording              | `conformance/record/`                                   | `.strec` content, redaction and replay (spec 27.4, 27.5); core only |
| Fuzzing                | `fuzz/` per crate                                       | see [security.md](security.md#untrusted-input)                      |
| Benchmarks             | `bench/`                                                | see [performance.md](performance.md#measuring)                      |
| Manual platform checks | checklist in spec 27.3                                  | see [below](#manual-hardware-verification)                          |

## Rules

- **Conformance case format.** One case per file; the ID that N8 requires is the `id` field (`<part>/<name>`), the spec section the `spec` field (`<chapter file>#<section anchor>`), as in [conformance/writer/hello.json](../../conformance/writer/hello.json). Why: every test traces to the spec and back. _Enforced by: review._
- **`no-conformance-change` is for unchanged behavior only:** build fixes, refactors, performance work with identical output. The reviewer confirms the label. _Enforced by: `strata_rules.py pr`, review._
- **Bug fixes start with a failing test** that reproduces the bug. _Enforced by: review._
- **Negative tests.** Every validation rule has a test with invalid input that asserts the diagnostic or return code. _Enforced by: review._
- **Every binding runs the suite.** Each Tier-1 binding has a runner that maps the neutral operations to its layer-1 API (spec 27.1); Tier-2 bindings run it at their pinned schema version. _Enforced by: the binding's CI test job._
- **Reference outputs are produced, not typed.** Expected bytes, rectangles and images come from the documented reference process (browser for layout, headless CPU renderer for images); the PR names the command used. _Enforced by: review._

## Determinism

- **No real time, network or system state.** Tests use the debug clock (`DEBUG_ADVANCE_TIME`, spec 27.1), bundled fonts, fixed seeds and headless windows (`STRATA_INIT_HEADLESS`), and never depend on test order. Why: a flaky test teaches people to ignore red CI. _Enforced by: CI runs tests in parallel on three operating systems; review._
- **Flaky tests are bugs.** Fix or delete a flaky test with an issue; CI never retries until green. _Enforced by: no retry steps or re-run automation in the workflows, review._
- **Wrong tests are corrected openly,** in their own commit that says why the old expectation was wrong ([never weaken a check](codestyle-general.md#dead-code-and-suppressions)). _Enforced by: review._

## Coverage

- **Core line coverage of at least 80 % (soft target).** CI reports it with cargo-llvm-cov but does not fail on it; a PR that lowers it says why. Why: coverage shows blind spots, while a hard gate invites tests without assertions. _Enforced by: coverage report in CI, review._

## Manual hardware verification

- **Which changes.** Anything that changes platform behavior: window gestures and title bars, materials, IME, screen readers, menus, scaling, embedding adapters (N9).
- **How.** The author adds the label `needs-hardware-verification` and lists the affected spec 27.3 items in the PR. A maintainer with the hardware runs them, comments the results (OS version, device, pass or fail per item) and removes the label. _Enforced by: `strata_rules.py pr` fails while the label is present._
- **During the migration** (exception of 2026-12-06, [git-and-prs.md](git-and-prs.md#migration-exceptions-2026-12-06)) the label does not block the merge: `strata_rules.py pr` only warns, the author copies the items into the issue "Hardware verification backlog", and a maintainer ticks them off there with the results. _Enforced by: `hardware_level` in `.strata-rules.toml`, review._
- **Agents** cannot run these checks; they add the label or ask for it, and list the items as unverified. _Enforced by: review._
- **Before each release** the full checklist of spec 27.3 runs on every platform. _Enforced by: release checklist (to be written with the first release)._
