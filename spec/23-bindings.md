# 23 Bindings

A binding connects a programming language to Strata. It consists of three layers; the first two are generated completely from the schema.

| Layer | Content | Origin |
| --- | --- | --- |
| 0 Raw layer | loading the native library or connecting to `strata-host`, the functions from [02](02-c-abi.md), constants for all IDs | generated |
| 1 Typed layer | buffer writer with one method per command and property, event reader with typed events, ID allocation, sub-formats, queries with answer matching, widget classes from style manifests | generated |
| 2 Idiomatic layer | component model, state, diffing, dispatching events to handlers, integration into the language's event loop | handwritten, thin |

## 23.1 The schema as generator input

`schema/strata.schema.toml` contains:

| Section | Content |
| --- | --- |
| `[meta]` | versions, magic values, sizes, ID ranges |
| `[node_groups]` | groups of node types |
| `[node_types].entries` | node types with ID, name, allowed children |
| `[enums.<Name>]` | `values` (order = value from `start` on), `flags` for bit masks, optional `doc` |
| `[commands].entries` | opcode, name, group, usage of `node`, `prop`, `a`, `b`, `v`, description |
| `[properties].entries` | ID, name, group, type, default, nodes, `anim`, `inherit`, description |
| `[events].entries` | type, name, group, usage of `sub`, `node`, `a`, `b`, `v`, `data`, description |
| `[queries].entries` | QueryKind, arguments, result, layout dependency |
| `[diagnostics].entries` | code, name, severity, description |

Type notation: see [04](04-value-encoding.md). The tool `tools/schema_tool.py` checks the schema (unique IDs, valid types and references, ID ranges per group) and generates the catalog tables of this specification. It MUST run in CI (`verify`).

## 23.2 Generator

The generator `strata-gen` reads the schema and the style manifests (`widgets.kdl`) and produces layers 0 and 1 for a target language:

```
strata-gen --lang python     --out bindings/python/strata/_generated
strata-gen --lang rust       --out bindings/rust/strata/src/generated
strata-gen --lang typescript --out bindings/typescript/src/generated
```

- A language backend consists of templates (for the generator's template engine) and a small description of the type mapping. A new backend SHOULD need fewer than 1,000 lines.
- Generated code MUST be deterministic (same input, same output) and carry a header line with the schema version and hash.
- Generated code MUST NOT be changed by hand; adjustments belong in layer 2 or in the backend.

## 23.3 Requirements for layers 0 and 1

- Checking `strata_abi_version` and `format_version` when loading, with an understandable error message.
- **Buffer writer:** reusable, growing buffer; one method per command, one typed setter per property with an optional state, e.g. `set_background_color(node, color, state=State.HOVER)`; automatic management of the data area (strings, lists, sub-formats); `submit()`.
- **Bulk changes:** methods for `SET_BULK` that take the language's arrays directly (Python: `array`, `memoryview`, NumPy; TypeScript: TypedArrays; Rust: slices).
- **ID allocation:** monotonic and thread safe ([05](05-data-model.md)).
- **Event reader:** iterates over the event buffer and yields typed events. Data from the data area is copied while reading or kept valid until the next `frame`.
- **Queries:** `query(...)` returns a future or promise that is fulfilled by the matching `QUERY_RESULT` ([09](09-queries.md)).
- **Threads:** a buffer belongs to one thread; `submit` from any thread is allowed; `frame` only on the UI thread.
- **Performance:** on the reference machine, layer 1 SHOULD write at least 2 million `SET` per second as individual calls and at least 20 million per second through `SET_BULK` (measured as in [27](27-testing-tools.md)).

## 23.4 Requirements for layer 2

Layer 2 is free in its design but MUST follow these rules:

- State lives in the app. Changes are collected per frame and submitted as **one** batch.
- Diffing with stable keys, so that nodes (and with them focus, scroll position, animations) are kept.
- Event handlers are kept in a table node ID → handler; the core never calls back.
- Values of input fields are not mirrored back ([12](12-text.md), 12.7).
- Defaults for accessibility: components set role and name.
- A seemingly synchronous query API does not drop events ([09](09-queries.md)).

## 23.5 Naming conventions

| Schema | Python | Rust | TypeScript |
| --- | --- | --- | --- |
| property `font_size` | `font_size` | `font_size` | `fontSize` |
| enum `FlexDirection`, value `row_reverse` | `FlexDirection.ROW_REVERSE` | `FlexDirection::RowReverse` | `FlexDirection.RowReverse` |
| flags `StateMask`, value `focus_visible` | `State.FOCUS_VISIBLE` (IntFlag) | `State::FOCUS_VISIBLE` (bitflags) | `State.FocusVisible` |
| command `SET_DATA` | `batch.set_data(...)` | `batch.set_data(...)` | `batch.setData(...)` |
| event `TEXT_CHANGED` | `TextChanged` (dataclass) | `Event::TextChanged { .. }` | `{ type: "TextChanged", ... }` |
| widget `TextField` | `TextField` | `TextField` | `TextField` |
| widget event (parameter `checked`) | signal `toggled` or `checked_changed` | callback `on_checked_changed` | `onCheckedChanged` |

## 23.6 Tier 1 languages

### Python

- Minimum version CPython 3.10; PyPy where possible.
- Layer 0 through `ctypes` (no compile step), native library included in the wheel of the low-level package `strata-ui-core` ([28](28-platforms-distribution.md)).
- Layer 1: pre-built `struct.Struct` objects and `pack_into` into a growing `bytearray`; events as lightweight dataclasses; complete type hints (`.pyi`).
- Event loop: `App.run()` (blocking) and `App.run_async()` for `asyncio`. The latter alternates between `strata_frame` with a timeout up to the next due `asyncio` timer (at most 16 ms) and one pass of the `asyncio` loop.
- Layer 2: declarative components with state and diffing; widgets with Qt-like signals (`clicked.connect(...)`), so that people coming from PySide6 find their way around.
- Embedding: package `strata-ui-qt` on the shared Qt core ([19](19-embedding.md), 19.8).

### Rust

- `strata-core`: the core itself. Rust apps use it directly without the C interface; the buffer format stays the same so that recording and tools work.
- `strata-sys`: raw binding to the C interface for apps that want to load a prebuilt library.
- `strata`: safe, typed layer 1 (builder, event enum, queries as futures).
- `strata-ui`: layer 2 with components, an optional `ui!` macro and signals.

### TypeScript / JavaScript

- `@strata-ui/core`: Node.js through N-API (prebuilt), Deno and Bun through their FFI.
- `@strata-ui/web`: the core as WebAssembly for the browser ([20](20-transport-web.md)); the buffer writer writes directly into Wasm memory.
- Shared layer 1 on `DataView` and TypedArrays; type definitions (`.d.ts`) generated.
- Layer 2: `@strata-ui/jsx` (JSX runtime with signals) and `@strata-ui/widgets`.

## 23.7 Further languages (tier 2)

C#, C++, Go, Kotlin/Java, Swift, Dart, Lua and others are offered after 1.0 through generator backends, initially only with layers 0 and 1. A language is officially listed as tier 2 once its binding passes the conformance test suite completely ([27](27-testing-tools.md)). Community bindings are explicitly welcome; they SHOULD use the generator instead of handwritten code.
