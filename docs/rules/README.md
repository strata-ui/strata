# Strata rules

Purpose: index of the rules for contributors and AI agents, who owns them and how they change.
Rules state only what tools cannot check; everything a tool can check lives in that tool's configuration.

Scope: organisation-wide. These files are canonical for every repository of the Strata organisation.
Other repositories link here by absolute URL (`https://code.moddingforge.com/strata/strata/-/blob/master/docs/rules/`) and never copy rule text ([repositories.md](repositories.md)).

## Index

| File                                                           | Scope                   | Covers                                                                    |
| -------------------------------------------------------------- | ----------------------- | ------------------------------------------------------------------------- |
| [non-negotiables.md](non-negotiables.md)                       | organisation            | sources of truth, rules N1 to N9                                          |
| [repositories.md](repositories.md)                             | organisation (proposal) | repository model, rule layering, shared configs, sync                     |
| [architecture.md](architecture.md)                             | this repository only    | layout, module boundaries, dependency direction                           |
| [codestyle-general.md](codestyle-general.md)                   | organisation            | language, naming, comments, dead code, suppressions, TODOs, logging, size |
| [codestyle-rust.md](codestyle-rust.md)                         | organisation            | toolchain and MSRV, rustfmt, clippy, idioms                               |
| [codestyle-python.md](codestyle-python.md)                     | organisation            | versions, ruff, pyright, idioms                                           |
| [codestyle-typescript.md](codestyle-typescript.md)             | organisation            | Prettier, ESLint, tsc, idioms                                             |
| [error-handling.md](error-handling.md)                         | organisation            | return codes, diagnostics, panics, binding errors                         |
| [testing.md](testing.md)                                       | organisation            | test kinds, conformance, determinism, coverage, hardware verification     |
| [performance.md](performance.md)                               | organisation            | hot paths, benchmarks, regressions                                        |
| [security.md](security.md)                                     | organisation            | `unsafe`, untrusted input, fuzzing, secrets, CI hardening                 |
| [dependencies.md](dependencies.md)                             | organisation            | adding, licensing, pinning and updating dependencies                      |
| [git-and-prs.md](git-and-prs.md)                               | organisation            | branches, commits, pull requests, review, AI-assisted work                |
| [schema-and-generated-code.md](schema-and-generated-code.md)   | organisation            | schema changes, RFCs, generated code                                      |
| [documentation.md](documentation.md)                           | organisation            | API docs, spec updates, changelog, writing style                          |
| [snippets/workspace-lints.toml](snippets/workspace-lints.toml) | organisation            | Cargo `[workspace.package]` and `[workspace.lints]`                       |

Repository-specific rules (architecture, commands, commit scopes) live in each repository: its `AGENTS.md` section "This repository" and the files it links. They may add to these rules, never relax them.

## How rule files are written

- **Shape.** A 2 to 3 line purpose, a scope line, then one rule per bullet: the rule in bold, a one-line reason, and `Enforced by:` naming a tool, a CI job or "review". _Enforced by: review._
- **Once only.** Each rule exists in exactly one file; other files link to it. Machine-synced copies ([repositories.md](repositories.md#sync-mechanism)) are not second homes. _Enforced by: review; `strata_rules.py check` for synced copies._
- **Tools before prose.** When a tool can check a rule, configure the tool and shorten the prose to a pointer. _Enforced by: review._
- **Short.** Keep each file under about 150 lines; split by topic when it grows. _Enforced by: review._
- **Plain style** as in [documentation.md](documentation.md#repository-documents), and link the spec instead of restating it. _Enforced by: `strata_rules.py check` (broken links and anchors), review._

## Ownership

- **Owners.** The core maintainers own the rule paths (`docs/rules/`, `templates/`, the agent files and the configs listed in `.strata-rules.toml`); approvals follow [git-and-prs.md](git-and-prs.md#review). _Enforced by: GitHub code owners (`.github/CODEOWNERS`, "Require review from Code Owners" in the `master` ruleset) once maintainer teams exist._

## Changing a rule

- **Label and scope.** A rule change uses commit scope `rules` and the PR label `rules`. _Enforced by: commitlint, `strata_rules.py pr` (rule paths are listed in `.strata-rules.toml`)._
- **Rule and enforcement together.** Change the text and its tool config or CI job in the same PR. _Enforced by: review._
- **Delete, do not deprecate.** Remove obsolete rules, their configs and links instead of marking them. _Enforced by: review; the link check fails on dangling links._
- **New lints land green.** A new lint that fails existing code lands together with the fixes, or first as a report in the soft-limit job with a tracking issue. _Enforced by: CI._
- **Satellite impact.** When synced files, shared configs or reusable CI files change, the PR describes what satellites must do. _Enforced by: PR template._
- **Stable file names.** Satellites link to these files by URL; rename or delete one only after updating the links found by a code search across the organisation. _Enforced by: review._

## Propagation to satellite repositories

1. **Rule text** is linked by URL to `master`, so every repository reads the current text.
2. **Synced copies** (non-negotiables block, Claude notes, formatter and linter configs) are pinned: each satellite records a `strata` commit in `.strata-rules.toml`, its CI checks the copies against that commit, and a weekly job opens a PR that moves the pin to `master` and rewrites the copies.
3. **Reusable workflows** are called from `strata-ui/strata` (`uses: strata-ui/strata/.github/workflows/<file>.yml@<commit>`) at the same pinned commit and move with it.
4. **Shared config packages** (proposal, npm) are versioned and updated by the dependency bot.

Details: [repositories.md](repositories.md).

## Checks without a dedicated tool

`.github/scripts/strata_rules.py` implements the checks no standard tool offers; each belongs to the rule it enforces.

| Check                                                  | Rule                                                        |
| ------------------------------------------------------ | ----------------------------------------------------------- |
| synced copies match their canonical source             | [repositories.md](repositories.md#sync-mechanism)           |
| relative links and anchors, no em dashes               | [documentation.md](documentation.md#repository-documents)   |
| `TODO(#123): ...` format                               | [codestyle-general.md](codestyle-general.md#comments)       |
| `unsafe_code` allowed only in FFI/platform paths       | N5 in [non-negotiables.md](non-negotiables.md)              |
| every crate inherits `[workspace.lints]`               | [codestyle-rust.md](codestyle-rust.md#formatting-and-lints) |
| DCO sign-off, breaking-change footer, `rules` label    | [git-and-prs.md](git-and-prs.md#commits-and-pr-titles)      |
| conformance change per behavior change, hardware label | N8, N9 in [non-negotiables.md](non-negotiables.md)          |
| soft size limits (report only)                         | [codestyle-general.md](codestyle-general.md#structure)      |
