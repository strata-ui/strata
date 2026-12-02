# CLAUDE.md

@AGENTS.md

<!-- SYNCED:claude-notes -->

## Claude Code notes

Claude-specific additions to the AGENTS.md imported above. No rule is repeated here; the rules are in AGENTS.md and the files it links.
This block is canonical in `CLAUDE.md` of `strata/strata` and synced into every repository.

- **Generated and synced text.** Before an edit lands in a `generated` or `_generated` directory, or inside a `GENERATED:` or `SYNCED:` block, stop: change the source (schema, generator backend, canonical rule file) and regenerate with the tool named in AGENTS.md.
- **Small diffs.** Touch only what the task needs; no drive-by reformatting or refactoring. If the task grows, finish one complete, green step, then stop and report what remains.
- **Final report.** End with the checks you ran and their results, the checks you skipped and why, and, when platform behavior changed, a section `Needs manual hardware verification` listing the spec 27.3 items. Never describe platform behavior you could not run as verified.
- **Commits.** Keep the `Co-Authored-By` trailer that Claude Code adds. Sign-off, pushing and merging follow "AI-assisted contributions" in `docs/rules/git-and-prs.md`.

<!-- /SYNCED:claude-notes -->
