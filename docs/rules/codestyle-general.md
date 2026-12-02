# General code style

Purpose: conventions that are the same in every language. The language files add tool settings and idioms; error handling has [its own file](error-handling.md).

Scope: organisation-wide.

## Language and naming

- **English everywhere.** Identifiers, comments, docs, the spec, commit messages, log and error messages are English. Why: contributors and users are international. _Enforced by: rustc `non_ascii_idents` (Rust identifiers), review._
- **Schema names verbatim.** Names from the schema (`font_size`, `SET_BULK`, `TextChanged`) are used as they are, converted only by the naming table in [spec 23.5](../../spec/23-bindings.md). Why: one name per concept across all languages. _Enforced by: the generator, review._
- **One term per spec term.** When code needs a term from the spec, use the exact term from the schema or the glossary ([spec 00](../../spec/00-glossary.md)) and keep using it. _Enforced by: review._
- **Readable names.** No abbreviations beyond common ones (`id`, `ffi`, `a11y`, `ui`, `rect`, `px`); booleans read as predicates (`is_visible`, `has_focus`); functions are verbs, types are nouns. _Enforced by: review._

## Structure

- **One responsibility per module.** Each module starts with a doc comment that says what it owns. _Enforced by: review; documentation lints for module docs._
- **Soft size limits.** Files up to about 500 lines, functions up to about 60 lines. Exceeding a limit needs one sentence of justification in the MR description. Why: small units are easier to review, test and replace. _Enforced by: soft-limit CI job (warnings only), MR template, review._
- **Explicit dependencies.** No global mutable state; state lives in the context object or is passed in. Why: hidden state breaks tests and threading. _Enforced by: Rust edition 2024 forbids references to `static mut`; review._
- **Side effects at the edges.** Prefer plain data and pure functions; keep I/O, OS calls and clocks in few, named places. _Enforced by: review._

## Comments

- **Comments explain why.** State constraints, invariants and reasons; do not narrate what the code does. _Enforced by: review._
- **Cite the spec.** Code that implements normative behavior names the section, for example `// spec 11.7: snap edges to whole physical pixels`. Why: traceability in both directions. _Enforced by: review._
- **TODOs are tracked.** Write `TODO(#123): what and why`; in satellite repositories `TODO(strata/strata#123): ...`. Other markers (FIXME, XXX, HACK) are not allowed. Why: untracked TODOs rot. _Enforced by: `strata_rules.py check`._

## Dead code and suppressions

- **No dead code.** Delete unused functions, parameters, flags and commented-out code; history is in git. _Enforced by: compiler warnings, ruff `F` and `ERA`, `noUnusedLocals`, review._
- **Suppressions are narrow and explained.** A suppression names the exact lint and gives a reason: `#[expect(clippy::cast_possible_truncation, reason = "...")]`, `# noqa: S603 (reason)`, `// eslint-disable-next-line rule-name -- reason`. Blanket suppressions are not allowed. _Enforced by: clippy `allow_attributes_without_reason`, ruff `PGH`, review._
- **Never weaken a check to get green.** Do not loosen a lint, skip a test or relax a config to make a change pass; fix the cause or change the rule through [README.md](README.md#changing-a-rule). _Enforced by: review; config files are rule paths (`rules` label)._

## Messages and logging

- **Message style.** Error and log messages are English, start lower-case, have no trailing period and name the failing value: `node 42: unknown property 0x0123`. Why: easy to grep and consistent across languages. _Enforced by: review._
- **Logging, not printing.** Library code logs through the core's logging facade (`STRATA_LOG`, spec 24.4) or the language's standard logging; it never prints. _Enforced by: clippy `print_stdout` and `print_stderr`, ruff `T20`, ESLint `no-console`._
- **Levels.** `error`: an operation failed; `warn`: degraded but continuing; `info`: lifecycle events, never per frame; `debug` and `trace`: details. Logging on hot paths: [performance.md](performance.md#hot-paths). _Enforced by: review._
- **No sensitive data in logs.** See [security.md](security.md#secrets-and-sensitive-data).
