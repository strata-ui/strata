# Repositories and rule distribution (proposal)

Purpose: which code lives in which repository, which rules are organisation-wide and which are local, and how shared rules and tool configs reach every repository without copy and paste.

Scope: organisation-wide. Status: proposal. The organisation is the GitLab group `strata` at `https://code.moddingforge.com/strata` ([RFC 0001](../../spec/rfcs/0001-gitlab-hosting.md)); only `strata/strata` exists so far.

## Repository model

| Repository                                      | Contents                                                                                                                                                                                               | Why it is separate                                                                      |
| ----------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------- |
| `strata` (this one)                             | spec, schema, core, `strata-host`, `strata-gen`, Tier-1 bindings (Python, Rust, TypeScript), the shared Qt core, standard style, conformance suite, tools, org rules; parts move out at 1.0, see below | schema, core, generated bindings and conformance tests must change atomically in one MR |
| `strata-python`, `strata-typescript` (from 1.0) | layer 2 of the Python and TypeScript bindings, their docs and examples                                                                                                                                 | own release cycle and maintainers                                                       |
| `strata-qt` (from 1.0)                          | shared Qt core in C++ and its Python package (spec 19.8, D-020)                                                                                                                                        | C++ and Qt toolchain, Qt in CI, own release cycle                                       |
| `strata-styles-<name>`                          | Fusion, Fluent 2, Material 3, community styles (spec 22.6)                                                                                                                                             | own release cycle, designers as maintainers                                             |
| `strata-bindings-<lang>`                        | Tier-2 bindings: C#, Go, Kotlin and others (spec 23.7)                                                                                                                                                 | own toolchains and maintainers; generated with `strata-gen` at a pinned schema version  |
| `strata-wpf`, `strata-gtk`                      | host adapters (spec 19.7), later                                                                                                                                                                       | .NET or C toolchains, own release cycle                                                 |
| `strata-examples`                               | larger showcase apps (small examples used by tests stay in `strata/examples/`)                                                                                                                         | depend on released packages only                                                        |
| `strata-website`                                | documentation site                                                                                                                                                                                     | web toolchain, content contributors                                                     |
| `templates`                                     | group-level merge request templates, starter CI for satellites                                                                                                                                         | GitLab reads group description templates from one project of the group                  |

- **Rule of thumb.** Keep code in `strata` if it must change together with the schema, the C ABI or the conformance suite. Move it out only when it has its own release cycle, its own maintainers, or a different license or toolchain. _Enforced by: review of new repositories by the core maintainers._
- **Released versions only.** Satellites depend on released versions of `strata` (schema version, crates, packages), never on `master`. Why: the schema may change on `master` at any time before 1.0. _Enforced by: lockfiles, review._

## Planned split at 1.0

Until 1.0 the schema changes with every draft (spec 25.4), so all Tier-1 bindings stay in `strata` and change in the same MR as the schema. At the 1.0 release the parts with their own release cycle and toolchain move to their own repositories.

| Stays in `strata`                                                                        | Moves at 1.0                                                                                                          |
| ---------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `bindings/python/`: native library, layers 0 and 1, conformance runner, benchmarks       | `bindings/python-ui/` (layer 2) to `strata-python`; `adapters/qt/` (shared Qt core and `strata-ui-qt`) to `strata-qt` |
| `bindings/typescript/`: `@strata-ui/core`, `@strata-ui/web`, layer 1, conformance runner | `bindings/typescript-ui/` (`@strata-ui/jsx`, `@strata-ui/widgets`) to `strata-typescript`                             |
| `bindings/rust/`: all crates (same Cargo workspace as the core, no extra toolchain)      | nothing; reviewed again at 1.0                                                                                        |

Preparation, so that the move is a directory cut and not a refactoring:

