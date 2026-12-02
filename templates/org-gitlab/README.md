# Template for the group project `strata/templates` (proposal)

Contents for the project `strata/templates` in the GitLab group `strata` on `code.moddingforge.com`.
GitLab has no organisation-wide community health files like other hosts; instead:

- **Description templates.** The group setting "Templates" (Settings, General) can point to this project; every project of the group then offers its `.gitlab/merge_request_templates/` in the template dropdown. This needs a GitLab tier with group-level description templates; without it, satellites keep their own synced copy (below).
- **Synced copies.** `CONTRIBUTING.md`, `SECURITY.md` and the merge request template are copied into every satellite by the rule sync ([satellite manifest](../satellite-repo/.strata-rules.toml)), because GitLab does not inherit them from the group.
- **Starter CI.** `ci/strata-ci.yml` is copied to a satellite as `.gitlab-ci.yml`; it includes the reusable CI files of `strata/strata`.

Copy this directory's contents to the root of that project when it is created; see [repositories.md](../../docs/rules/repositories.md).

| File                                         | Purpose                                                                                                          |
| -------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| `CONTRIBUTING.md`, `SECURITY.md`             | contributor guide and vulnerability reporting, synced into every satellite                                       |
| `.gitlab/merge_request_templates/Default.md` | default merge request template; its checklist is synced from `strata/.gitlab/merge_request_templates/Default.md` |
| `ci/strata-ci.yml`                           | starter `.gitlab-ci.yml` for satellites; it includes the reusable CI files of `strata/strata`                    |
| `.strata-rules.toml`                         | keeps the synced checklist current                                                                               |

The rules themselves and the reusable CI files stay in `strata` (`docs/rules/`, `.gitlab/ci/`), so that a rule, its tool config and its CI job change in one merge request.
