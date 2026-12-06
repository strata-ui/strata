# Contributing to Strata

Thank you for helping. Strata is one UI core for every programming language: a Rust core, a binary command-buffer protocol and generated bindings.

## Before you start

- Read the rules of the organisation: https://github.com/strata-ui/strata/blob/master/docs/rules/README.md. They apply to every repository.
- Read `AGENTS.md` in the repository you work on: it lists the rules and commands specific to that repository (it is written for humans and AI agents alike).
- For changes to the schema, the buffer format, the C ABI or other normative behavior, start with an RFC (spec chapter 29.3 in `strata`).

## Making a change

1. Branch from `master` with a short-lived branch.
2. Keep the change to one concern and add tests; behavior changes need conformance tests.
3. Sign off every commit (`git commit -s`): you certify the [Developer Certificate of Origin](https://developercertificate.org/).
4. Open a pull request whose title follows Conventional Commits, for example `fix(layout): keep gap with hidden children`, and complete the template.
5. The required checks must pass and a maintainer must approve; the pull request is squash-merged. While the [migration exceptions](https://github.com/strata-ui/strata/blob/master/docs/rules/git-and-prs.md#migration-exceptions-2026-12-06) are in force, the ruleset requires no approval in GitHub.

Contributions are accepted under the licenses of the project: MIT OR Apache-2.0.

## Security issues

Do not open public issues for vulnerabilities; follow [SECURITY.md](SECURITY.md).
