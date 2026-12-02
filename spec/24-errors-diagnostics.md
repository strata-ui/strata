# 24 Errors and diagnostics

Strata distinguishes three kinds of errors: return codes of the C functions (synchronous), diagnostics about individual commands (asynchronous, as an event) and lint hints (debug mode only).

## 24.1 Return codes

| Code | Name | Meaning | Recommended reaction |
| --- | --- | --- | --- |
| 0 | `STRATA_OK` | success | |
| −1 | `STRATA_E_INVALID_ARGUMENT` | null pointer, event buffer too small, wrong `struct_size` | programming error; throw an exception |
| −2 | `STRATA_E_BAD_MAGIC` | the buffer does not start with `STRA` | programming error |
| −3 | `STRATA_E_UNSUPPORTED_VERSION` | `format_version` or `abi_version` does not match | library and binding do not match; clear message |
| −4 | `STRATA_E_MALFORMED_BUFFER` | lengths in the header are inconsistent | programming error in the buffer writer |
| −5 | `STRATA_E_NOT_UI_THREAD` | call from the wrong thread | programming error |
| −6 | `STRATA_E_SHUT_DOWN` | context shut down | stop calling |
| −7 | `STRATA_E_PLATFORM` | platform error at startup (no display, Wayland connection failed) | message to the user, possibly headless |
| −8 | `STRATA_E_OUT_OF_MEMORY` | memory exhausted | exit |
| −9 | `STRATA_E_GPU_UNAVAILABLE` | GPU explicitly requested but not available | restart with `auto` or `software` |
| −10 | `STRATA_E_ALREADY_INITIALIZED` | second context | programming error |
| −11 | `STRATA_E_INTERNAL` | internal error (caught panic); context damaged | save diagnostics, `strata_shutdown`, restart the app |

## 24.2 Diagnostics

Diagnostics arrive as the event `DIAGNOSTIC`:

| Field | Content |
| --- | --- |
| `sub` | severity: `info`, `warning`, `error` |
| `node` | affected node or 0 |
| `a` | index of the command in the buffer |
| `b` | diagnostic code (24.3) |
| `v.u32[0]` | batch ID |
| `v.u32[1]` | opcode of the command |
| `v.u32[2..3]` | DataRef to an English message for developers (UTF-8) |

In debug builds, bindings SHOULD surface diagnostics as an exception or a clearly visible log message with command name, node and property name (resolved from the schema), and in release builds only log them. A core MAY merge diagnostics of the same kind per batch (message "and 41 more"), but MUST report at least the first one completely.

## 24.3 Diagnostic codes

<!-- GENERATED:diagnostics -->

| Code | Name | Severity | Meaning |
| --- | --- | --- | --- |
| 1 | `UNKNOWN_OPCODE` | warning | Unknown opcode; command skipped. |
| 2 | `UNKNOWN_NODE` | error | The node does not exist. |
| 3 | `NODE_EXISTS` | error | CREATE with an ID already in use. |
| 4 | `WRONG_NODE_TYPE` | error | The command does not fit the node type. |
| 5 | `UNKNOWN_PROPERTY` | warning | Unknown property ID. |
| 6 | `PROPERTY_NOT_APPLICABLE` | warning | The property does not apply to this node type. |
| 7 | `INVALID_VALUE` | error | Invalid value (enum out of range, NaN where not allowed, wrong unit). |
| 8 | `DATA_OUT_OF_RANGE` | error | DataRef points outside the data area. |
| 9 | `INVALID_UTF8` | error | Text is not valid UTF-8. |
| 10 | `CYCLE` | error | Attaching would create a cycle. |
| 11 | `INVALID_PARENT` | error | This node type may not have this parent or this child. |
| 12 | `UNKNOWN_RESOURCE` | error | The resource does not exist. |
| 13 | `RESOURCE_DECODE_FAILED` | error | The resource could not be decoded or compiled. |
| 14 | `TEMPLATE_ERROR` | error | Error while compiling or instantiating a template. |
| 15 | `UNSUPPORTED_ON_PLATFORM` | info | Not available on this platform; fallback active. |
| 16 | `PERMISSION_DENIED` | error | Action denied by the system or the user. |
| 17 | `LIMIT_EXCEEDED` | error | A limit was exceeded (see spec/05). |
| 18 | `MALFORMED_DATA` | error | A sub-format in the data area is malformed. |
| 19 | `WRONG_THREAD` | error | Call from the wrong thread. |
| 20 | `BATCH_REJECTED` | error | Buffer with flag STRICT discarded completely because of an error. |
| 100 | `LINT_MISSING_ROLE` | warning | Activatable node without a role. |
| 101 | `LINT_MISSING_LABEL` | warning | Interactive node without an accessible name. |
| 102 | `LINT_LOW_CONTRAST` | warning | Text contrast below 4.5:1 (or 3:1 from 18.66 px bold or 24 px). |
| 103 | `LINT_ORPHAN_NODE` | info | Node neither attached nor a root at the end of the frame. |
| 104 | `LINT_SMALL_TARGET` | info | Interactive area smaller than 24 x 24 px. |
| 105 | `LINT_FOCUS_UNREACHABLE` | warning | Focusable node is not visible or is disabled. |

<!-- /GENERATED:diagnostics -->

Codes from 100 on are lint hints ([18](18-accessibility-agents.md), 18.6). They are only produced with `STRATA_INIT_DEBUG`, `DEBUG_SET` bit 2 or the buffer flag `VALIDATE`.

## 24.4 Logging

The core logs according to the environment variable `STRATA_LOG` (`error`, `warn`, `info`, `debug`, `trace`, also per module like `strata::layout=debug`) to standard error or the system log (Android Logcat, browser console). With `STRATA_TRACE=file.json` it writes a timeline in Chrome trace format ([27](27-testing-tools.md)).

## 24.5 Crash behavior

- If the core catches a panic, it writes a summary (version, platform, last batch, stack) to the log and from then on answers with `STRATA_E_INTERNAL`.
- In remote mode, the host only ends the affected context and closes the connection with `CLOSE`.
- The core MUST NEVER end the process (no `abort` except for memory errors that Rust itself cannot catch).
