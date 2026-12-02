# Documentation

Purpose: what is documented where, and how documentation stays true.
Code documentation is checked by tools; prose documentation is kept short and links instead of repeating.

Scope: organisation-wide.

## API documentation

- **Every public item is documented:** rustdoc, Google-style docstrings, TSDoc. _Enforced by: rustc `missing_docs`, ruff `D`, `jsdoc/require-jsdoc`._
- **Say what the signature cannot:** purpose, units (logical pixels, codepoint indices), errors, panics, safety, thread rules, and the spec section for normative behavior. Do not restate the signature. _Enforced by: review._
- **Module docs** state the module's responsibility and its invariants. _Enforced by: review._
- **Examples are tested.** Rust doc examples are doctests; longer Python and TypeScript examples live in `examples/` and run in CI. _Enforced by: `cargo test` (doctests), CI example jobs once examples exist._

## Spec and RFCs

- **Behavior changes update the spec** in the same MR; changes to normative behavior follow the RFC process (spec 29.3, [schema-and-generated-code.md](schema-and-generated-code.md#changing-the-schema)). _Enforced by: review, MR template._

## Changelog

- **Generated from commits.** The changelog is produced at release time from the Conventional Commit subjects and `BREAKING CHANGE` footers on `master` (tool proposal: git-cliff) and is not edited by hand, apart from a short release summary. Why: one source, no forgotten entries. _Enforced by: release pipeline (to be added with the first release)._
- **Titles are written for users.** An MR title describes the effect, not the implementation, because it becomes a changelog line. _Enforced by: review._

## Repository documents

- **READMEs are short:** what it is, how to build and test, where the rules are. They link to the spec and rules instead of repeating them. _Enforced by: review._
- **Writing style:** English, short sentences, plain punctuation (no em dashes). _Enforced by: `strata_rules.py check` (em dashes, links), Prettier, review._
- **Diagrams as text** (Mermaid or ASCII) so they can be reviewed in diffs. _Enforced by: review._
- **User documentation** beyond API docs lives in `strata-website` ([repositories.md](repositories.md)). _Enforced by: review._
