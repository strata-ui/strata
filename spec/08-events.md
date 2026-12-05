# 08 Events

## 8.1 Delivery

- Events are produced in the core and written into the app's buffer by `strata_frame` ([02](02-c-abi.md)). Data in the event buffer is only valid until the next call of `strata_frame`; bindings MUST copy or decode it before that.
- After `strata_init` the first events are always `CAPABILITIES`, then `SYSTEM_SETTINGS`.
- Events are delivered in the order in which they occurred. For the same node the order is strict.
- An event for a node that was destroyed before delivery is dropped.
- If the internal queue overflows (minimum capacity 65,536 events), the core first drops coalescable events (8.3), then the oldest ones, and sets the flag `DROPPED` in the next event buffer.

## 8.2 Opt-in through `events`

Many events are only produced when the target node has the matching bit set in its property `events` (see the description in the catalog). This keeps the event stream small. Always reported are core, window, semantics, input (for `input`), drag and animation events, as well as `ACTIVATE` for `activatable` nodes.

## 8.3 Coalescing

The following events are coalesced per frame and node; only the last one is delivered: `POINTER_MOVE` (per pointer ID), `SCROLL`, `LAYOUT`, `DRAG_OVER`, `WINDOW_RESIZED`, `WINDOW_MOVED`, `VISIBLE_RANGE`. For `PINCH` and `ROTATE` the deltas are multiplied or added. `WHEEL` deltas are added as long as mode and modifiers stay the same.

Apps that need every pointer movement (drawing apps) set `max_event_coalesce_ms = 1` in the configuration; then the core does not coalesce.

## 8.4 Target node of pointer events

1. The core determines the topmost node under the pointer with a hit test ([13](13-input-focus.md)).
2. The event goes to the **deepest node on the path from that node to the root** that has the matching bit set in `events`. If none has it set, no event is produced.
3. The core does not propagate events further ("bubbling"). Layer 2 of a binding MAY implement bubbling itself, since it knows the tree.
4. With `POINTER_CAPTURE` all events of the pointer go to the capturing node, regardless of the hit test.

Coordinates: `v.f32[0..1]` are local to the border box of the target node (converted before its transform), `v.f32[2..3]` relative to the window's content area, both in logical px.

## 8.5 Keyboard: processing order

A key press passes through these stages. The first stage that consumes it ends processing:

