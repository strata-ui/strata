# Security

Purpose: how we keep the core memory-safe and robust against hostile input.
The threat model and the normative requirements are in [spec 26](../../spec/26-security.md); N5, N6 and N7 in [non-negotiables.md](non-negotiables.md) are the hard limits. This file covers how we work within them.

Scope: organisation-wide.

## `unsafe` code

- **One unsafe operation per block**, each block as small as possible. _Enforced by: clippy `multiple_unsafe_ops_per_block`._
- **`// SAFETY:` explains why it holds,** naming the invariant and where it is established, not what the code does. _Enforced by: clippy `undocumented_unsafe_blocks` (presence), review (content)._
- **Unsafe functions document their contract** in a `# Safety` section. _Enforced by: clippy `missing_safety_doc`._
- **Safe wrappers.** Unsafe code is wrapped in a safe API inside the FFI or platform module; nothing unsafe appears in other modules' signatures. _Enforced by: `unsafe_code = "deny"` everywhere else._
- **Miri coverage.** Miri runs on the parser and on every module with `unsafe` in each CI run (spec 26.3). Code that Miri cannot execute (OS calls) sits behind a trait with a fake that Miri can run. _Enforced by: Miri CI job._
- **Two approvals** for changes to `unsafe` code ([git-and-prs.md](git-and-prs.md#review)).

## Untrusted input

- **A fuzz target from the first PR.** Every new parser or decoder of external data (buffers, sub-formats, KDL templates, style packages, images, fonts, SVG, transport frames; spec 26.3) gets a cargo-fuzz target in the same PR. _Enforced by: review; CI runs every target briefly in each run._
- **Checked access in parsers.** Parser modules enable `#![warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]` and use checked reads and arithmetic. _Enforced by: clippy (module attribute, verified in review)._
- **Limits before allocation.** Check every length and offset before use and enforce the limits of spec 05.7 before allocating. _Enforced by: fuzzing, negative conformance tests._
- **Findings become tests.** Every fuzz or security finding is fixed together with a regression test (unit or negative conformance test); the fuzz corpus keeps the input. _Enforced by: review._

## Secrets and sensitive data

- **No secrets in the repository**, in test data or in logs; CI secrets only as GitHub Actions secrets for the jobs that need them (never available to workflows of fork PRs). _Enforced by: GitHub secret scanning and push protection (repository settings), review._
- **Password content stays private.** Content of `password` inputs never reaches logs, diagnostics, recordings, the semantics tree or the agent endpoint (spec 26.2). _Enforced by: conformance tests._

## CI hardening

- **Least privilege.** Every workflow sets `permissions: contents: read` for the `GITHUB_TOKEN` and widens it only per job; a stronger token is granted only to the job that needs it (the rules bump of satellites: the secret `STRATA_RULES_TOKEN`, a fine-grained token with `contents` and `pull-requests` write access to that repository only), which workflows of fork PRs never see. _Enforced by: review of workflow changes._
- **Actions pinned by commit.** Third-party actions are referenced by full commit SHA with the version in a comment, never by tag or branch. Why: tags can be moved. _Enforced by: review; Dependabot updates the SHAs._
- **Untrusted values via environment.** PR titles, branch names and labels reach scripts only through `env:` (`PR_TITLE: ${{ github.event.pull_request.title }}`, used as `"$PR_TITLE"`) or read by the script from the event payload, never through `${{ }}` expressions inside `run:`. Workflows do not use `pull_request_target`. Why: prevents script injection. _Enforced by: review._

## Reporting

- **Vulnerabilities are reported privately** as described in `SECURITY.md` (inherited by every repository from the organisation's `.github` repository, [template](../../templates/org-github/SECURITY.md)), never in public issues (spec 26.4). _Enforced by: GitHub private vulnerability reporting (repository setting) and security advisories._
