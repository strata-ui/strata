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

- **A fuzz target from the first MR.** Every new parser or decoder of external data (buffers, sub-formats, KDL templates, style packages, images, fonts, SVG, transport frames; spec 26.3) gets a cargo-fuzz target in the same MR. _Enforced by: review; CI runs every target briefly in each run._
- **Checked access in parsers.** Parser modules enable `#![warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)]` and use checked reads and arithmetic. _Enforced by: clippy (module attribute, verified in review)._
- **Limits before allocation.** Check every length and offset before use and enforce the limits of spec 05.7 before allocating. _Enforced by: fuzzing, negative conformance tests._
- **Findings become tests.** Every fuzz or security finding is fixed together with a regression test (unit or negative conformance test); the fuzz corpus keeps the input. _Enforced by: review._

## Secrets and sensitive data

- **No secrets in the repository**, in test data or in logs; CI secrets only as masked, protected GitLab CI/CD variables for the jobs that need them. _Enforced by: GitLab secret push protection and secret detection where the instance offers them (group setting), review._
- **Password content stays private.** Content of `password` inputs never reaches logs, diagnostics, recordings, the semantics tree or the agent endpoint (spec 26.2). _Enforced by: conformance tests._

## CI hardening

- **Least privilege.** Jobs work with `CI_JOB_TOKEN`; a stronger token is granted only to the job that needs it (the `rules:bump` job: a project access token with role Developer and scope `write_repository`), stored as a protected variable so that pipelines of unprotected branches and forks never see it. _Enforced by: review of CI changes._
- **Untrusted values via environment.** MR titles, branch names and labels reach scripts only as quoted predefined variables (`"$CI_MERGE_REQUEST_TITLE"`) or read from the environment by the script, never through `$[[ inputs ]]` or other text substitution into commands. Why: prevents script injection. _Enforced by: review._

## Reporting

- **Vulnerabilities are reported privately** as described in `SECURITY.md` (synced into every repository, [template](../../templates/org-gitlab/SECURITY.md)), never in public issues (spec 26.4). _Enforced by: GitLab confidential issues._