1. IME composition (if active).
2. Focused `input`: text input, caret, selection and standard shortcuts (copy, paste, cut, select all, undo, redo, word navigation). Likewise a focused template instance (or a part of it) whose behaviors take keys: `drag_value` and `increment` take the arrows, Page Up and Page Down, Home and End ([21.3](21-templates-widgets.md#213-behavior-building-blocks)). Likewise a focused selectable `text` ([12.5](12-text.md#125-selectable-static-text)): Shift+arrow keys extend its selection, primary+C copies it when it has one.
3. Native menus (macOS menu bar).
4. `shortcut` and `item_shortcut`: first nodes on the focus path (from the focus to the root), then all other visible, enabled nodes of the window in tree order.
5. Focus navigation: Tab, Shift+Tab, arrow keys in focus groups.
6. Triggering: Enter and Space on `activatable` nodes; Escape closes overlays with `dismiss escape`.
7. `default_button` (Enter) and `cancel_button` (Escape) of the window.
8. `KEY_DOWN` to the focused node or the nearest ancestor with the bit `keys`.
9. Keyboard scrolling, when stage 8 found no node: arrow keys, Page Up, Page Down, Space (Shift+Space backwards), Home and End move the nearest `scroll` node on the focus path, or else the one under the pointer, if it can move that way. Before that, primary+C copies the selection of a selectable `text` in the window ([12.5](12-text.md#125-selectable-static-text)). In an embedded surface with forwarded input, a key no stage consumed goes back to the host as `KEY_UNHANDLED` ([19.2](19-embedding.md)).

`KEY_UP` is only delivered when the matching `KEY_DOWN` was delivered.

## 8.6 Catalog

<!-- GENERATED:events -->

#### Core

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0001 | `BATCH_APPLIED` |  |  | batch ID | number of errors |  |  | A command buffer has been applied completely. |
| 0x0002 | `DIAGNOSTIC` | Severity | affected node or 0 | command index in the buffer | diagnostic code | u32[0] batch ID, u32[1] opcode, u32[2..3] DataRef to message |  | Warning or error about a command. |
| 0x0003 | `CAPABILITIES` |  |  |  |  |  | Capabilities | Capabilities of the platform. Sent as the first event after strata_init. |
| 0x0004 | `FRAME` |  | window | timestamp µs (lower 32 bits) | timestamp µs (upper 32 bits) | f32[0] time since the last frame in ms, u32[1] frame number |  | Display refresh (only with frame_events). |
| 0x0005 | `MARK_REACHED` |  |  | marker | batch ID |  |  | Answer to MARK. |
| 0x0006 | `QUERY_RESULT` | QueryKind | queried node | QueryStatus | request ID | fixed-size result or DataRef | depends on QueryKind | Answer to QUERY. |
| 0x0007 | `RESOURCE_READY` |  | resource ID |  |  | f32[0..1] natural size (images) or 0 |  | Resource loaded and ready to use. |
| 0x0008 | `RESOURCE_FAILED` |  | resource ID |  | diagnostic code | u32[2..3] DataRef to message |  | Resource could not be loaded. |
| 0x0009 | `TEMPLATE_REGISTERED` |  | template resource |  |  |  | ParamList | Template compiled; parameters and their dynamic property IDs. |
| 0x000A | `SYSTEM_SETTINGS` |  |  |  |  |  | SystemSettings | System settings (light/dark, accent color, contrast, motion, transparency, text size). After startup and on every change. |
| 0x000B | `APP_LIFECYCLE` | LifecyclePhase |  |  |  |  |  | Application lifecycle (mostly mobile). |
| 0x000C | `OPEN_URLS` |  |  |  |  |  | StringList | The app should open files or URLs (double-click on a file, deep link). |
| 0x000D | `MONITORS_CHANGED` |  |  |  |  |  | MonitorList | Displays added, removed or changed (resolution, scale, arrangement). |
| 0x000E | `REDRAW_REQUESTED` |  | window |  |  |  |  | Embedded mode only: the kernel needs another frame (animation running, changes pending). The host calls strata_frame at the next display refresh. |

#### Window

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0010 | `WINDOW_CLOSE_REQUESTED` |  | window |  |  |  |  | The user wants to close. Without prevent_close the kernel closes the window afterwards. |
| 0x0011 | `WINDOW_CLOSED` |  | window |  |  |  |  | The window is closed; the node exists until DESTROY. |
| 0x0012 | `WINDOW_RESIZED` |  | window |  |  | f32[0..1] size, f32[2] scale factor |  | Size or scale changed. |
| 0x0013 | `WINDOW_MOVED` |  | window |  |  | f32[0..1] position |  | Window moved (not on Wayland). |
| 0x0014 | `WINDOW_STATE_CHANGED` |  | window | WindowState |  |  |  | State changed. |
| 0x0015 | `WINDOW_FOCUS_CHANGED` |  | window | 1 = active, 0 = inactive |  |  |  | Window activated or deactivated. |
| 0x0016 | `WINDOW_INSETS_CHANGED` |  | window |  |  |  | Insets | Title bar insets and safe areas changed. |
| 0x0017 | `WINDOW_OCCLUSION_CHANGED` |  | window | 1 = visible, 0 = occluded or minimized |  |  |  | Visibility, for saving energy. |

#### Pointer

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0020 | `POINTER_DOWN` | (PointerType << 8) \| MouseButton | target node | pointer ID | Modifiers | f32[0..1] local, f32[2..3] window |  | Button or touch pressed (mask pointer_buttons). |
| 0x0021 | `POINTER_UP` | (PointerType << 8) \| MouseButton | target node | pointer ID | Modifiers | f32[0..1] local, f32[2..3] window |  | Button or touch released. |
| 0x0022 | `POINTER_MOVE` | (PointerType << 8) | target node | pointer ID | Modifiers | f32[0..1] local, f32[2..3] window |  | Pointer movement (mask pointer_move); coalesced per frame and node. |
| 0x0023 | `POINTER_ENTER` |  | node | pointer ID |  |  |  | The pointer enters the node (mask hover). |
| 0x0024 | `POINTER_LEAVE` |  | node | pointer ID |  |  |  | The pointer leaves the node. |
| 0x0025 | `POINTER_CANCEL` |  | node | pointer ID |  |  |  | The system cancelled the pointer sequence (e.g. a gesture took over). |
| 0x0026 | `WHEEL` | WheelDeltaMode | target node |  | Modifiers | f32[0..1] delta, f32[2..3] local |  | Mouse wheel or touchpad (mask wheel), unless a scroll node consumes it. |
| 0x0027 | `CLICK` | MouseButton | target node | click count | Modifiers | f32[0..1] local, f32[2..3] window |  | Complete click or tap (mask click). |
| 0x0028 | `CONTEXT_MENU` |  | target node | 0 = pointer, 1 = keyboard, 2 = long press |  | f32[0..1] local, f32[2..3] window |  | Context menu requested (mask context_menu). |
| 0x0029 | `PINCH` | GesturePhase | target node |  |  | f32[0] scale since the last event, f32[1..2] center local |  | Two-finger zoom (mask gestures). |
| 0x002A | `ROTATE` | GesturePhase | target node |  |  | f32[0] angle in degrees since the last event, f32[1..2] center local |  | Two-finger rotation (mask gestures). |
| 0x002B | `PEN` |  | target node | pointer ID |  | f32[0] pressure 0..1, f32[1..2] tilt in degrees, f32[3] twist |  | Pen data, directly after the matching pointer event. |
| 0x002C | `CURSOR_CHANGED` |  | embedded window | Cursor | cursor_image resource or 0 |  |  | Embedded mode with forwarded input: the host should show this mouse cursor. |

#### Keyboard

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0030 | `KEY_DOWN` | 1 = repeat | focused node | logical key | Modifiers | u32[0] physical code, u32[1] location |  | Key pressed (mask keys), unless consumed by input, a shortcut or focus navigation. |
| 0x0031 | `KEY_UP` |  | focused node | logical key | Modifiers | u32[0] physical code, u32[1] location |  | Key released. |
| 0x0032 | `TEXT_INPUT` |  | focused node |  |  |  | UTF-8 text | Committed text for custom editors (mask text_input), not for input nodes. |

#### Focus

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0038 | `FOCUS` | 1 = focus ring visible | node | FocusReason |  |  |  | The node receives focus (mask focus). |
| 0x0039 | `BLUR` |  | node |  |  |  |  | The node loses focus. |
| 0x003A | `FOCUS_EXIT` |  | embedded window | FocusExitDirection |  |  |  | Tab leaves the embedded surface; the host should move focus on. |
| 0x003B | `KEY_UNHANDLED` |  | embedded window | logical key | Modifiers | u32[0] physical code, u32[1] location |  | Embedded mode: Strata did not consume a forwarded key press; the host should handle it itself (e.g. its shortcuts). |

#### Semantics

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0040 | `ACTIVATE` |  | node | ActivateSource | detail (span index for links, row index for DataGrid, otherwise 0) |  |  | The node was triggered (activatable, shortcut, assistive technology, agent). The preferred event for buttons. |
| 0x0041 | `VALUE_CHANGED` |  | node or template instance | property ID |  | new value |  | A behavior (template) or assistive technology changed a value. |
| 0x0042 | `A11Y_ACTION` |  | node | bit index from A11yActions |  | value for set_value |  | Assistive technology or an agent requests an action that the kernel does not perform itself. |
| 0x0043 | `BACK` | BackPhase | window |  |  | f32[0] progress 0..1, f32[1] edge (0 left, 1 right), f32[2..3] touch point |  | Back gesture or back key (Android predictive back, browser back on the web). |
| 0x0044 | `DISMISS` |  | overlay | DismissReason |  |  |  | The overlay was closed; open is false afterwards. |
| 0x0045 | `MENU_ACTIVATED` |  | menu_item |  |  |  |  | Menu entry chosen (native or as an overlay). |
| 0x0046 | `TRAY_EVENT` |  | tray | TrayEventKind |  | f32[0..1] screen position |  | Interaction with the tray icon. |
| 0x0047 | `NOTIFICATION_ACTIVATED` |  | notification ID | action index, or 0xFFFFFFFF for the notification itself |  |  |  | The user reacted to a notification. |
| 0x0048 | `DIALOG_RESULT` |  |  | QueryStatus | request ID | u32[0] chosen button (MESSAGE_BOX) | StringList (paths for FILE_DIALOG) | Result of FILE_DIALOG or MESSAGE_BOX. |

#### Input

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0050 | `TEXT_CHANGED` |  | input |  |  |  | UTF-8 text (new content) | Content changed by the user. |
| 0x0051 | `SELECTION_CHANGED` |  | input or selectable text | start | end |  |  | Selection or caret changed (code points). |
| 0x0052 | `SUBMIT` |  | input |  |  |  |  | Enter in an input (see submit_on_enter). |
| 0x0053 | `COMPOSITION` | CompositionPhase | input |  |  |  | UTF-8 preedit text | IME composition (informational; the kernel renders it itself). |
| 0x0054 | `IME_CARET_RECT` |  | embedded window |  |  | rect in surface coordinates |  | Embedded mode with forwarded input: caret position, so the host can place the IME candidate window. |

#### Scroll and layout

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0058 | `SCROLL` |  | scroll |  |  | f32[0..1] position, f32[2..3] maximum |  | Scroll position changed (mask scroll), at most once per frame. |
| 0x0059 | `VISIBLE_RANGE` |  | scroll (virtual) | first index | last index (inclusive) |  |  | The needed row range including overscan changed. |
| 0x005A | `LAYOUT` |  | node |  |  | rect in window coordinates |  | Layout rectangle changed (mask layout), at most once per frame. |

#### Drag and drop

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0060 | `DRAG_START` |  | source |  |  |  |  | Dragging started (threshold exceeded). |
| 0x0061 | `DRAG_ENTER` |  | target |  |  |  | FormatList | Dragged data enters a matching target. |
| 0x0062 | `DRAG_OVER` |  | target |  |  | f32[0..1] local |  | Movement over the target, at most once per frame. |
| 0x0063 | `DRAG_LEAVE` |  | target |  |  |  |  | Target left. |
| 0x0064 | `DROP` |  | target | DropEffect |  | f32[0..1] local | ClipboardData | Data dropped. |
| 0x0065 | `DRAG_END` |  | source | DragResult |  |  |  | Dragging ended. |

#### Animation

| Type | Name | sub | node | a | b | v | data | Meaning |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0x0068 | `ANIMATION_END` |  | node | property ID | 0 = finished, 1 = cancelled |  |  | The animation of a property has ended. |

<!-- /GENERATED:events -->
