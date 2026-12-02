# 29 Project and roadmap

## 29.1 License

- Core, bindings, tools and official styles: **MIT or Apache-2.0** at the user's choice (D-008).
- Contributions are accepted under the same licenses; every commit carries a DCO line (`Signed-off-by`).
- Bundled fonts keep their license (Inter: OFL) and are placed in the style package together with the license text.

## 29.2 Repository structure

```
strata/
  spec/                   this specification
  spec/rfcs/              RFCs
  schema/                 strata.schema.toml
  docs/rules/             engineering rules for humans and AI agents
  core/                   core (Rust): parser, nodes, style, text, layout, scene, render, a11y, platform, ffi
  host/                   strata-host
  bindings/python/        native library, layers 0 and 1
  bindings/python-ui/     layer 2 (moves to its own repository at 1.0, D-019)
  bindings/rust/          strata, strata-ui
  bindings/typescript/    core, web
  bindings/typescript-ui/ jsx, widgets (moves at 1.0)
  adapters/qt/            shared Qt core (C++) and its Python package (moves at 1.0, D-020)
  styles/standard/        standard style (templates, tokens, icons, Inter)
  styles/fusion/ ...
  tools/                  schema_tool.py, strata-gen, strata-tokens, strata-preview, strata-replay, strata-mcp
  conformance/            conformance tests
  bench/                  benchmarks
  examples/               example apps per language
  templates/              starting points for satellite repositories and the group project strata/templates
  .gitlab/                CI files, rule scripts and merge request templates (GitLab, RFC 0001)
```

## 29.3 RFC process

An RFC is required for: every change to the schema, new behavior building blocks, new platform features, changes to the buffer format, the C interface, the transport protocol or the style format.

1. A file `spec/rfcs/NNNN-title.md` with motivation, design, impact on schema, bindings and conformance tests, and alternatives.
2. Status: `draft` → `discussion` (at least 7 days) → `accepted` or `rejected` → `implemented`.
3. Accepted RFCs update the schema, the specification, the decision log ([01](01-overview.md)) and the conformance tests in the same change set as the implementation.

Until 1.0 the core team decides; after that a steering group of core maintainers and maintainers of the tier 1 bindings.

## 29.4 Milestones

| Phase | Content | Gate |
| --- | --- | --- |
| 1 Proof | core on Windows (Linux headless in CI): buffer parser, node table, `window`, `box`, `text`, `image`, flex layout, rendering with background, border, radius, click events, `SET_BULK`; schema tool; generator for Python and Rust (layers 0 and 1); conformance tests `writer`, `reader`, parts of `kernel` | Python animates 10,000 nodes at 60 frames per second |
| 2 Interaction | `input`, `scroll` with virtualization, state variants, transitions and animations, focus and keyboard, semantics tree with AccessKit, window title bar `extended` with window roles, Mica, embedded mode and `strata-qt` on the shared Qt core with the Python package | a Strata view runs in a real PySide6 app |
| 3 Ecosystem | templates (KDL) and behavior, standard style with all standard widgets, layer 2 for Python and Rust, TypeScript binding (Node), socket transport and `strata-host`, macOS and Linux complete, public C++ API of `strata-qt`, Inspector, recording | an external app is in production use |
| 4 Expansion | web (canvas, DOM, remote), Android, shaders and in-app materials, `DataGrid`, overlays as OS windows, agent endpoint and `strata-mcp`, styles Fusion, Fluent 2, Material 3, conformance tests complete | version 1.0 with a stable schema |

## 29.5 Phase 1 in detail

The order is chosen so that every step produces something runnable and tested. Every step ends with green tests in CI.

| No. | Step | Acceptance |
| --- | --- | --- |
| 1 | Set up the repository according to 29.2, CI for Windows, macOS, Linux (build, `cargo test`, `clippy`, `schema_tool.py verify`, cargo-deny) | CI green |
| 2 | Generate schema types in Rust from the schema (build script): opcodes, property IDs, enums | compile error on any deviation from the schema |
| 3 | Buffer parser: header, records, data area, DataRef checks, diagnostics | `conformance/kernel` buffer tests, fuzz target runs 10 minutes without a finding |
| 4 | Node table (struct of arrays), `CREATE`, `DESTROY`, `APPEND`, `INSERT_BEFORE`, `DETACH`, tree rules | tests for cycles, wrong parents, moved nodes |
| 5 | Property store (sparse), `SET`, `SET_DATA`, `RESET`, `SET_BULK`, inheritance | benchmarks `submit_10k_set`, `bulk_10k` on target |
| 6 | C interface with the four functions, panic catching, event buffer with `MORE` | C test program, Miri on the FFI module |
| 7 | Windows with winit, event loop, `WINDOW_ACTION`, window events | a window opens and closes through the buffer |
| 8 | Layout with Taffy (flex), pixel snapping, `LAYOUT` events, query `node_rect` | `conformance/layout` basic flex tests |
| 9 | Rendering with Vello: `background_color`, border, radius, opacity; headless CPU renderer | `conformance/render` basic tests bit-exact |
| 10 | Text with Parley: `text`, font families, wrapping, emergency font; query `text_measure` | render tests with text |
| 11 | Images: resources, asynchronous loading, `image`, `object_fit` | `RESOURCE_READY`, render tests |
| 12 | Pointer: hit test, `events` mask, `POINTER_*`, `CLICK`, `activatable` with `ACTIVATE` | `conformance/interaction` click tests headless |
| 13 | Generator `strata-gen` with Python and Rust backends (layers 0 and 1) | `conformance/writer` and `reader` green in both languages |
| 14 | Python example "Counter" and the proof benchmark `python_10k_animate` | 60 frames per second on the reference machine |

## 29.6 Rules for working with AI agents

Anyone who speeds up the implementation with AI agents SHOULD maintain instructions for agents in the repository (`AGENTS.md`, `CLAUDE.md` and `docs/rules/`) with these fixed rules:

- This specification and the schema are the source of truth; deviations only through an RFC.
- No callbacks across the language boundary, no widgets in the core, IDs only from the schema.
- Every change comes with conformance tests; generated code is never changed by hand.
- `unsafe` only in `ffi` and `platform`, always with a `// SAFETY:` justification and Miri coverage.
- Platform behavior (IME, screen readers, window gestures) is checked on real hardware before merging; the checklist from [27](27-testing-tools.md) exists for this.

This repository implements these rules in `AGENTS.md` and `docs/rules/`.
