# 27 Testing and tools

## 27.1 Conformance test suite

The suite lives in the directory `conformance/` and is language neutral. It is the most important quality lever for "all languages": a binding only counts as conformant when it passes the suite completely.

| Part | Input | Expectation | Checks |
| --- | --- | --- | --- |
| `writer/` | JSON list of neutral operations, e.g. `{"op": "SET", "node": 2, "prop": "font_size", "value": 24}` | exact bytes (`.bin`) | the buffer writer of every binding |
| `reader/` | event buffer (`.bin`) | decoded events as JSON | the event reader of every binding |
| `kernel/` | command buffer | expected events and diagnostics (JSON) | core: semantics, error cases, negative tests |
| `layout/` | command buffer | rectangles of all nodes (JSON) | layout against the CSS reference |
| `render/` | command buffer | reference image (PNG) | rendering |
| `a11y/` | command buffer | semantics tree (JSON) | accessibility |
| `interaction/` | command buffer plus input script | events and states | focus, keyboard, dragging, text input |
| `templates/` | template files and instances | tree, values, events | templates and behavior |
| `record/` | command buffer plus `STRATA_RECORD` | `.strec` content (27.5), events, strings that must be absent or kept | recording, redaction and replay (27.4); run by the core only, bindings do not run it |
| `agent/` | command buffer plus JSON-RPC lines to the agent endpoint (18.7) | answers and events | the agent endpoint over its real transport; run by the core only, bindings do not run it |

**Rules:**

- Every test has a unique ID and a reference to the spec section it checks.
- Every tier 1 binding has a test runner that maps the neutral operations to its layer 1 API.
- **Layout reference:** The expectations in `layout/` are produced for flex and grid from a browser (the same tree as HTML/CSS) and rounded to whole physical pixels. Deviations from CSS are only allowed where this specification defines them.
- **Render reference:** Headless with the CPU renderer and bundled fonts MUST match bit for bit. GPU renderers are compared with a tolerance (at most 0.5 % differing pixels, no difference above 8 color values).
- **Input in headless mode:** Headless windows accept the commands `HOST_POINTER`, `HOST_KEY`, `HOST_TEXT` and `HOST_IME`. This way interaction tests run without a display.
- **Time:** With `DEBUG_SET` bit 5 the clock only advances through `DEBUG_ADVANCE_TIME`; this makes animation tests deterministic.

## 27.2 Benchmarks

| Benchmark | Target from [10](10-frame-model.md) |
| --- | --- |
| `submit_10k_set` | `strata_submit` with 10,000 `SET` |
| `bulk_10k` | `SET_BULK` with 10,000 entries |
| `python_10k_animate` | proof benchmark: 10,000 nodes, position and color per frame from Python, 60 frames per second |
| `cold_start` | start to first frame |
| `list_1m_scroll` | virtual list with 1 million rows, fast scrolling without missed frames |
| `text_shaping` | shaping 10,000 paragraphs in mixed fonts |
| `binding_write_rate` | write rate of layer 1 per tier 1 language ([23](23-bindings.md)) |

The reference machine is defined per release and described in the repository. CI reports regressions above 5 % as failures.

## 27.3 Manual platform check before every release

- Windows 10 and 11: Snap Layouts, Mica, dark title bar, IME (Japanese), NVDA and Narrator, taskbar progress, high scaling (200 %), mixed scaling across two displays
- macOS (oldest supported and current version): traffic lights in `extended`, full screen, menu bar, VoiceOver, Liquid Glass or vibrancy, increase contrast, reduce transparency
- Linux: GNOME and KDE on Wayland, X11, Orca, IME (Fcitx5, IBus), fractional scaling, blur behind windows
- Android: edge-to-edge, predictive back, TalkBack, on-screen keyboard, foldable device
- Web: Chrome, Firefox, Safari, canvas and DOM mode, screen readers
- Embedding: PySide6 on Windows, macOS, Linux (X11 and Wayland)

## 27.4 Tools

| Tool | Purpose |
| --- | --- |
| **Inspector** | With `STRATA_INSPECT=1` the core opens its own window (built in Strata itself): tree, properties with their origin (app, template, style, state variant, animation), event log, frame times per pipeline stage, layout overlay, semantics tree, diagnostics |
| **Recording** | With `STRATA_RECORD=file.strec` the core records all command and event buffers with timestamps (format 27.5). Contents of password fields are redacted. |
| **Replay** | `strata-replay file.strec` plays back a recording, with a window or headless; for bug reports and regression tests |
| **Hot reload** | In debug mode the core watches templates and styles that were loaded by path and reloads them on change. Instances are rebuilt with their parameters. |
| **Preview** | `strata-preview widgets.kdl` shows all templates of a file with sample values in all modes |
| **Trace** | `STRATA_TRACE=file.json` writes a timeline in Chrome trace format |
| **Schema tool** | `tools/schema_tool.py` checks the schema and generates the catalog tables |
| **Token tool** | `strata-tokens` converts Figma variables (JSON export) into tokens for `style.kdl` and back |
| **MCP server** | `strata-mcp` connects AI assistants with running Strata apps through the agent endpoint ([18](18-accessibility-agents.md)) |

## 27.5 Recording format `.strec`

```
Header (16 bytes):
  u8[4] magic "STRR"
  u16   version (1)
  u16   reserved
  u64   start_time_unix_us

Entries:
  u64   time_us since start
  u8    kind     1 = configuration (UTF-8 JSON), 2 = command buffer, 3 = event buffer,
                 4 = resource data (for path resources, the content that was read)
  u8    reserved[3]
  u32   length
  u8    data[length]
```

A recording contains everything needed to reproduce the session without the original app.
