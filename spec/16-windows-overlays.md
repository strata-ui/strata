# 16 Windows and overlays

## 16.1 Window lifecycle

1. `CREATE` with type `window`; set properties (at least `title` and `window_size`).
2. Attach content.
3. `WINDOW_ACTION show`. Only now is the native window created. The core SHOULD only show the window once the first frame is rendered (no white flash).
4. When the user closes the window: `WINDOW_CLOSE_REQUESTED`. Without `prevent_close` the core then closes it itself and sends `WINDOW_CLOSED`; with `prevent_close` the app decides (`WINDOW_ACTION close` or nothing).
5. A closed window continues to exist as a node and can be shown again until the app deletes it with `DESTROY`.

The app exits on its own; the core never ends the process. Bindings SHOULD offer a convenience function "exit when the last window is closed"; on macOS it is common to keep the app running without windows.

## 16.2 Size, position, displays

- `window_size` is the size of the content area in logical px. With `titlebar native` the title bar is outside of it, with `extended` and `hidden` inside.
- **Desktop coordinates** are the coordinates in which `MonitorList` describes the displays (logical px, origin at the top left of the primary display). With displays of different scale factors, the core reports values the way the platform reports them to its windows; `window_position` is always in this system.
- Wayland does not allow positioning; `window_position` and `WINDOW_MOVED` do not exist there (feature bit 1).
- When a window moves to a display with a different scale factor, the core reports `WINDOW_RESIZED` with the new scale factor and rasterizes text and SVGs again.
- Saving and restoring window geometry: the query `window_geometry` returns an opaque blob (position, size, state, display), `WINDOW_RESTORE_GEOMETRY` restores it ([06](06-commands.md)).

## 16.3 Title bar

| `titlebar` | Meaning |
| --- | --- |
| `native` | System title bar. The core colors it to match `window_theme` (Windows: dark title bar; macOS: appearance). On Android and iOS the core automatically keeps the content out of the system bars (safe area insets). |
| `extended` | Content extends to the top edge. The window buttons stay native or are drawn by the core in platform style. On Android and iOS: content extends below the system bars, and the app handles the insets itself. |
| `hidden` | No title bar. With `caption_buttons system` the core still draws window buttons; with `custom` none at all. Resize borders remain (8 px inside, unless the system has its own). |

**Implementation per platform for `extended`:**

| Platform | Implementation |
| --- | --- |
| Windows 11 | Extending the window frame into the client area; DWM draws the buttons at the height `titlebar_height` (default 32, 48 recommended with a search field or tabs). Hit test through window roles (16.4), which provides Snap Layouts, Aero Snap, double click and the system menu. |
| Windows 10 | like Windows 11, without Snap Layouts and without Mica; buttons in Windows 10 style |
| macOS | `fullSizeContentView` with a transparent title bar; real traffic light buttons, vertically centered by the core in `titlebar_height` |
| Linux, GNOME | client-side decorations; the core draws buttons in the style of the active style (libadwaita-like) and follows the button layout from the system settings (left or right) |
| Linux, KDE | the core requests client-side decorations (`xdg-decoration`); if the compositor enforces server-side decorations, the mode falls back to `native` and the core reports `UNSUPPORTED_ON_PLATFORM` |
| Web (PWA) | Window Controls Overlay, if installed; otherwise no effect |
| Android, iOS | edge-to-edge, see above |

**Insets.** In the modes `extended` and `hidden` the core reports through `WINDOW_INSETS_CHANGED` the title bar height, the widths occupied on the left and right, and the rectangle of the system buttons. Apps lay out their title bar with these values. They change in full screen (the title bar disappears), on scale changes, with the writing direction (the buttons switch sides) and with system settings (button layout on Linux).

## 16.4 Window roles

Nodes in the title bar declare their meaning with `window_role`. The core uses it to answer the native hit test:

