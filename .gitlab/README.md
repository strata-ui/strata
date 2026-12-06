# Archived GitLab CI

`.gitlab-ci.yml` and `.gitlab/ci/` are the CI of the archived GitLab project `strata/strata` on `code.moddingforge.com`. GitHub ignores them; the CI of `strata-ui/strata` is in `.github/workflows/`.
They stay until the migrated branches have landed, because most of those branches change them and a deletion would stop every rebase on a modify/delete conflict. Then they are deleted ([migration exceptions](../docs/rules/git-and-prs.md#migration-exceptions-2026-12-06)).
