# Strata

One UI core for every programming language. Apps write binary commands into a buffer, a Rust core computes layout, renders on the GPU and reports events back the same way. No callbacks across the language boundary, no widgets in the core, generated bindings for every language.

This repository currently contains the specification (version 1.0.0-draft.2) and the rules for working on Strata.

| Path                                                     | Contents                                                                      |
| -------------------------------------------------------- | ----------------------------------------------------------------------------- |
| [`spec/`](spec/README.md)                                | specification in 30 chapters, start at `spec/README.md`                       |
| [`schema/strata.schema.toml`](schema/strata.schema.toml) | single normative source for all IDs, types and default values                 |
| [`tools/schema_tool.py`](tools/schema_tool.py)           | validates the schema and generates the catalog tables in the spec             |
| [`conformance/`](conformance/)                           | start of the language-neutral conformance suite                               |
| [`AGENTS.md`](AGENTS.md), [`CLAUDE.md`](CLAUDE.md)       | entry point for AI agents and contributors                                    |
| [`docs/rules/`](docs/rules/README.md)                    | organisation-wide rules: code style, testing, Git, security, dependencies     |
| [`templates/`](templates/)                               | templates for satellite repositories and the group project `strata/templates` |

## Changing the schema

```sh
python3 tools/schema_tool.py render   # validate and update all catalog tables in the spec
python3 tools/schema_tool.py verify   # for CI: fails if tables are out of date
```

Requires Python 3.11 or newer, no further packages.

## License

MIT ([LICENSE-MIT](LICENSE-MIT)) or Apache-2.0 ([LICENSE-APACHE](LICENSE-APACHE)), at your option. Security reports: follow the `SECURITY.md` of the `strata-ui` organisation (private vulnerability reporting).
