# 01 Overview and decisions

## 1.1 Goals

Strata MUST meet all four main goals at the same time:

| Goal | Measurable criterion |
| --- | --- |
| Extremely fast | A Python script animates 10,000 nodes with 20,000 `SET` commands per frame at a steady 60 frames per second (see [10](10-frame-model.md), performance budget). |
| For all languages | Any language that can write bytes and call a C function can use Strata. There are no callbacks from the core into the app. Bindings are generated from the schema. |
| Extremely free in design | No widgets in the core. Any design from Figma (gradients, shadows, blur, masks, custom shaders) can be expressed with primitives. |
| Simple to implement | The core connects existing Rust building blocks. One person can deliver milestone 1 in a few weeks. |

In addition:

- **Embeddable:** Strata MUST fit into existing apps (Qt, WPF, GTK) without rewriting them ([19](19-embedding.md)).
- **Native in behavior:** Window gestures, materials, system settings and assistive technology MUST behave as in native apps ([16](16-windows-overlays.md), [17](17-platform.md), [18](18-accessibility-agents.md)).
- **Agent-ready:** Every Strata app can be operated by agents and test tools through its semantics tree ([18](18-accessibility-agents.md)).

## 1.2 Non-goals

- Imitating or using the operating system's native widgets (exceptions: menus on macOS, system dialogs).
- A complete widget set **inside the core**. Widgets are made from templates ([21](21-templates-widgets.md)).
- HTML or CSS compatibility. Strata only adopts the layout semantics of flexbox and grid.
- 3D scenes, game engines, video playback with codecs in version 1.
- A state management or reactivity mechanism of its own in the core. State belongs to the app or to layer 2 of a binding.

## 1.3 Architecture

```
┌──────────────────────────────────────────────────────────────┐
│ App (Python, Rust, TypeScript, C#, Go, ...)                  │
│   Layer 2: idiomatic layer (components, state, diffing)      │
│   Layer 1: generated typed layer (buffer writer)             │
│   Layer 0: generated raw layer (loading, C calls)            │
└───────────────┬───────────────────────────────▲──────────────┘
                │ strata_submit(command buffer)  │ strata_frame(event buffer)
┌───────────────▼───────────────────────────────┴──────────────┐
│ Strata core (Rust)                                            │
│   buffer parser · node table · resources · templates          │
│   style · text · layout · scene · renderer · animation        │
│   semantics tree · platform layer · diagnostics               │
└───────────────┬──────────────────────────────────────────────┘
                │
┌───────────────▼──────────────────────────────────────────────┐
│ Operating system: windows, input, GPU, accessibility, services│
└──────────────────────────────────────────────────────────────┘
```

### Building blocks of the core

The core SHOULD use the following existing Rust libraries and wrap them behind internal interfaces so they stay replaceable:

| Task | Building block |
| --- | --- |
| Windows, input, event loop | winit (with platform-specific extensions) |
| Layout | Taffy |
| Text layout, shaping, font selection | Parley with fontique, alternatively cosmic-text |
| 2D rendering on the GPU | Vello on wgpu |
| 2D rendering on the CPU (fallback) | vello_cpu or tiny-skia |
| Accessibility | AccessKit |
| Clipboard | arboard |
| File dialogs | rfd |
| Shader validation and translation | naga |
| Image decoding | image (and resvg for SVG) |
| KDL parser | kdl |

### Layering rules

- The core MUST NOT call back into app code. All information flows as events.
- The core MUST NOT contain widgets. The only exceptions are the smart primitives `input` and `scroll` and the native components of [21](21-templates-widgets.md), section 21.5.
- Platform code MUST live in a layer of its own. The other core modules MUST NOT call operating system APIs directly.
- Everything the app can see MUST be in the schema.

## 1.4 Decision log

| No. | Decision | Rationale | Status |
| --- | --- | --- | --- |
| D-001 | The interface is a binary command buffer, not an object API | Constant cost at the language boundary, no callbacks, recordable, transportable | decided |
| D-002 | No callbacks from the core; events are fetched | Avoids crashes caused by garbage collectors, threads and ownership | decided |
| D-003 | Commands and events have a fixed size of 32 bytes; the header has 32 bytes | Branch-free parsing, simple bindings, alignment | decided |
| D-004 | The app assigns node IDs, monotonically increasing | No round trip on creation, no confusion with stale IDs | decided |
| D-005 | Queries via `QUERY` with the answer as an event | Stays within the buffer model, blocks nothing | decided |
| D-006 | Hybrid overlays: layer inside the window, OS window only when needed | Simple in the common case, native at the window edge | decided |
| D-007 | Colors in sRGB (not premultiplied), lengths in logical pixels | Matches design tools; Display P3 later as an extension | decided |
| D-008 | License MIT or Apache-2.0 at the user's choice | Rust standard, maximum adoption | decided |
| D-009 | Broad minimum versions: Windows 10, macOS 12, Android 10 | The user base (e.g. the modding community) often runs older systems | decided |
| D-010 | Templates in KDL | Readable format with an existing parser, no language design of our own | decided |
| D-011 | Tier 1: Python, Rust, TypeScript/JavaScript | Embedding in PySide6, core language, web | decided |
| D-012 | Text positions as code point indices | Neutral across languages; bindings convert | decided |
| D-013 | Layout semantics as in CSS (flex, grid, block), `flex_direction` defaults to `row` | Well known, implemented by Taffy, maps directly to the web | decided |
| D-014 | Embedding into foreign toolkits is a core feature from milestone 2 | The most important path to adoption | decided |
| D-015 | Interpolation of colors and gradients in sRGB space (gamma-encoded) | Same result as Figma and CSS | proposal |
| D-016 | No reactivity mechanism of its own in the core | State belongs to the app; the core stays small | decided |
| D-017 | Components with a lot of logic (table and tree as `DataGrid`) as a native component in Rust; everything else as templates | Identical behavior in all languages without logic in templates | proposal |
| D-018 | The whole repository, including the spec, is English | International contributors and users | decided |
| D-019 | All Tier-1 bindings stay in the main repository until 1.0; then layer 2 for Python and TypeScript and the Qt adapter move to their own repositories | Before 1.0 schema and bindings change together; afterwards these parts have their own release cycles and toolchains | decided |
| D-020 | One shared Qt core in C++ with a small C interface serves Qt C++ apps, PySide6 and PyQt6; Python uses it through `ctypes` and wraps the returned pointers, without generated Qt bindings | Event mapping, focus and the accessibility bridge exist once; no wheel per PySide6 version, no separate PyQt6 wrapper | decided |
| D-021 | The organisation is hosted on the self-hosted GitLab instance `code.moddingforge.com` (group `strata`, main repository `strata/strata`, default branch `master`), with GitLab CI and merge requests ([RFC 0001](rfcs/0001-gitlab-hosting.md)) | The maintainers already operate this instance and its runners; no change to schema, bindings or conformance | decided |

New decisions are added through the RFC process ([29](29-project-roadmap.md)).
