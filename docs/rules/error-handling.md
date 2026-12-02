# Error handling

Purpose: how failures travel through the stack: return codes, diagnostics, panics and binding errors.
The behavior is normative in [spec 24](../../spec/24-errors-diagnostics.md) and [spec 02.4](../../spec/02-c-abi.md); this file covers how code follows it.

Scope: organisation-wide.

## Which channel

| Situation                                               | Channel                                                            |
| ------------------------------------------------------- | ------------------------------------------------------------------ |
| The call itself is invalid (arguments, thread, version) | negative return code, synchronous (spec 24.1)                      |
| One command in a buffer is invalid                      | `DIAGNOSTIC` event, the command is skipped (spec 24.2, 3.6)        |
| A hint for developers                                   | lint diagnostic, debug mode only (spec 24.3)                       |
| A bug in the core (broken invariant)                    | panic, caught at the C boundary as `STRATA_E_INTERNAL` (spec 24.5) |

## Core (Rust)

- **Bad input is never a panic.** Invalid buffers, resources and arguments produce a `Result::Err` or a diagnostic. Why: app bugs and hostile data must not crash the host process (N6). _Enforced by: fuzzing, clippy `unwrap_used`, `expect_used`, `panic`._
- **No `unwrap`, `expect` or `panic!` outside tests**, except for a proven invariant: then use `expect("invariant: <why this cannot fail>")` under `#[expect(clippy::expect_used, reason = "...")]`. _Enforced by: the clippy lints above with test exemptions in [clippy.toml](../../clippy.toml), `allow_attributes_without_reason`._
- **Panics stop at the C boundary.** Every exported function wraps its body in `catch_unwind`, returns `STRATA_E_INTERNAL` and marks the context as broken (spec 02.4). The library is never built with `panic = "abort"`. _Enforced by: an FFI test that triggers a panic through a test-only hook, review of `Cargo.toml` profiles._
- **Never end the process** (spec 24.5). _Enforced by: clippy `exit`, review._
- **Typed errors with context.** Error enums carry what failed and where (node ID, opcode, offset). They become diagnostic codes in exactly one place, the command apply loop, using the generated codes (N3). Why: one mapping, no drift. _Enforced by: review._
- **Diagnostic messages** are English developer messages (spec 24.2) in the style of [codestyle-general.md](codestyle-general.md#messages-and-logging). _Enforced by: conformance `kernel` tests compare codes; review for the text._

## Bindings

- **Return codes become the language's errors.** Python raises subclasses of `strata.StrataError`, TypeScript throws subclasses of `StrataError` with a `code` property, Rust returns `Result<T, strata::Error>`; one class or variant per code from spec 24.1. _Enforced by: binding unit tests for every code, review._
- **Diagnostics follow spec 24.2:** loud in debug builds (exception or visible log with command, node and property name resolved from the schema), logged in release builds. _Enforced by: binding tests._
- **Unknown event types are skipped**, never an error (spec 25.2). _Enforced by: conformance `reader` tests with unknown types._
- **Errors are never swallowed.** Every handler handles the error, adds context and re-raises, or reports it. An exception raised by app code in an event handler propagates out of the binding's event loop unchanged. _Enforced by: ruff `BLE` and `TRY`, ESLint `no-empty`, review._
