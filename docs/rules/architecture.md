# Architecture and layout of the `strata` repository

Purpose: where code goes in this repository and what may depend on what.
The architecture itself is normative in [spec 01](../../spec/01-overview.md) (section 1.3) and the layout in [spec 29.2](../../spec/29-project-roadmap.md); this file turns them into dependency rules. N1 and N2 ([non-negotiables.md](non-negotiables.md)) apply throughout.

Scope: this repository only. Satellite repositories describe their own architecture in their own `AGENTS.md`.

## Layout

| Path                        | Contents                                                                                                                                                                                                                                      | Language      |
| --------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------- |
| `core/`                     | crate `strata-core` (library `strata`): schema, parser, nodes, style, resource, text, layout, scene, render, a11y, platform, context, ffi; C header `core/include/strata.h`; conformance runner `core/tests/`, C test program `core/tests/c/` | Rust          |
| `host/`                     | `strata-host`, the transport process (spec 20.2)                                                                                                                                                                                              | Rust          |
| `bindings/python/`          | native library, layers 0 and 1, conformance runner, benchmarks                                                                                                                                                                                | Python        |
| `bindings/python-ui/`       | layer 2; moves out at 1.0 ([repositories.md](repositories.md#planned-split-at-10))                                                                                                                                                            | Python        |
| `adapters/qt/`              | shared Qt core `strata_qt` and its Python package `strata-ui-qt` (spec 19.8); moves out at 1.0                                                                                                                                                | C++, Python   |
| `bindings/rust/`            | `strata-sys`, `strata`, `strata-ui`                                                                                                                                                                                                           | Rust          |
| `bindings/typescript/`      | `@strata-ui/core`, `@strata-ui/web`, layer 1, conformance runner                                                                                                                                                                              | TypeScript    |
| `bindings/typescript-ui/`   | `@strata-ui/jsx`, `@strata-ui/widgets`; move out at 1.0                                                                                                                                                                                       | TypeScript    |
| `styles/`                   | standard style: templates, tokens, icons, Inter                                                                                                                                                                                               | KDL           |
| `tools/`                    | `schema_tool.py`, `strata-gen`, `strata-tokens`, `strata-preview`, `strata-replay`, `strata-mcp`                                                                                                                                              | Rust, Python  |
| `conformance/`              | language-neutral test data (spec 27.1), no language-specific code                                                                                                                                                                             | data          |
| `bench/`                    | benchmarks named as in spec 27.2                                                                                                                                                                                                              | per language  |
| `examples/`                 | small per-language examples used by docs and tests                                                                                                                                                                                            | per language  |
| `spec/`, `schema/`          | specification, RFCs in `spec/rfcs/`, the schema                                                                                                                                                                                               | English, TOML |
| `docs/rules/`, `templates/` | organisation rules and repository templates                                                                                                                                                                                                   | English       |

- **New top-level paths are planned.** A new top-level directory or core module updates this table in the same MR (its commit scope too, see [git-and-prs.md](git-and-prs.md#commits-and-mr-titles)). _Enforced by: review._

## Dependency direction in the core

Modules depend only on modules above them in this list; there are no cycles.

1. `schema` types generated by the build script (spec 29.5 step 2), ID and unit newtypes, diagnostics
2. `parser`: bytes to validated commands; knows nothing about nodes, layout or rendering
3. `nodes` (node table, tree rules), `style` (property store, states, inheritance) and `resource` (decoding resource data; no I/O)
4. `text` and `layout`
5. `scene` and `a11y` (semantics tree)
6. `render`
7. `platform`: windows, input, GPU surfaces, OS services; implements traits defined in the modules above
8. the context and frame pipeline (spec 10.2) that ties the modules together
9. `ffi`: the C ABI (spec 02), conversion and panic catching only

- **Downward only.** A module never imports from a module below it in the list. Why: each layer stays testable on its own and replaceable. _Enforced by: review; proposal: split the core into internal crates so that Cargo enforces the direction._
- **OS access only in `platform`.** Only `platform` calls operating system APIs or depends on OS-specific crates (spec 01.3); other modules see it through traits. _Enforced by: review; target-specific dependencies are declared only for the `platform` code._
- **Building blocks behind interfaces.** Taffy, Parley, Vello, AccessKit and the other crates of spec 01.3 stay inside their module; their types never appear in another module's signatures. Why: they must stay replaceable. _Enforced by: review._
- **Thin `ffi`.** `ffi` holds no logic beyond argument conversion, version checks and panic catching ([error-handling.md](error-handling.md)). _Enforced by: review._

## Dependency direction outside the core

```
apps, examples, conformance runners
  -> binding layer 2 (handwritten, thin)
  -> binding layer 1 (generated) -> binding layer 0 (generated)
  -> C ABI | strata-host transport | strata-core crate (Rust only)
tools (strata-gen, strata-replay, ...) -> core and bindings, never the reverse
```

- **One way into the core.** Bindings reach the core only through the C ABI, the `strata-host` transport or, for Rust, the public API of `strata-core`, always with the same buffer format (spec 23.6, 20.1). Why: recording, replay and transport work for every language. _Enforced by: review; internal crates are not published._
- **Layer 2 uses layer 1.** Handwritten layer-2 code never writes buffer bytes itself (spec 23). _Enforced by: review._
- **`strata-host` is an ordinary client.** It drives the core through buffers like any app, without private APIs. _Enforced by: review._
- **Conformance runners live with their binding.** Each Tier-1 binding has its runner in its own test tree and reads the shared data from `conformance/` (spec 27.1). _Enforced by: review._
