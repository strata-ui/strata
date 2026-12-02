# 13 Input and focus

## 13.1 Hit test

The core determines the node under a point by testing nodes in reverse paint order. A node is hit when

- it is `visible` and `display` is not `none`,
- the point lies inside its transformed border box, respecting corner radii and `clip_path`, extended by `hit_slop`,
- the point is not clipped away by an ancestor's `overflow clip`,
- the node's `pointer_events` is not `none` or `children_only` and no ancestor has `none`.

Nodes without a background are still hit (the whole border box counts). Anyone who wants click-through areas sets `pointer_events children_only`. Disabled nodes are hit but trigger nothing; they block what lies below them. Modal overlays block the entire owner window outside of themselves.

## 13.2 Pointers

- **Pointer kinds:** mouse, touch, pen. Every simultaneously active pointer has its own pointer ID (the mouse is always 1).
- **Click:** press and release on the same node, with at most 4 px of movement in between (mouse, pen) or 10 px (touch). The click count increases when the next click follows within `double_click_ms` and `double_click_distance` from the system settings.
- **Long press** (touch, pen) for over 500 ms without movement produces `CONTEXT_MENU` with `a = 2` and suppresses the click.
- **Context menu:** right mouse button, the context menu key, Shift+F10, long press.
- **Wheel and touchpad:** `scroll` nodes consume wheel movement on their axis. The innermost scrollable node in the scroll direction that is not yet at its edge receives the whole gesture; once it reaches the edge, the gesture only passes to the outer node with the next gesture (like browsers). Wheel movement that is not consumed produces `WHEEL`.
- **Touch scrolling** with inertia, overscroll per platform (`overscroll auto`: bouncing on Apple platforms, glow or stretch on Android, hard stop on Windows and Linux).
- **Gestures:** two-finger zoom and rotation on touchscreens and touchpads produce `PINCH` and `ROTATE` (bit `gestures`). They are not consumed by `scroll`.
- **Pen:** pressure, tilt and twist as `PEN` directly after the related pointer event. The eraser reports the button `pen_eraser`.

## 13.3 Focus

- Every window has at most one focused node. The active window determines which node receives keyboard input.
- **Focusable** is a node with `focusable` other than `none` that is visible, enabled and attached. `input` defaults to `tab`; all other types default to `none`.
- **Click** focuses the deepest focusable node on the path to the hit node. Clicks on areas without a focusable node leave focus unchanged.
- **Tab order** within a focus scope: ascending by `tab_index`, ties in tree order (depth first, children in order). Nodes with `programmatic` are skipped.
- **Focus scopes** (`focus_scope`):
  - `contain`: Tab and Shift+Tab stay inside the subtree and wrap from the end to the start. For dialogs.
  - `group`: the subtree is a single tab stop. On entering, the most recently focused member gets focus, otherwise the `selected` member, otherwise the first. Arrow keys move focus within the group in layout direction (respecting RTL), Home and End jump to the ends. For toolbars, tab bars, radio groups and lists.
- **Modal overlays** and menus move focus to their first focusable element (or the overlay itself) when opening and return it to the previously focused node when closing.
- **Window activation** restores the most recently focused node (`FocusReason window_activation`).
- **Visible focus:** the state `focus_visible` is active when focus came from the keyboard, assistive technology or `FOCUS` with `b = 1`, and always for `input` nodes. After a click it stays off until a navigation key is pressed again.

## 13.4 Keyboard shortcuts

- Shortcuts are compared by logical key and modifiers; `primary` is resolved for the platform beforehand. Shift only counts when it is part of the shortcut and the key is a letter, a named key or a digit; for punctuation the produced character counts.
- **Non-Latin layouts:** If no shortcut matches the logical key and the shortcut contains a Latin letter, the core additionally compares by the physical code of the US layout. This way primary+C also works with a Russian or Greek keyboard.
- Shortcuts are only active when their node is visible, enabled and in the active window (or in its open overlays). Modal overlays disable shortcuts outside of themselves.
- Access keys in menus (Windows, Linux) come from `&` in `item_label`; Alt alone activates the menu bar.

## 13.5 Drag and drop

**Starting.** A node with `draggable` starts a drag when the primary pointer moves more than 4 px (mouse) or, after holding for 300 ms, more than 10 px (touch). The core sends `DRAG_START`. The preview image is a snapshot of the node at 70 % opacity.

**Payload.** `drag_data` (ClipboardData) is read at the start. For drags inside the app (reordering lists, moving panels) the format `custom` with the MIME type `application/x-strata-node` and the node ID as 4 bytes SHOULD be used.

**Targets.** A node with a non-empty `drop_target` is a drop target when the formats overlap. The core sends `DRAG_ENTER`, `DRAG_OVER`, `DRAG_LEAVE`, sets the state `drag_over` and shows the effect from `drop_effect`. On drop, `DROP` arrives with the data, and the source receives `DRAG_END`.

**With the system.** Data from other apps (files from Explorer or Finder, text, images) and dragging into other apps use the same events where the platform supports it (feature bit 13).

**Auto scrolling.** During a drag, a `scroll` node scrolls when the pointer is within its outer 40 px, faster the closer it is to the edge.

## 13.6 Mouse cursor

The mouse cursor comes from the deepest hit node with `cursor_image` or `cursor` (not `default`) set. Over text inputs it is `text`; over title bar window roles and at window edges the system determines it.
