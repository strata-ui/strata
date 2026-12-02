# Strata Specification

Version 1.0.0-draft.2 · As of 2026-12-02 · Status: draft

Strata is a UI core for every programming language. An app describes its user interface by writing binary commands into a buffer and handing it to the core. The core is written in Rust, renders on the GPU and reports events back the same way. This specification defines how the core, bindings, templates, styles and tools must behave.

## Contents

| Chapter | Contents |
| --- | --- |
| [00 Glossary](00-glossary.md) | Terms |
| [01 Overview and decisions](01-overview.md) | Goals, non-goals, architecture, decision log |
| [02 C interface](02-c-abi.md) | Functions, configuration, return codes, threading |
| [03 Buffer format](03-buffer-format.md) | Header, command and event records, data area, example hex dump |
| [04 Value encoding](04-value-encoding.md) | Value types, units, all sub-formats in the data area |
| [05 Data model](05-data-model.md) | Node types, IDs, tree rules, resources, limits |
| [06 Commands](06-commands.md) | Semantics of all commands, catalog |
| [07 Properties](07-properties.md) | State variants, inheritance, catalog of all properties, enums |
| [08 Events](08-events.md) | Delivery, coalescing, catalog of all events |
| [09 Queries](09-queries.md) | QUERY and QUERY_RESULT |
| [10 Frame model](10-frame-model.md) | Batches, ordering, pipeline, timing |
| [11 Layout](11-layout.md) | Flex, grid, block, absolute positioning, pixel grid |
| [12 Text](12-text.md) | Fonts, shaping, wrapping, rich text, text input, IME |
| [13 Input and focus](13-input-focus.md) | Pointer, keyboard, focus, shortcuts, gestures, drag and drop |
| [14 Rendering](14-rendering.md) | Paint order, layers, materials, shaders, draw lists |
| [15 Animation](15-animation.md) | Transitions, animations, keyframes, springs, reduced motion |
| [16 Windows and overlays](16-windows-overlays.md) | Windows, title bar, insets, overlays, monitors |
| [17 Platform integration](17-platform.md) | System settings, materials, services, platform matrix |
| [18 Accessibility and agents](18-accessibility-agents.md) | Semantics tree, roles, agent endpoint |
| [19 Embedding](19-embedding.md) | Strata inside Qt, WPF, GTK and other hosts |
| [20 Transport and web](20-transport-web.md) | Socket protocol, remote mode, WebAssembly, DOM backend |
| [21 Templates and widgets](21-templates-widgets.md) | KDL templates, behaviors, standard widgets, native components |
| [22 Styles and themes](22-styles-themes.md) | Style packages, tokens, standard style, official styles |
| [23 Bindings](23-bindings.md) | Schema format, generator, layers, Tier-1 languages |
| [24 Errors and diagnostics](24-errors-diagnostics.md) | Return codes, diagnostic codes, lint |
| [25 Versioning](25-versioning.md) | Compatibility of ABI, format and schema |
| [26 Security](26-security.md) | Threat model, fuzzing, sandbox, permissions |
| [27 Testing and tools](27-testing-tools.md) | Conformance tests, screenshot tests, inspector, recording |
| [28 Platforms and distribution](28-platforms-distribution.md) | Target platforms, minimum versions, GPU, packages |
| [29 Project and roadmap](29-project-roadmap.md) | License, RFC process, milestones |

Machine-readable: [`../schema/strata.schema.toml`](../schema/strata.schema.toml) is the single normative source for IDs, types and default values. The catalog tables in chapters 05 to 09 and 24 are generated from it with `python3 tools/schema_tool.py render`. If anything disagrees, the schema wins.

## Normative language

The key words are used as in RFC 2119:

| Term | Meaning |
| --- | --- |
| **MUST** | absolute requirement |
| **MUST NOT** | absolute prohibition |
| **SHOULD** | recommendation; deviate only for a good, documented reason |
| **SHOULD NOT** | discouraged; exceptions only for a good, documented reason |
| **MAY** | optional |

Sections titled "Note" or "Example" are not normative.

## Notation

- Numbers written as `0x…` are hexadecimal.
- All multi-byte values in buffers are **little endian**.
- `u8`, `u16`, `u32`, `u64` are unsigned integers, `i32` is a signed integer; `f32` is IEEE 754 binary32.
- `v` is the 16-byte value field of a record. `v.f32[1]` is the second f32 in it, `v.u32[2]` the third u32 (bytes 8 to 11).
- `DataRef` is a reference into the data area: `v.u32[0]` = offset, `v.u32[1]` = length in bytes (see [04](04-value-encoding.md)).
- Properties are named with their schema name in `code` font, commands and events in CAPITALS.
- Text positions are always **code point indices** (Unicode scalar values), not bytes and not UTF-16 units.

## Status of the chapters

All chapters are drafts. A chapter is considered stable once its conformance test suite ([27](27-testing-tools.md)) is complete and a reference implementation passes it. Until version 1.0.0 IDs MAY change; afterwards the rules in [25](25-versioning.md) apply.

Places marked "proposal" are reasoned decisions that should be confirmed once more before 1.0.
