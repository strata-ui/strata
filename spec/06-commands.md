# 06 Commands

This chapter defines the effect of every command. Field usage is listed in the catalog at the end (generated from the schema). For all commands:

- Commands are applied in buffer order ([10](10-frame-model.md)).
- A command that refers to an unknown node produces `UNKNOWN_NODE` and is skipped.
- A command that makes no sense for the node type produces `WRONG_NODE_TYPE`.
- Unknown opcodes produce `UNKNOWN_OPCODE` (warning) and are skipped. This keeps older cores usable to a degree with newer bindings.

## 6.1 Tree

**CREATE.** Creates a node of type `a`. The type `app` cannot be created. A `template_instance` only comes from `TEMPLATE_INSTANTIATE`; `CREATE` with this type produces `INVALID_VALUE`.

**DESTROY.** See [05](05-data-model.md), section 5.3. Destroying a window closes it without `WINDOW_CLOSE_REQUESTED` but with `WINDOW_CLOSED`. If a destroyed node has focus, focus moves to the nearest focusable ancestor or, if there is none, to the window.

**APPEND / INSERT_BEFORE.** Field `b` of `APPEND` selects the slot for template instances; for all other nodes it MUST be 0. With `INSERT_BEFORE` the reference node MUST be a child of the parent, otherwise `INVALID_PARENT`. Moving within the same parent is allowed and keeps state (focus, scroll position, running animations).

**DETACH.** Does not keep focus: if the subtree has focus, it is handed on as with `DESTROY`.

**DESTROY_CHILDREN.** Equivalent to `DESTROY` for every child in order, but faster. `b = 0xFFFFFFFF` affects all slots.

## 6.2 Properties

**SET / SET_DATA.** Sets the base value (`b = 0`) or a state variant (`b` = bit mask of `StateMask`) of a property. Rules for variants are in [07](07-properties.md). If a transition is set for the property and the effective value changes because of this, the transition starts ([15](15-animation.md)).

**RESET.** `prop = 0` removes all set values of the node for the given state mask; with `prop = 0` and `b = 0xFFFFFFFF` all base values and variants are removed.

**SET_BULK.** Works like `a` individual `SET` commands with the same property and state mask, in entry order. Errors in individual entries are reported as `DIAGNOSTIC` with the command index and the entry index in `v.u32[2]` of the diagnostic. Only for fixed-size types.

## 6.3 Animation

See [15](15-animation.md). `ANIMATE` on a property that cannot be animated produces `INVALID_VALUE`.

## 6.4 Resources

**RESOURCE_CREATE** with an ID in use produces `NODE_EXISTS`. **RESOURCE_WRITE** is only allowed for resources of kind `image` that were created without data (empty DataRef) or from pixel data; the format `a` MUST be the same for all writes to the same resource. The core MAY merge writes within one frame.

## 6.5 Templates

**TEMPLATE_INSTANTIATE** is only valid after `TEMPLATE_REGISTERED` for the resource. Before that, the command creates an empty instance that is built automatically after registration; properties the app sets in the meantime are kept.

## 6.6 Windows

**WINDOW_ACTION.** Actions take effect asynchronously; the core reports the result through window events. `close` behaves like a close by the user but ignores `prevent_close`. `begin_move` starts moving with the currently pressed pointer (for custom title bars without `window_role`) and is only valid during a `POINTER_DOWN`. `request_attention` flashes the taskbar icon or bounces the dock icon.

**WINDOW_RESTORE_GEOMETRY.** The blob comes from the query `window_geometry`. If the saved display no longer exists, the core MUST move the window fully visible onto the primary display.

## 6.7 Focus and input

**FOCUS** on a node that is not focusable, invisible or disabled produces `INVALID_VALUE` (warning) and has no effect. **SCROLL_TO** clamps the target position to the valid range. **INPUT_SET_SELECTION** clamps indices to the text length. **INPUT_REPLACE** creates an undo step and `TEXT_CHANGED`. **POINTER_CAPTURE** is only valid while the pointer is pressed. **SHOW_CONTEXT_MENU** uses a native menu when `native_context_menus` is set on the app node and the platform offers it, otherwise an overlay of type `menu` created by the core.

## 6.8 Queries

See [09](09-queries.md).

## 6.9 Platform services

See [17](17-platform.md). Services the platform does not offer produce `UNSUPPORTED_ON_PLATFORM` (info) and have no effect; dialogs then return `DIALOG_RESULT` with status `unsupported`.

## 6.10 Diagnostics

