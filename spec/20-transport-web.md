# 20 Transport and web

The buffer format does not depend on how it reaches the core. This chapter describes the ways other than calling the C interface directly: socket and WebSocket transport to a separate core process, and use in the browser.

## 20.1 Transports

| Transport | How it works | Use |
| --- | --- | --- |
| In-process (default) | C interface ([02](02-c-abi.md)) or directly as a Rust crate | the normal case |
| Local socket / named pipe | the app talks to the process `strata-host` | languages without usable FFI, scripts, crash isolation |
| TCP / WebSocket | like local, over the network | remote mode: app on the server, UI in the browser or on another machine |
| WebAssembly | core as a Wasm module in the browser | web apps |

Bindings MUST build their layer 1 so that only the transport layer is swapped; the buffer writer and event reader stay the same.

## 20.2 strata-host

`strata-host` is an executable that contains the core and accepts commands over a transport.

```
strata-host --listen unix:/run/user/1000/strata/app.sock
strata-host --listen pipe:strata-myapp
strata-host --listen ws://127.0.0.1:8765 --token-file token.txt
strata-host --listen wss://0.0.0.0:443 --token-file token.txt --cert cert.pem --key key.pem
```

An app MAY start `strata-host` itself as a child process and talk to it over standard input and output (`--listen stdio`). Every connection gets its own context; when the connection ends, the host closes all windows of that context.

## 20.3 Protocol

**Framing.** Every message:

```
u32 length      length of the rest in bytes
u8  kind
u8  reserved[3] 0
u8  payload[length - 4]
```

With WebSocket every message is exactly one binary frame; the length field is still included.

| kind | Direction | Content |
| --- | --- | --- |
| 1 `HELLO` | app → host | UTF-8 JSON (see below) |
| 2 `HELLO_ACK` | host → app | UTF-8 JSON with `ok`, `kernel_version`, `format_version`, `schema_version` or `error` |
| 3 `COMMANDS` | app → host | one command buffer, as with `strata_submit` |
| 4 `EVENTS` | host → app | one event buffer, as from `strata_frame` |
| 5 `PING` / 6 `PONG` | both | empty; connection check, at least every 15 s on network connections |
| 7 `CLOSE` | both | UTF-8 reason; the connection is closed afterwards |

**HELLO** replaces `strata_init`:

```json
{
  "protocol": 1,
  "format_version": 1,
  "schema_version": "1.0.0-draft.2",
  "schema_hash": "sha256:…",
  "token": "…",
  "client": "strata-python 0.1.0",
  "config": { "app_id": "dev.example.app", "app_name": "Example", "flags": 0, "renderer": "auto" }
}
```

If `format_version` differs or the token is wrong, the host answers with `HELLO_ACK` and `error` and closes. If only `schema_hash` differs, it connects and reports a diagnostic (unknown opcodes are skipped as usual).

**Sequence.** After `HELLO_ACK` the app sends `COMMANDS` as it likes; the host applies them in arrival order, like `strata_submit`. After every frame with events the host sends an `EVENTS` message.

**Back pressure.** The host reads at most 64 MiB of unprocessed commands ahead; beyond that it stops reading (TCP flow control). If the app cannot keep up with reading, the host coalesces events as described in [08](08-events.md) and sets the flag `DROPPED` from 16 MiB of undelivered events on.

**Network.** With TCP, `TCP_NODELAY` MUST be set. Resources on the same machine SHOULD be transferred by path (`data_is_path`) instead of inside the buffer.

**Security** ([26](26-security.md)):

- Local sockets: file permissions 0600 or pipe access only for the current user; token optional.
- TCP and WebSocket: token required (at least 128 random bits, constant-time comparison). Without `--cert` the host binds only to loopback addresses; TLS is required for other addresses.
- In remote mode, `data_is_path` and `file:` URLs are blocked by default (option `--allow-files <directory>`).

## 20.4 Web: overview

