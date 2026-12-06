<!--
Title: Conventional Commits, for example `feat(layout): support flex gap`. It becomes the squash commit on master.
Rules: https://github.com/strata-ui/strata/blob/master/docs/rules/git-and-prs.md
-->

## What and why

<!-- The change, the reason, and the spec sections or issue it implements. -->

## How it was tested

<!-- Commands run, new tests, benchmark numbers for performance work. -->

<!-- SYNCED:org-checklist -->

## Checklist

- [ ] One concern; size or soft-limit overruns are justified above
- [ ] Tests added or updated; behavior changes include conformance tests (N8)
- [ ] Public API documented; docs and spec updated where behavior changed
- [ ] New dependencies justified ([dependencies.md](https://github.com/strata-ui/strata/blob/master/docs/rules/dependencies.md))
- [ ] Breaking change: title has `!` and a commit has a `BREAKING CHANGE:` footer
- [ ] Every commit is signed off (DCO) by its human author
- [ ] AI assistance: none, or used (tool: ...) and I have read and understood every line
- [ ] Platform behavior changed: label `needs-hardware-verification` added, spec 27.3 items listed here and in the "Hardware verification backlog" issue
- [ ] Rule files, shared configs or reusable CI files changed: label `rules` added and satellite impact described

<!-- /SYNCED:org-checklist -->

## This repository

- [ ] Schema changed: RFC linked, `python3 tools/schema_tool.py render` run, bindings regenerated
- [ ] `unsafe` changed: `// SAFETY:` comments, Miri coverage, second maintainer review requested
- [ ] Hot path changed: before and after benchmark results included