**MARK** is used for synchronization, e.g. in tests: "wait until everything up to here is applied". **DEBUG_SET** flags: bit 0 draw layout outlines, bit 1 tint repainted areas, bit 2 lint checks, bit 3 show performance overlay, bit 4 show the focus path, bit 5 manual clock (headless only; time advances only with **DEBUG_ADVANCE_TIME**).

## 6.11 Embedding

The `HOST_*` commands are only valid for windows with `host_surface` set and for all windows in headless mode, otherwise `WRONG_NODE_TYPE`. Details in [19](19-embedding.md) and [27](27-testing-tools.md).

## 6.12 Catalog

<!-- GENERATED:commands -->

#### General

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0000 | `NOP` |  |  |  |  |  | No effect. May be used as padding. |

#### Tree

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0001 | `CREATE` | new node ID |  | NodeType |  |  | Creates a node. Afterwards it has no parent and all properties at their defaults. |
| 0x0002 | `DESTROY` | node |  |  |  |  | Destroys the node with its subtree, running animations and pending queries. Also applies to window, overlay, menu, tray. |
| 0x0003 | `APPEND` | parent |  | child | slot index (0 = default) |  | Appends the child at the end. A child that is already attached is moved. |
| 0x0004 | `INSERT_BEFORE` | parent |  | child | reference node |  | Inserts the child before the reference node. Reference 0 equals APPEND into slot 0. |
| 0x0005 | `DETACH` | node |  |  |  |  | Detaches the node without destroying it. |
| 0x0006 | `DESTROY_CHILDREN` | parent |  |  | slot index, or 0xFFFFFFFF for all |  | Destroys all children (of one slot). |

#### Properties

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0010 | `SET` | node | property ID |  | StateMask (0 = base value) | value | Sets a fixed-size property. |
| 0x0011 | `SET_DATA` | node | property ID |  | StateMask | DataRef | Sets a variable-length property (string, data:*). |
| 0x0012 | `RESET` | node | property ID, or 0 for all |  | StateMask |  | Removes a set value. Afterwards the inherited or default value applies. |
| 0x0013 | `SET_BULK` |  | property ID | count | StateMask | DataRef to BulkEntries | Sets the same fixed-size property on many nodes. For mass updates from slow languages. |

#### Animation

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0014 | `SET_TRANSITION` | node | property ID |  |  | DataRef to TransitionSpec | Makes later changes of this property animate. Empty data removes the transition. |
| 0x0015 | `ANIMATE` | node | property ID |  |  | DataRef to AnimationSpec | Animates the property from its current value to the target value. |
| 0x0016 | `ANIMATE_KEYFRAMES` | node | property ID | keyframes resource | AnimationFlags | f32[0] iterations (inf allowed), f32[1] duration ms, f32[2] delay ms | Plays a keyframes resource on the property. |
| 0x0017 | `STOP_ANIMATION` | node | property ID, or 0 for all | 0 = jump to end value, 1 = keep current value |  |  | Stops running animations. Produces ANIMATION_END with cancelled. |

#### Resources

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0020 | `RESOURCE_CREATE` | new resource ID |  | ResourceKind | ResourceFlags | DataRef to content or path/URL | Registers a resource. Loading and decoding run asynchronously; the result arrives as RESOURCE_READY or RESOURCE_FAILED. |
| 0x0021 | `RESOURCE_DESTROY` | resource ID |  |  |  |  | Frees the resource as soon as no node uses it any more. |
| 0x0022 | `RESOURCE_WRITE` | image resource |  | PixelFormat |  | DataRef to PixelWrite | Writes pixels into an image resource (whole or a sub-rectangle). For canvases, video frames, dynamic images. |

#### Templates

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0028 | `TEMPLATE_INSTANTIATE` | new instance ID |  | template resource |  |  | Creates a template_instance. Internal nodes get IDs from the kernel range and cannot be addressed by the app. |

#### Windows

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0030 | `WINDOW_ACTION` | window |  | WindowAction |  |  | Performs a window action. |
| 0x0031 | `WINDOW_RESTORE_GEOMETRY` | window |  |  |  | DataRef to geometry blob | Restores a window geometry saved earlier with the window_geometry query. |

