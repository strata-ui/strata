# RFC 0001: Host the organisation on GitLab

| Field    | Value                                                         |
| -------- | ------------------------------------------------------------- |
| Status   | accepted (maintainer decision recorded 2026-12-02)            |
| Decision | D-021 in the decision log ([01](../01-overview.md), 1.4)      |
| Affects  | repository hosting, CI, rule documents, templates; no runtime |

## Motivation

The rule documents, CI and templates were written for GitHub (organisation `strata-ui`, GitHub Actions, pull requests, an organisation `.github` repository), but that organisation never existed. The Strata organisation actually lives on the self-hosted GitLab instance of Modding Forge: the group `strata` at `https://code.moddingforge.com/strata`, with the main repository `strata/strata` (default branch `master`).

Rules that name a platform the project does not use cannot be enforced: CI never runs, merge requirements are never configured and links point nowhere. Hosting on the instance the maintainers already operate also keeps CI runners, access control and the release artifacts under the project's own control.

## Design

- **Repository.** `strata/strata` on `code.moddingforge.com`, default branch `master`. Satellite repositories are projects in the group `strata` (`strata/strata-python` and so on, [repositories.md](../../docs/rules/repositories.md)).
- **CI.** GitLab CI/CD. The root `.gitlab-ci.yml` includes reusable files in `.gitlab/ci/` (`rules.yml`, `mr.yml`, `rust.yml`, `python.yml`, `typescript.yml`); satellites include the same files with `include: project: strata/strata`, `ref: <commit>`. Jobs whose code does not exist yet skip themselves with `rules:exists`. Build and test run on Linux, Windows and macOS runners selected by runner tags. The jobs keep the checks of the previous design unchanged: rule checks, soft limits, schema verification, generated bindings, rustfmt, clippy, tests, docs, MSRV, cargo-deny, coverage, Miri, fuzzing, ruff, pyright, pytest, Prettier, ESLint, tsc and the merge request metadata checks.
- **Merge requests** replace pull requests. Conventional Commit titles, DCO sign-off, breaking-change footers and the labels `rules`, `needs-hardware-verification` and `no-conformance-change` keep their meaning. A label that blocks merging is enforced by the `mr:metadata` job failing while it is present, together with the project setting "Pipelines must succeed".
- **Rule tooling.** `strata_rules.py` moves to `.gitlab/scripts/`, its `pr` command becomes `mr` and reads the predefined GitLab CI variables; the manifest table `[pr]` becomes `[mr]`. The merge request template moves to `.gitlab/merge_request_templates/Default.md`.
- **Organisation defaults.** GitLab does not inherit contributor files from a group, so `CONTRIBUTING.md`, `SECURITY.md` and the merge request template are synced into every satellite by the existing rule sync; the group project `strata/templates` provides group-level description templates and the starter CI ([templates/org-gitlab](../../templates/org-gitlab/README.md)).
- **Weekly rule bump.** A pipeline schedule in each satellite opens the bump merge request through Git push options with a project access token, since the job token cannot push.
- **Releases.** Tool binaries are published as GitLab releases of `strata/strata` ([28](../28-platforms-distribution.md), 28.3). Package registries (crates.io, PyPI, npm, Maven Central) are unchanged.

## Impact

- **Schema:** none. No ID, type or default value changes; `schema_version` is not bumped.
- **Bindings:** none. Generated code and binding APIs are unchanged; npm and PyPI package names that contain `strata-ui` are package names, not hosting, and stay.
- **Conformance tests:** none. No behavior of the core, the C ABI, the buffer format or the transport changes.
- **Contributors:** merge requests instead of pull requests, `glab` or the web UI instead of `gh`, and labels and approvals configured in GitLab. Some merge settings (required approvals, code owner approval) need a GitLab tier that offers them; until then they are enforced by review.

## Alternatives

- **Stay on GitHub.** Rejected: the organisation does not exist there, and the maintainers would have to operate CI and access control on a second platform.
- **Primary on GitLab, a read-only mirror on GitHub.** Possible later through GitLab push mirroring for visibility; it needs no change to the rules, because CI, reviews and merges stay on GitLab.
- **Platform-neutral CI (only scripts, no platform configuration).** Rejected: merge request metadata, label checks and merge blocking depend on platform features anyway, and two CI definitions would drift.
