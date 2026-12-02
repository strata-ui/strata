# Git, commits and merge requests

Purpose: how changes reach `master`: trunk-based development, Conventional Commits, small reviewed merge requests, squash merge.
Almost everything here is enforced by repository settings, commitlint and `strata_rules.py mr`.

Scope: organisation-wide. Commit scopes are per repository (`commitlint.config.js`).

## Branches

- **`master` is the trunk:** the only long-lived branch, always releasable, never pushed to directly. _Enforced by: protected branch `master` (allowed to push: no one, force push off) and the merge method "Fast-forward merge" (linear history)._
- **Short-lived branches** named `<type>/<topic>` (for example `feat/flex-gap`), merged within days. Why: long branches drift and make reviews huge. _Enforced by: review; merged branches are deleted (project setting "Enable 'Delete source branch' option by default")._
- **Unfinished features land disabled** (not reachable from the public API, or behind a Cargo feature or flag) instead of waiting on a branch. _Enforced by: review._

## Commits and MR titles

- **Squash merge only.** The MR title becomes the commit subject on `master`; the squash body keeps the commit trailers. _Enforced by: project settings (squash commits "Require", squash commit message template `%{title}` followed by `%{all_commits}`)._
- **Titles follow Conventional Commits:** `type(scope): summary`, scope required, header at most 72 characters, summary in imperative mood, not capitalized, no trailing period. Types and the repository's scopes are listed in [commitlint.config.js](../../commitlint.config.js). _Enforced by: commitlint on the MR title ([mr.yml](../../.gitlab/ci/mr.yml))._
- **Choosing the type.** `feat` adds a capability users see; `fix` corrects behavior; `perf`, `refactor`, `test`, `docs` as named; `build` for build system, dependencies and toolchain; `ci` for CI configuration; `style` for formatting only; `chore` for the rest; `revert` for reverts. Why: the changelog is generated from types ([documentation.md](documentation.md#changelog)). _Enforced by: review._
- **Breaking changes** add `!` after the scope (`feat(ffi)!: ...`) and a `BREAKING CHANGE: <what changed and how to migrate>` footer in a commit of the MR. Breaking means an incompatible change of the C ABI, buffer format, schema (spec 25.1) or a public binding API, also before 1.0. _Enforced by: commitlint (`!` syntax), `strata_rules.py mr` (footer)._
- **New scopes come with new modules.** A new top-level module or package adds its scope in the same MR. _Enforced by: review._
- **DCO sign-off on every commit** by its human author (`git commit -s`, spec 29.1). Commits authored by bot accounts (dependency updates, rule sync) are exempt. _Enforced by: `strata_rules.py mr`._

## Merge requests

- **One concern per MR**, ideally under about 400 changed lines, not counting generated code and test vectors. Larger MRs explain why; refactors and behavior changes go in separate MRs. Why: review quality drops quickly with size. _Enforced by: review._
- **Use the MR template** and complete or strike out every item. _Enforced by: review._
- **Green pipeline before merge.** Every job of the pipeline must pass; only the report jobs are `allow_failure`. There is no "merge now, fix later". _Enforced by: project setting "Pipelines must succeed"._
- **Labels with meaning:** `rules` ([README.md](README.md#changing-a-rule)), `needs-hardware-verification` ([testing.md](testing.md#manual-hardware-verification)), `no-conformance-change` ([testing.md](testing.md#rules)), created once as group labels of `strata`. GitLab starts no pipeline when only the title or labels change, so run a new pipeline afterwards. _Enforced by: `strata_rules.py mr` in the `mr:metadata` job._

## Review

- **At least one approving maintainer review;** two for the C ABI, the buffer format, the schema, `unsafe` code and the rule paths ([README.md](README.md#ownership)). Why: these are the most expensive to undo. _Enforced by: an approval rule with one required approval; the second through code owners (`.gitlab/CODEOWNERS`) once maintainer groups exist, review until then. Required approvals need a GitLab tier with approval rules; without one, review._
- **Review what tools cannot check:** design and module boundaries, naming, meaningful tests, spec alignment, the "Enforced by: review" items of these rules. Not formatting. _Enforced by: review._
- **Fresh approvals.** New commits dismiss existing approvals, and all threads are resolved before merge. _Enforced by: approval setting "Remove all approvals when commits are added to the source branch", merge check "All threads must be resolved"._

## AI-assisted contributions

- **A human is accountable.** A person submits every MR and has read and understood every line, including generated suggestions. _Enforced by: review._
- **Only humans sign off.** An agent never adds a `Signed-off-by` line; the human adds it (`git commit -s`, or `git rebase --signoff master` before opening the MR). Why: the DCO is a legal statement only a person can make. _Enforced by: review (the DCO check only sees that a sign-off exists)._
- **Disclose substantial AI assistance** with a `Co-authored-by:` trailer naming the tool and the AI item in the MR template. Why: reviewers calibrate their attention. _Enforced by: MR template, review._
- **Agents do not push to shared branches, merge or approve,** and open MRs only when a human asks them to. _Enforced by: protected branches, tool permissions._
- **AI review is advisory.** Findings from review bots or assistants get the same scrutiny as human comments, and they never replace the required human approval. _Enforced by: approval rules (bots are not eligible approvers)._