#### Focus and input

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0040 | `FOCUS` | node |  |  | 1 = force focus ring |  | Moves focus programmatically. |
| 0x0041 | `BLUR` | node |  |  |  |  | Removes focus if this node has it. |
| 0x0042 | `SCROLL_TO` | scroll |  | ScrollBehavior |  | f32[0..1] target position | Scrolls to a position. |
| 0x0043 | `SCROLL_INTO_VIEW` | node |  | ScrollBehavior | ScrollAlign |  | Scrolls all enclosing scroll nodes so the node becomes visible. |
| 0x0044 | `INPUT_SET_SELECTION` | input |  | start (code point) | end (code point) |  | Sets the selection or the caret (start = end). |
| 0x0045 | `INPUT_REPLACE` | input |  | start | end | DataRef to UTF-8 text | Replaces a range as an undoable edit. |
| 0x0046 | `POINTER_CAPTURE` | node |  | pointer ID |  |  | Routes all events of this pointer to the node until release or POINTER_RELEASE. |
| 0x0047 | `POINTER_RELEASE` | node |  | pointer ID |  |  | Ends a pointer capture. |
| 0x0048 | `SHOW_CONTEXT_MENU` | menu |  | window |  | f32[0..1] position in window coordinates | Opens a context menu (native or as an overlay, see spec/16). |

#### Queries

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0050 | `QUERY` | queried node or 0 |  | QueryKind | request ID (chosen by the app) | arguments depending on QueryKind | Asks a query. The answer arrives as QUERY_RESULT with the same request ID. |

#### Platform services

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0060 | `CLIPBOARD_WRITE` |  |  |  |  | DataRef to ClipboardData | Writes one or more formats to the clipboard. |
| 0x0061 | `NOTIFY` | notification ID (chosen by the app) |  |  |  | DataRef to NotificationSpec | Shows a system notification. |
| 0x0062 | `NOTIFY_WITHDRAW` | notification ID |  |  |  |  | Removes a notification. |
| 0x0063 | `TASKBAR_PROGRESS` | window |  | TaskbarState |  | f32[0] progress 0..1 | Progress in the taskbar, dock or launcher. |
| 0x0064 | `FILE_DIALOG` | owner window or 0 |  | FileDialogKind | request ID | DataRef to FileDialogSpec | Opens a native file dialog. The result arrives as DIALOG_RESULT. |
| 0x0065 | `MESSAGE_BOX` | owner window or 0 |  | MessageBoxKind | request ID | DataRef to MessageBoxSpec | Shows a native message box. The result arrives as DIALOG_RESULT. |
| 0x0066 | `OPEN_URI` |  |  |  |  | DataRef to UTF-8 URI | Opens a URI with the default application. |
| 0x0067 | `REVEAL_IN_FILE_MANAGER` |  |  |  |  | DataRef to UTF-8 path | Shows a file in the file manager. |
| 0x0068 | `HAPTIC` |  |  | Haptic |  |  | Triggers haptic feedback where available. |

#### Diagnostics

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0070 | `MARK` |  |  | any marker |  |  | Produces MARK_REACHED once all preceding commands are applied. |
| 0x0071 | `DEBUG_SET` |  |  | debug flags |  |  | Toggles debug features (layout outlines, repaint highlighting, lint checks, manual clock). |
| 0x0072 | `DEBUG_ADVANCE_TIME` |  |  |  |  | f32[0] milliseconds | Only with the manual clock (DEBUG_SET bit 5, headless): advances the kernel clock and renders a frame. |

#### Embedding

| Opcode | Name | node | prop | a | b | v | Effect |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0080 | `HOST_RESIZE` | embedded window |  |  |  | f32[0..1] logical size, f32[2] scale factor | The host reports size and scale of the surface. |
| 0x0081 | `HOST_POINTER` | embedded window |  | HostPointerKind | (PointerType << 8) \| MouseButton, Modifiers in bits 16..31 | f32[0..1] position, f32[2..3] wheel delta | The host forwards a pointer event. |
| 0x0082 | `HOST_KEY` | embedded window |  | logical key | Modifiers, bit 31 = pressed | u32[0] physical code, u32[1] location | The host forwards a key event. |
| 0x0083 | `HOST_TEXT` | embedded window |  |  |  | DataRef to UTF-8 text | The host forwards committed text. |
| 0x0084 | `HOST_IME` | embedded window |  | CompositionPhase |  | DataRef to ImeState | The host forwards the IME state. |
| 0x0085 | `HOST_FOCUS` | embedded window |  | HostFocus |  |  | The host hands focus in or takes it away. |
| 0x0086 | `HOST_VISIBILITY` | embedded window |  | 0 = hidden, 1 = visible |  |  | The host reports visibility. Hidden surfaces are not rendered. |

<!-- /GENERATED:commands -->
