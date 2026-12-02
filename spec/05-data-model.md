# 05 Data model

## 5.1 Node types

<!-- GENERATED:node_types -->

| Value | Type | Children | Description |
| --- | --- | --- | --- |
| 1 | `window` | one_or_more | Top-level window or embedded host surface. Has no parent. Behaves like a box for its children. |
| 2 | `box` | many | Rectangular container. Carries layout, background, border, shadows and effects. |
| 3 | `text` | none | Static text, also multi-line and formatted. |
| 4 | `image` | none | Raster or vector image from a resource. |
| 5 | `path` | none | Vector shape from SVG path data. |
| 6 | `canvas` | none | Free drawing surface: draw list, shader or writable image. |
| 7 | `input` | none | Smart primitive: single- or multi-line text input with caret, selection, IME, clipboard and undo. |
| 8 | `scroll` | many | Smart primitive: scroll area with inertia, scrollbars, virtualization. |
| 9 | `overlay` | many | Floating layer (menu, tooltip, popover, dialog, toast). Has no parent; belongs to a window via owner_window. |
| 10 | `menu` | menu_items | Menu structure. Shown natively (macOS menu bar, context menus depending on platform) or as an overlay. |
| 11 | `menu_item` | none | Entry of a menu. Submenus via the submenu property. |
| 12 | `tray` | none | Icon in the notification area (tray, menu bar). Not part of the tree. |
| 13 | `template_instance` | slots | Instance of a template. Created only through TEMPLATE_INSTANTIATE. |
| 14 | `app` | none | Implicit application node with the fixed ID 0xFFFFFFFF. Carries application-wide properties. |

Node groups (used in the column “Nodes” of the property catalog):

- `container`: `window`, `box`, `scroll`, `overlay`, `template_instance`
- `visual`: `window`, `box`, `text`, `image`, `path`, `canvas`, `input`, `scroll`, `overlay`, `template_instance`
- `item`: `box`, `text`, `image`, `path`, `canvas`, `input`, `scroll`, `template_instance`
- `text_host`: `window`, `box`, `text`, `input`, `scroll`, `overlay`, `template_instance`, `menu_item`
- `interactive`: `box`, `text`, `image`, `path`, `canvas`, `input`, `scroll`, `template_instance`
- `semantic`: `window`, `box`, `text`, `image`, `path`, `canvas`, `input`, `scroll`, `overlay`, `template_instance`

<!-- /GENERATED:node_types -->

## 5.2 IDs and namespaces

Strata has separate namespaces, each `u32`:

| Namespace | Assigned by | Valid values |
| --- | --- | --- |
| Nodes | app | `0x00000001` to `0x7FFFFFFF` |
| Nodes (internal, e.g. template internals) | core | `0x80000000` to `0xFFFFFFFE`; not addressable by the app |
| App node | fixed | `0xFFFFFFFF` |
| Resources | app | `0x00000001` to `0x7FFFFFFF` |
| Notifications | app | `0x00000001` to `0xFFFFFFFF` |
| Requests (QUERY, dialogs) | app | any, including 0 |
| Batch IDs | app | any |

Rules for node and resource IDs:

- The ID 0 is always invalid or means "none".
- Bindings MUST assign IDs in monotonically increasing order (D-004). An ID MAY only be reused after the whole number range has been used once. This way late events can never be attributed to a new node.
- `CREATE` with an ID in use produces `NODE_EXISTS` and is skipped.
- The core MUST drop events for nodes that were destroyed before delivery.

## 5.3 Tree rules

- **Roots** are nodes without a parent that are still rendered or used: `window`, `overlay`, `menu`, `tray`, `app`. All other nodes are only rendered when they hang (directly or indirectly) below a `window` or `overlay`.
- Allowed children:

| Parent | Allowed children |
| --- | --- |
| `window`, `box`, `scroll`, `overlay` | `box`, `text`, `image`, `path`, `canvas`, `input`, `scroll`, `template_instance` |
| `template_instance` | as above, into the template's slots ([21](21-templates-widgets.md)) |
| `menu` | `menu_item` |
| `text`, `image`, `path`, `canvas`, `input`, `menu_item`, `tray`, `app` | none |

  Violations produce `INVALID_PARENT`.
