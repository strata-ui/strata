# 00 Glossary

| Term | Meaning |
| --- | --- |
| **Agent** | A program (e.g. an AI agent or a test tool) that operates a Strata app through its semantics tree. See [18](18-accessibility-agents.md). |
| **App** | The program that uses Strata, in any language. |
| **App node** | The implicit node with the ID `0xFFFFFFFF` of type `app`. Carries application-wide properties such as the dock badge and the global menu bar. |
| **Batch** | A command buffer handed over with one call of `strata_submit`. Applied atomically in one frame. |
| **Behavior** | Built-in logic building block for templates, e.g. `toggle` or `drag_value`. |
| **Binding** | The connection of a programming language to Strata. Consists of layer 0 (raw layer), layer 1 (typed layer) and optionally layer 2 (idiomatic layer). |
| **Capabilities** | Capabilities of the current platform, reported by the core after startup. |
| **Command** | A 32-byte record in the command buffer (opcode plus fields). |
| **Command buffer** | Byte sequence made of header, command records and data area. Magic `STRA`. |
| **Core** | The native Strata library (Rust) that processes commands, computes layout and renders. Also called the kernel. |
| **Data area** | Part of a buffer with variable-length data (texts, lists, structures). |
| **DataRef** | Reference from a record into the data area: offset and length. |
| **Embedded mode** | Strata renders into a foreign native surface, e.g. a `QWidget`. See [19](19-embedding.md). |
| **Event** | A 32-byte record in the event buffer. Magic `STRE`. |
| **Fallback** | Defined replacement behavior when a platform lacks a capability. |
| **Frame** | One pass of the core pipeline: apply commands, resolve style, shape text, layout, scene, render. |
| **Host** | With embedding: the foreign toolkit (Qt, WPF, GTK) that owns the surface. With transport: the process `strata-host`. |
| **Logical pixel (px)** | Length unit independent of display density. Physical pixels = logical pixels × scale factor. |
| **Material** | Translucent, blurred background. System materials (Mica, vibrancy) are drawn by the operating system, in-app materials by the core. |
| **Node** | Element of the UI tree with ID, type and properties. |
| **Overlay** | Node of type `overlay`: menu, tooltip, popover, dialog, toast. Shown in a hybrid way as a layer inside the window or as an OS window of its own. |
| **Primitive** | Node type of the core. Strata has no widgets in the core, only primitives. |
| **Resource** | Large data registered once (image, font, shader, template, style) with an ID of its own. |
| **Safe area** | Part of a window not covered by system elements (title bar buttons, notch, system bars, keyboard). |
| **Schema** | The file `schema/strata.schema.toml`. The single normative source of all IDs. |
| **Semantics tree** | Tree derived from roles, names, states and actions, for assistive technology and agents. |
| **Slot** | Named attachment point for children in a template instance. |
| **Smart primitive** | Primitive with built-in behavior that cannot sensibly be built from other primitives: `input`, `scroll`. |
| **State variant** | Property value that applies only in a state (e.g. `hover`). Applied by the core without asking the app. |
| **Style** | Package of tokens, template variants, icons and font references that determines how all widgets look. |
| **Template** | Reusable subtree with parameters and behavior, described in KDL. The basis of the standard widgets. |
| **Theme mode** | Variant of a style, e.g. `light`, `dark`, `high_contrast_dark`. |
| **Tier 1** | Languages with full support (all three layers, conformance tests, official packages): Python, Rust, TypeScript/JavaScript. |
| **Token** | Named design value (color, spacing, radius, typography), e.g. `accent/default`. |
| **Window** | Node of type `window`. A native window or an embedded surface. |
| **Window role** | Property `window_role`, through which nodes in the title bar declare their meaning for the system hit test. |