| Role | Windows | macOS | Linux |
| --- | --- | --- | --- |
| `drag` | `HTCAPTION`: dragging, snapping, double click maximizes, right click opens the system menu | drag area; double click according to the system setting (zoom or minimize) | `xdg_toplevel.move`, double click according to the desktop setting, right click `show_window_menu` |
| `no_drag` | client area inside a `drag` area (search field, tabs, buttons) | same | same |
| `caption_minimize` | `HTMINBUTTON` | (not needed, the traffic lights are native) | minimize |
| `caption_maximize` | `HTMAXBUTTON`: hover shows Snap Layouts | zoom | maximize |
| `caption_close` | `HTCLOSE` | close | close |
| `caption_menu` | system menu (`HTSYSMENU`) | no effect | window menu |

Without a role a node counts as `no_drag`, unless it lies in a `drag` area and has no interaction of its own (`pointer_events auto` without `activatable`, `focusable`, `draggable` and without event bits): then it inherits `drag`. This keeps title texts and icons draggable.

## 16.5 Overlays

Overlays are menus, tooltips, popovers, dialogs, toasts and sheets. They are root nodes of type `overlay`, belong to a window through `owner_window` and are shown with `open`.

### Default behavior per kind

| `overlay_kind` | Role | Modal | Focus on open | `dismiss` | Placement |
| --- | --- | --- | --- | --- | --- |
| `popover` | `group` | no | first focusable element | outside, Escape | at the anchor |
| `menu` | `menu` | no | first item; arrow key group | outside, Escape, window change | at the anchor or cursor |
| `tooltip` | `tooltip` | no | none; not focusable, no pointer events | Escape, scrolling | at the anchor |
| `dialog` | `dialog` | yes | first element; focus scope `contain` | Escape | centered in the window |
| `toast` | `status`, live region `polite` | no | none | none (the app closes it) | bottom center of the window |
| `sheet` | `dialog` | yes | first element | Escape | at the top window edge (desktop) or the bottom (mobile) |

Properties that are set override these defaults. **Tooltips with an anchor** are opened and closed by the core itself: after `hover_delay.x` ms of hover or keyboard focus on the anchor; closing after `hover_delay.y` ms without hover or on focus loss.

### Placement

1. Determine the anchor rectangle: `anchor` (border box after transform) or `anchor_rect`; with `placement cursor` the pointer position.
2. Compute the position from `placement` and `placement_offset`.
3. With `flip`: if the overlay does not fit into the available area, try the opposite side; then shift it into the area along the cross axis.
4. If it fits neither way, shrink it to the available area. Content that then does not fit is clipped; apps put a `scroll` into the overlay for this.

### Hybrid presentation (D-006)

With `overlay_surface auto`:

1. The available area is initially the content area of the owner window. If the overlay fits completely after step 3, it is drawn as a **layer in the window**.
2. Otherwise, if the platform supports overlay windows (feature bit 2), it is shown as a **separate OS window**, with the work area of the display as the available area. Implementation: Windows popup window with shadow, macOS child panel without activation, Wayland `xdg_popup`, X11 override-redirect window.
3. Otherwise as a layer in the window, shrunk.

Dialogs and sheets always stay inside the window unless `overlay_surface os_window` is set. For layout and for the app the presentation makes no difference; coordinates in events are always relative to the overlay.

### Stacking, closing, animation

- Overlays are above the window content and stacked among each other in opening order. An overlay whose anchor lies in another overlay (submenu) closes together with that one.
- On a close reason from `dismiss`, the core sets `open` to false and sends `DISMISS`.
- If `open` becomes false while transitions on `opacity`, `scale` or `translate` of the overlay are set, the overlay stays visible until these transitions end (exit animation), but no longer accepts input.
- Modal overlays show `scrim_color` behind them and block input and shortcuts in the owner window.

## 16.6 Multiple windows

- Windows are independent. `modal_for` makes a window modal for another one (input there is blocked, and the system shows it as belonging to it).
- `window_kind utility` creates tool windows (narrower title bar, not in the taskbar), `dialog` dialog windows, `splash` borderless startup windows without a taskbar entry.
- On platforms without multiple windows (Android, iOS, web in a tab), every further window is shown as a full-screen overlay in the first window (feature bit 0 not set).