- A node has at most one parent. `APPEND` or `INSERT_BEFORE` of a node that is already attached moves it (no error).
- Cycles are forbidden (`CYCLE`).
- Detached nodes keep all their properties but are neither laid out nor rendered nor part of the semantics tree. In debug mode the core reports `LINT_ORPHAN_NODE` at the end of a frame for nodes that have been detached for more than 60 seconds.
- `DESTROY` destroys the whole subtree, ends animations without `ANIMATION_END`, discards pending queries with status `cancelled`, and closes windows and overlays.
- A `menu` may be referenced from several places (menu bar, context menu, tray). A `menu_item` belongs to exactly one `menu`.

## 5.4 Property storage

- For every property that applies to it, a node has a **base value** and any number of **state variants** ([07](07-properties.md)).
- Unset properties have the default from the schema or, for inheritable properties, the value of the nearest ancestor that sets them.
- Properties that do not apply to the node type are ignored (`PROPERTY_NOT_APPLICABLE`, warning).
- The core MUST store properties sparsely; unset properties MUST NOT take memory per node.

## 5.5 Windows and the app node

- A `window` is created with `CREATE` but only becomes visible after `WINDOW_ACTION show`. Properties that only take effect before the first show (`window_kind`, `transparent`, `host_surface`) MUST be set before.
- For its children a `window` behaves like a `box` with `display flex`. With `titlebar native` its content area starts below the title bar, with `extended` and `hidden` at the top edge of the window ([16](16-windows-overlays.md)).
- The app node exists from `strata_init` on and cannot be destroyed. It accepts only `SET`, `SET_DATA` and `RESET` with properties of the Application group.

## 5.6 Resources

### Lifecycle

1. `RESOURCE_CREATE` registers the resource immediately; nodes may use it in the same batch.
2. Loading and decoding run asynchronously on background threads.
3. Until they finish, the core renders nodes that use the resource as if no resource were set (image: empty, font: fallback, shader: no shader). Layout with an unknown image size uses 0 × 0.
4. Then `RESOURCE_READY` or `RESOURCE_FAILED`.
5. `RESOURCE_DESTROY` frees the ID immediately; the memory is freed once no node uses the resource any more. Nodes that still use it then behave as with resource 0.

### Kinds and formats

| Kind | Accepted data | Required |
| --- | --- | --- |
| `image` | PNG, JPEG, WebP, GIF (first frame), BMP, ICO; AVIF optional | PNG, JPEG, WebP |
| `svg` | static SVG 1.1 (no scripts, no external references), rasterized at the target size | yes |
| `font` | TrueType, OpenType, font collections, WOFF2 | TTF, OTF |
| `shader` | WGSL source with the interface from [14](14-rendering.md) | yes |
| `keyframes` | structure Keyframes ([04](04-value-encoding.md)) | yes |
| `path` | SVG path syntax (UTF-8) for `clip_path` | yes |
| `template` | KDL source ([21](21-templates-widgets.md)) | yes |
| `style` | style package as a directory path or ZIP ([22](22-styles-themes.md)) | yes |
| `cursor_image` | `u32 hotspot_x, hotspot_y`, then PNG | yes |

With the flag `data_is_path` the DataRef holds a UTF-8 path instead of the data. Relative paths refer to `resource_root` from the configuration. With `data_is_url` it holds a URL; natively, version 1 only supports `file:` URLs, on the web also `http:` and `https:` (fetched with `fetch`).

## 5.7 Limits

A core MUST support at least these limits. Exceeding them produces `LIMIT_EXCEEDED`; the affected command is skipped.

| Limit | Minimum |
| --- | --- |
| nodes per context | 16,777,216 |
| tree depth | 512 |
| children per node | 1,048,576 |
| windows at the same time | 64 |
| open overlays at the same time | 256 |
| size of a command buffer | 256 MiB |
| length of a string | 16 MiB |
| resources at the same time | 1,048,576 |
| image size | 16384 × 16384 pixels or `max_texture_size`, whichever is smaller; larger images are scaled down while decoding and reported with `UNSUPPORTED_ON_PLATFORM` |
| pending queries | 65,536 |
| concurrent animations | 1,048,576 |
| spans per RichText | 65,536 |
| entries per PaintList or ShadowList | 64 |
