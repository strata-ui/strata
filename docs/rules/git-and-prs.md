# Git, commits and pull requests

Purpose: how changes reach `master`: trunk-based development, Conventional Commits, small reviewed pull requests, squash merge.
Almost everything here is enforced by GitHub repository settings and rulesets, commitlint and `strata_rules.py pr`.

Scope: organisation-wide. Commit scopes are per repository (`commitlint.config.js`).

## Branches

- **`master` is the trunk:** the only long-lived branch, always releasable, never pushed to directly. _Enforced by: a repository ruleset on `master` (changes only through pull requests, force pushes and deletion blocked, linear history) and squash merge as the only merge method._
- **Short-lived branches** named `<type>/<topic>` (for example `feat/flex-gap`), merged within days. Why: long branches drift and make reviews huge. _Enforced by: review; merged branches are deleted (repository setting "Automatically delete head branches")._
- **Unfinished features land disabled** (not reachable from the public API, or behind a Cargo feature or flag) instead of waiting on a branch. _Enforced by: review._

## Commits and PR titles

- **Squash merge only.** The PR title becomes the commit subject on `master`; the squash body keeps the commit trailers. _Enforced by: repository settings (only "Allow squash merging" enabled, default commit message "Pull request title and commit details")._
- **Titles follow Conventional Commits:** `type(scope): summary`, scope required, header at most 72 characters, summary in imperative mood, not capitalized, no trailing period. Types and the repository's scopes are listed in [commitlint.config.js](../../commitlint.config.js). _Enforced by: commitlint on the PR title ([pr-metadata.yml](../../.github/workflows/pr-metadata.yml))._
- **Choosing the type.** `feat` adds a capability users see; `fix` corrects behavior; `perf`, `refactor`, `test`, `docs` as named; `build` for build system, dependencies and toolchain; `ci` for CI configuration; `style` for formatting only; `chore` for the rest; `revert` for reverts. Why: the changelog is generated from types ([documentation.md](documentation.md#changelog)). _Enforced by: review._
- **Breaking changes** add `!` after the scope (`feat(ffi)!: ...`) and a `BREAKING CHANGE: <what changed and how to migrate>` footer in a commit of the PR. Breaking means an incompatible change of the C ABI, buffer format, schema (spec 25.1) or a public binding API, also before 1.0. _Enforced by: commitlint (`!` syntax), `strata_rules.py pr` (footer)._
- **New scopes come with new modules.** A new top-level module or package adds its scope in the same PR. _Enforced by: review._
- **DCO sign-off on every commit** by its human author (`git commit -s`, spec 29.1). Commits authored by bot accounts (dependency updates, rule sync) are exempt. _Enforced by: `strata_rules.py pr` (report-only until 1.0, see [migration exceptions](#migration-exceptions-2026-12-06))._

## Pull requests

- **One concern per PR**, ideally under about 400 changed lines, not counting generated code and test vectors. Larger PRs explain why; refactors and behavior changes go in separate PRs. Why: review quality drops quickly with size. _Enforced by: review._
- **Use the PR template** and complete or strike out every item. _Enforced by: review._
- **Green checks before merge.** Every job of the CI workflow must pass or skip itself; only the report jobs use `continue-on-error`. There is no "merge now, fix later". _Enforced by: the `master` ruleset requires the status checks `CI result` (the job that collects every CI job), `PR metadata` and the jobs that run on every PR. It does not require the branch to be up to date: squash merges and the CI run on every push to `master` catch a broken combination without a full CI run before each merge._
- **Labels with meaning:** `rules` ([README.md](README.md#changing-a-rule)), `needs-hardware-verification` ([testing.md](testing.md#manual-hardware-verification)), `no-conformance-change` ([testing.md](testing.md#rules)), created in every repository of the organisation. Editing the title or the labels re-runs the metadata check by itself. _Enforced by: `strata_rules.py pr` in the `PR metadata` workflow._

## Review

- **At least one approving maintainer review;** two for the C ABI, the buffer format, the schema, `unsafe` code and the rule paths ([README.md](README.md#ownership)). Why: these are the most expensive to undo. _Enforced by: the `master` ruleset (required approvals); the second through code owners (`.github/CODEOWNERS`, "Require review from Code Owners") once maintainer teams exist, review until then._
- **Review what tools cannot check:** design and module boundaries, naming, meaningful tests, spec alignment, the "Enforced by: review" items of these rules. Not formatting. _Enforced by: review._
- **Fresh approvals.** New commits dismiss existing approvals, and all threads are resolved before merge. _Enforced by: the `master` ruleset ("Dismiss stale pull request approvals when new commits are pushed", "Require conversation resolution before merging")._

## AI-assisted contributions

- **A human is accountable.** A person submits every PR and has read and understood every line, including generated suggestions. _Enforced by: review._
- **Only humans sign off.** An agent never adds a `Signed-off-by` line; the human adds it (`git commit -s`, or `git rebase --signoff master` before opening the PR). Why: the DCO is a legal statement only a person can make. _Enforced by: review (the DCO check only sees that a sign-off exists)._
- **Disclose substantial AI assistance** with a `Co-authored-by:` trailer naming the tool and the AI item in the PR template. Why: reviewers calibrate their attention. _Enforced by: PR template, review._
- **Agents do not push to shared branches, merge or approve,** and open PRs only when a human asks them to. _Enforced by: the `master` ruleset, tool permissions._ Exception: agents may merge during the migration, see below.
- **AI review is advisory.** Findings from review bots or assistants get the same scrutiny as human comments, and they never replace the required human approval. _Enforced by: the `master` ruleset (bot reviews do not count as approvals)._

## Migration exceptions (2026-12-06)

The maintainers decided the following on 2026-12-06, when the organisation moved from the GitLab group `strata` on `code.moddingforge.com` to the GitHub organisation [`strata-ui`](https://github.com/strata-ui). They are deliberate exceptions to the rules above and to N9; each names when it ends. The GitLab projects stay as a read-only archive.

- **Public repositories.** The repositories of `strata-ui` are public. Why: the project is open source, and public repositories get rulesets, secret scanning and Actions minutes on the free plan.
- **Agents may merge.** An agent may squash-merge a PR once every required check is green, without a human approval in GitHub. While one maintainer account opens and merges the PRs, the ruleset requires no approval, because GitHub does not let authors approve their own PRs; the human review happens before the agent is asked to merge. Ends when the maintainers revoke it; then the required approvals of [review](#review) apply again.
- **DCO sign-off is report-only until 1.0.** `strata_rules.py pr` reports a missing `Signed-off-by` line as a warning (`signoff_level = "warning"` in `.strata-rules.toml`). Signing off stays the rule for humans; agents still never add it. Ends at the 1.0 release: set `signoff_level` back to `"error"`.
- **Hardware verification does not block merges during the migration (exception to N9).** A PR labelled `needs-hardware-verification` is merged once the other checks are green; its spec 27.3 items go to the issue "Hardware verification backlog", where a maintainer records the results ([testing.md](testing.md#manual-hardware-verification)). `strata_rules.py pr` prints a warning instead of failing (`hardware_level = "warning"`). Ends when the migrated PR stack has landed: set `hardware_level` back to `"error"`.
- **Archived GitLab CI.** `.gitlab-ci.yml` and `.gitlab/ci/` stay in `strata` as an inert archive until the migrated PR stack has landed, because most of those branches change them and a deletion would stop every rebase on a modify/delete conflict. GitHub ignores them; then they are deleted.