The core is compiled to `wasm32-unknown-unknown` and shipped as the npm package `@strata-ui/web` with a JavaScript wrapper. Two presentation modes are available; the app notices no difference because both read the same buffer format.

| | Canvas mode (`web_canvas`, default) | DOM mode (`web_dom`, flag `STRATA_INIT_WEB_DOM`) |
| --- | --- | --- |
| Rendering | the core renders with WebGPU (fallback WebGL 2) into a `<canvas>` | the core translates nodes into DOM elements with CSS |
| Appearance | pixel-identical to the desktop, including shaders | nearly identical; shaders only in embedded canvas elements |
| Layout | Taffy in the core | the browser's layout engine (small differences possible) |
| Accessibility | hidden DOM mirror tree with ARIA | native DOM with ARIA |
| Text selection, find in browser | only through Strata mechanisms; browser find finds nothing | browser default |
| Search engines | not indexable | indexable |
| Download size | larger (renderer and text system in Wasm) | smaller |
| Suitable for | tools, editors, dashboards | content-heavy pages, forms |

## 20.5 Canvas mode

- The target element is chosen through `host_surface` with `web_canvas_id`; otherwise the core creates a canvas that fills the whole page.
- Input comes from the canvas's DOM events. For text input and IME, the core positions a hidden `textarea` at the caret.
- The core MUST maintain a hidden DOM tree that mirrors the semantics tree with ARIA roles and attributes and keeps focus in sync, so that screen readers work.
- System fonts are not accessible as data in the browser. Generic families map to bundled fonts; apps SHOULD register their fonts as resources. `@strata-ui/web` optionally ships Inter and Noto subsets as a separate package.

## 20.6 DOM mode

Mapping of nodes:

| Node | DOM |
| --- | --- |
| `window` | container element (the page or `host_surface`) |
| `box`, `template_instance` | `div` with CSS `display` flex, grid or block |
| `text` | `div` with a text node, or `span`s for rich text, `a` for links |
| `image` | `img` (SVG resources as `img` with a data URL) |
| `path` | inline `svg` with `path` |
| `canvas` | `canvas` (draw list through the 2D context, shader through WebGPU) |
| `input` | `input` or `textarea` |
| `scroll` | `div` with `overflow: auto` |
| `overlay` | element in the top layer (Popover API or `dialog`) |
| `menu` | `div` with `role="menu"` |

- Properties map to CSS properties (lengths, colors, flex, grid, borders, shadows, transforms, `backdrop-filter`).
- The core turns state variants into rules of a generated style sheet with `:hover`, `:active`, `:focus`, `:focus-visible`, `:focus-within`, `:disabled`, or attribute selectors for `selected`, `checked`, `expanded`, `invalid`.
- Transitions become CSS transitions, animations use the Web Animations API.
- `LAYOUT` events come from `ResizeObserver`, `VISIBLE_RANGE` from scroll events, queries from DOM measurements.

## 20.7 App languages in the browser

| Language | Path |
| --- | --- |
| TypeScript / JavaScript | calls `@strata-ui/web` directly; the buffer writer writes directly into Wasm memory, `submit` does not copy |
| Rust | is compiled to Wasm together with the core and uses it directly |
| Python | through Pyodide and the JavaScript interface, or in remote mode on the server |
| other Wasm languages (C#, Go, Kotlin) | call the exports of the core module through the Wasm interface |

## 20.8 Remote mode in the browser

Instead of a local core, `@strata-ui/web` can connect to an app server over WebSocket. The browser renders, the app runs on the server and speaks the protocol from 20.3. Every browser connection is its own context; managing multiple sessions is the job of the server-side binding. This way the same Python app can run as a desktop app and as a web app without writing JavaScript.

## 20.9 Browser specifics

- The browser's back navigation arrives as `BACK` (phase `committed`) when the app has set the bit `keys` on the window; the core keeps an entry in the history for this.
- Clipboard, notifications and file access are subject to the browser's permissions ([17](17-platform.md)).
- Supported browsers: the two current major versions each of Chrome, Edge, Firefox and Safari.