- **One directory per future repository.** Code that moves at 1.0 lives only in its directory from the first commit, with its own `pyproject.toml`, `package.json` or `CMakeLists.txt`. _Enforced by: review._
- **One-way dependency.** Moving code depends on the staying package only through its public layer-1 API (the Qt core: only the C ABI through `StrataQtCoreApi`, spec 19.8), declared as an ordinary package dependency; staying code never imports moving code, and tests do not cross the boundary. _Enforced by: review; proposal: an import check in `strata_rules.py check`._
- **Separate distributions from the first release.** The staying and the moving parts are published as separate packages (spec 28.3), so the split changes no package names and no install instructions. _Enforced by: release review._
- **Own CI job per directory.** Each moving directory has its own CI job with `rules:changes`, so Qt and other heavy dependencies only run when that code changes. _Enforced by: review of the CI configuration._
- **The move itself.** `git filter-repo` with history into the new repository, set up as in [creating a satellite repository](#creating-a-satellite-repository); from then on it depends on released `strata` versions only. _Enforced by: release checklist._

## Rule layering

| Layer               | Lives in                                                    | Examples                                                                          |
| ------------------- | ----------------------------------------------------------- | --------------------------------------------------------------------------------- |
| Organisation-wide   | `strata/docs/rules/` (canonical), linked by URL everywhere  | code style, commits and MRs, testing, security, dependencies, documentation       |
| Repository-specific | each repository: `AGENTS.md` "This repository" and its docs | architecture and module boundaries, commands, commit scopes, `.strata-rules.toml` |

- **Link, never copy.** Satellites link organisation rules by absolute URL. The only copies are the machine-synced ones below. _Enforced by: review; `strata_rules.py check` for synced copies._
- **No local relaxation.** A repository that needs an exception changes the organisation rule through a `rules` MR in `strata`. _Enforced by: review._

## Shared configuration

Root config files of `strata` are the canonical organisation configs. Satellites get them as synced copies at a pinned commit; tools that support extension read the copy from `.strata/` and add local settings in their own file.

| Config                                               | Canonical source in `strata`                                                                | In a satellite                                                                    | Local additions                     |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------- | ----------------------------------- |
| `.editorconfig`, `.prettierrc.json`                  | root files                                                                                  | synced verbatim                                                                   | `.prettierignore`                   |
| `rustfmt.toml`, `clippy.toml`, `rust-toolchain.toml` | root files                                                                                  | synced verbatim                                                                   | none                                |
| Cargo `[workspace.package]`, `[workspace.lints]`     | [snippets/workspace-lints.toml](snippets/workspace-lints.toml), later the root `Cargo.toml` | synced as tables inside its `Cargo.toml`                                          | none                                |
| Ruff                                                 | `ruff.toml`                                                                                 | `.strata/ruff.toml`; own `ruff.toml` has `extend = ".strata/ruff.toml"`           | `src`, per-file ignores             |
| Pyright                                              | `pyrightconfig.json`                                                                        | `.strata/pyrightconfig.json`; own config has `"extends"`                          | `include`, environments             |
| ESLint                                               | `eslint.config.js`                                                                          | `.strata/eslint.config.js`, imported by its own flat config                       | ignores, extra files                |
| TypeScript                                           | `tsconfig.base.json`                                                                        | `.strata/tsconfig.base.json`, extended by package configs                         | `lib`, paths                        |
| commitlint                                           | `commitlint.config.js`                                                                      | `.strata/commitlint.config.js`, extended by its own config                        | `scope-enum` only                   |
| CI jobs                                              | `.gitlab/ci/{rules,mr,rust,python,typescript}.yml`                                          | `include: project: strata/strata`, `ref: <commit>`, `file: .gitlab/ci/<file>.yml` | which files, `inputs`               |
| MR template, CONTRIBUTING, SECURITY                  | `templates/org-gitlab/` (becomes the `strata/templates` project)                            | synced verbatim, because GitLab does not inherit them from the group              | further MR templates only if needed |

- **Why synced copies first.** Copying at a pinned commit needs no publishing infrastructure and works for every tool. Once two or more satellites use the same toolchain, publish packages instead (proposal: `@strata-ui/eslint-config`, `@strata-ui/prettier-config`, `@strata-ui/tsconfig`, `@strata-ui/commitlint-config` from `strata/config/npm/`), which adds semantic versioning and dependency-bot updates.
- **Why reusable CI files live in `strata`.** This repository includes the same files for its own CI (one definition, no copy), and a rule, its config and its CI job change in one MR. The `strata/templates` project holds only what GitLab reads from a group project (description templates) and the starter CI that includes `strata`.

## Sync mechanism

- **Manifest.** Each repository has `.strata-rules.toml`: `canonical_ref` (the pinned `strata` commit, `"local"` in `strata`), `[checks]` and `[mr]` settings, and `[[sync]]` entries with `mode` (`file`, `block` or `table`), `source` (path in `strata`), `target` (local path) and `name` (block name or dotted table key). Example: [templates/satellite-repo/.strata-rules.toml](../../templates/satellite-repo/.strata-rules.toml).
- **Blocks.** A synced block sits between `<!-- SYNCED:name -->` and `<!-- /SYNCED:name -->`, like the spec tables between `GENERATED` markers.
- **Check.** `strata_rules.py check --source <strata checkout>` fails when a copy differs from the source at `canonical_ref`. `sync` rewrites file and block copies; tables are reported and copied by hand. _Enforced by: `rules` CI job._
- **Never edit copies.** A needed change goes to the canonical source in `strata` first. _Enforced by: the check above._
- **Weekly bump.** A weekly pipeline schedule in each satellite sets `STRATA_RULES_BUMP=true`, which runs only the `rules:bump` job of [rules.yml](../../.gitlab/ci/rules.yml): it syncs to `strata` `master`, moves `canonical_ref` and the pinned `ref:` lines of `.gitlab-ci.yml`, and opens the MR `build(rules): sync organisation rules` through Git push options. It needs the protected, masked variable `STRATA_RULES_TOKEN` (project access token, role Developer, scope `write_repository`), because `CI_JOB_TOKEN` cannot push. _Enforced by: the satellite's pipeline schedule._
- **Inside `strata`.** The manifest keeps the copies in `AGENTS.md` and in `templates/` current.

## Creating a satellite repository

1. Create it in the group `strata` with default branch `master` and the project settings from [git-and-prs.md](git-and-prs.md) (protected `master`, squash required, fast-forward merge, pipelines must succeed).
2. Copy [templates/satellite-repo/](../../templates/satellite-repo/AGENTS.md) to its root, fill in "This repository" and add the README snippet.
3. Set `canonical_ref` to the current `strata` commit, delete the `[[sync]]` entries for toolchains it does not use, clone `https://code.moddingforge.com/strata/strata.git` into `.strata-canonical/` and run `python3 .strata-canonical/.gitlab/scripts/strata_rules.py sync --source .strata-canonical`.
4. Copy [templates/org-gitlab/ci/strata-ci.yml](../../templates/org-gitlab/ci/strata-ci.yml) to `.gitlab-ci.yml` with the same commit, then add the variable `STRATA_RULES_TOKEN` and the weekly pipeline schedule described in its header.
