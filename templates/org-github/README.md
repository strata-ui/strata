# Template for the organisation repository `strata-ui/.github` (proposal)

Contents for the repository `strata-ui/.github` of the GitHub organisation `strata-ui`. GitHub reads organisation defaults from it:

- **Default community health files.** `CONTRIBUTING.md`, `SECURITY.md` and `.github/pull_request_template.md` apply to every repository of the organisation that has no file of its own, so satellites need no copies.
- **Starter workflows.** `workflow-templates/strata-ci.yml` and `workflow-templates/strata-pr-metadata.yml` appear under "Actions, New workflow" in every repository of the organisation; satellites start their `.github/workflows/ci.yml` and `.github/workflows/pr-metadata.yml` from them. `strata-ci.yml` runs the rule script of `strata-ui/strata` at the pinned commit, `strata-pr-metadata.yml` calls its reusable workflow.

Copy this directory's contents to the root of that repository when it is created; see [repositories.md](../../docs/rules/repositories.md).

| File                                        | Purpose                                                                                               |
| ------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| `CONTRIBUTING.md`, `SECURITY.md`            | contributor guide and vulnerability reporting for every repository                                    |
| `.github/pull_request_template.md`          | default pull request template; its checklist is synced from `strata/.github/pull_request_template.md` |
| `workflow-templates/strata-ci.yml`          | starter CI workflow for satellites, with `strata-ci.properties.json` for the "New workflow" page      |
| `workflow-templates/strata-pr-metadata.yml` | starter PR metadata workflow for satellites, with `strata-pr-metadata.properties.json`                |
| `.strata-rules.toml`                        | keeps the synced checklist current                                                                    |

The rules themselves and the reusable workflows stay in `strata` (`docs/rules/`, `.github/workflows/`), so that a rule, its tool config and its CI job change in one pull request.
