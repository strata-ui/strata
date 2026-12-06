# Schema and generated code

Purpose: the schema is the only normative source for IDs, types and defaults (N3, N4 in [non-negotiables.md](non-negotiables.md)).
This file says how the schema changes and how generated code is produced and kept honest. Generator behavior is normative in [spec 23](../../spec/23-bindings.md), versioning in [spec 25](../../spec/25-versioning.md).

Scope: organisation-wide. The schema changes only in `strata`; the generated-code rules apply to every binding repository.

## Changing the schema

1. **RFC first.** Every schema change needs an accepted RFC in `spec/rfcs/` (spec 29.3). _Enforced by: review; the PR links the RFC._
2. **Edit** `schema/strata.schema.toml`.
3. **Regenerate the spec tables** with `python3 tools/schema_tool.py render` and commit them. _Enforced by: `schema_tool.py verify` in CI._
4. **Regenerate the bindings** with `strata-gen` (spec 23.2) and commit the output. _Enforced by: the `generated` CI job (regenerates and fails on any diff)._
5. **Update in the same PR** the spec prose, the decision log (spec 01.4) and the conformance tests (spec 29.3, N8). _Enforced by: review, `strata_rules.py pr`._
6. **Version it.** Before 1.0 every change bumps the draft number of `schema_version` (spec 25.4); after 1.0 the compatibility rules of spec 25.1 decide between minor and major, and incompatible changes are breaking commits ([git-and-prs.md](git-and-prs.md#commits-and-pr-titles)). _Enforced by: review._

## Generated code

- **Clearly separated.** Generated files live only in generated directories (`_generated/`, `generated/`, spec 23.2) or between `GENERATED` markers, and start with a header naming schema version, schema hash and "do not edit". _Enforced by: generator tests, review._
- **Deterministic.** The same input gives byte-identical output (spec 23.2). _Enforced by: the `generated` CI job._
- **Committed or built, never both.** Binding layers 0 and 1 are committed so reviewers see API changes in the diff; the core's schema types come from a build script (spec 29.5 step 2) and are not committed. _Enforced by: review._
- **Held to the same standards.** Generated code passes the formatter, linters and type checker of its language; the generator runs the formatter as its last step. A lint finding in generated code is fixed in the backend. _Enforced by: the language CI jobs include generated directories._
- **Docs and deprecations come from the schema.** Schema descriptions become doc comments; `deprecated` entries become the language's deprecation marker (spec 25.3). _Enforced by: generator tests._
- **Customize above, not inside.** Adjustments go into layer 2 or into the backend templates, never into patches or monkey-patching of generated code. _Enforced by: review._
- **Lean backends.** A new language backend stays under about 1,000 lines (spec 23.2) and passes the conformance `writer` and `reader` suites before it is listed as Tier 2 (spec 23.7). _Enforced by: review, conformance CI._

## Binding repositories outside `strata`

- **Pin, do not fork.** Satellite bindings pin a released schema version and the matching `strata-gen` version and regenerate in the PR that bumps them; they never modify the schema locally. _Enforced by: their `generated` CI job, review._
