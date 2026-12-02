# 17 Platform integration

Principle: the app describes **intents** (material, window role, service). The core implements them with the native API. A defined fallback replaces what a platform cannot do; the app learns about it through `CAPABILITIES` and diagnostics with `UNSUPPORTED_ON_PLATFORM`.

## 17.1 System values

The core reads system values at startup and on every change and reports them with `SYSTEM_SETTINGS`:

| Value | Windows | macOS | Linux | Android | Web |
| --- | --- | --- | --- | --- | --- |
| Light/dark | registry, `UISettings` | `NSAppearance` | XDG portal `color-scheme` | `Configuration.uiMode` | `prefers-color-scheme` |
| Accent color | `UISettings` | `controlAccentColor` | XDG portal `accent-color` | dynamic colors (Android 12 and later) | not available (default) |
| Contrast | high contrast mode | "Increase contrast" | XDG portal `contrast` | high contrast text | `prefers-contrast` |
| Reduce motion | "Animation effects" off | "Reduce motion" | GNOME `enable-animations` | "Remove animations" | `prefers-reduced-motion` |
| Reduce transparency | "Transparency effects" off | "Reduce transparency" | not available | not available | `prefers-reduced-transparency` |
| Text scaling | "Text size" | (not system wide) | text scaling factor | font size (non-linear) | browser zoom |
| Double click time, caret blink | system | system | desktop settings | system | defaults |

With `follow_system_settings` on the app node, the core itself reacts to "reduce motion" ([15](15-animation.md)) and "reduce transparency" ([14](14-rendering.md)). Light/dark, accent color and contrast are **not** applied by the core itself; that is the job of the style ([22](22-styles-themes.md)), which receives the values from `SYSTEM_SETTINGS`. The core applies text scaling to all `font_size` values when `follow_system_settings` is set.

## 17.2 System materials (`backdrop`)

| `backdrop` | Windows 11 (build 22621 and later) | macOS | Linux (Wayland) | Android | Web |
| --- | --- | --- | --- | --- | --- |
| `mica` | `DWMSBT_MAINWINDOW` | `NSVisualEffectView`, material `windowBackground` | blur through `ext-background-effect-v1`, tinted with the style's `bg/canvas` | fallback | fallback |
| `mica_alt` | `DWMSBT_TABBEDWINDOW` | material `headerView` | like `mica`, tinted more strongly | fallback | fallback |
| `acrylic` | `DWMSBT_TRANSIENTWINDOW` | material `menu` or `popover` | blur | window blur behind dialogs (Android 12 and later) | `backdrop-filter` in DOM mode |
| `sidebar` | Mica Alt | material `sidebar` | blur | fallback | fallback |
| `glass` | fallback `acrylic` | Liquid Glass through `NSGlassEffectView` (macOS 26 and later), otherwise `popover` | fallback blur | fallback | fallback |

**Fallback:** an opaque surface in the color the style defines for `bg/canvas`. The same applies with "reduce transparency", on Windows 10, and on older macOS versions for `glass`.

**Rule for apps:** For a system material to become visible, the surfaces above it MUST be transparent. Styles define their own tokens for this (`bg/canvas-on-material`).

On overlays shown as OS windows, the core automatically sets the material matching the kind (menus and tooltips: `acrylic`), if the style provides for it.

## 17.3 Window details

| Feature | Windows | macOS | Linux | Android |
| --- | --- | --- | --- | --- |
| dark system parts | `DWMWA_USE_IMMERSIVE_DARK_MODE` | window appearance | portal or CSD style | system bars light/dark |
| border and caption color | `DWMWA_BORDER_COLOR`, `DWMWA_CAPTION_COLOR` (Windows 11 and later) | not available | CSD style | system bar color |
| corner rounding | `DWMWA_WINDOW_CORNER_PREFERENCE` | system | CSD style | not applicable |
| full screen | exclusive without frame | native full screen with its own Space | `set_fullscreen` | immersive mode |
| window tabs | not available | native window tabbing (can be disabled) | not available | not applicable |

## 17.4 Menus

- **macOS:** The menu bar is global. Without `app_menu_bar` and without the flag `NO_SYSTEM_MENU` the core creates a standard menu: app menu (About, Settings, Services, Hide, Hide Others, Show All, Quit), Edit (Undo, Redo, Cut, Copy, Paste, Select All), Window. The system itself implements items with `system_role`; Edit commands act on the focused `input`. The items About, Settings and Quit produce `MENU_ACTIVATED` on an internal item created by the core when the app does not set its own menu; bindings offer fixed handlers for this.
- **Windows and Linux:** `menu_bar` on the window. The core shows the menu bar in the window, natively where available (Windows `HMENU` only with `titlebar native`), otherwise as a bar drawn by the style. With `extended`, apps put the menu bar into their title bar themselves (template `MenuBar`).
- **Context menus:** native when `native_context_menus` is set and the platform offers it (macOS, Windows, Linux with a portal); otherwise as an overlay of type `menu`.
- KDE with a global menu: `app_menu_bar` is additionally exported through dbusmenu.

## 17.5 Services

| Service | Command/property | Windows | macOS | Linux | Android | Web |
| --- | --- | --- | --- | --- | --- | --- |
| Notifications | `NOTIFY` | toast (AppUserModelID from `app_id`) | `UNUserNotificationCenter` | XDG portal or `org.freedesktop.Notifications` | `NotificationManager` | Notifications API (permission) |
| Tray | node `tray` | notification area | menu bar icon (`NSStatusItem`) | StatusNotifierItem | not available | not available |
| Taskbar progress | `TASKBAR_PROGRESS` | `ITaskbarList3` | dock tile with bar | `com.canonical.Unity.LauncherEntry` | not available | not available |
| Badge | `app_badge_count`, `app_badge_text` | taskbar overlay icon | dock badge | launcher API | notification badge | Badging API |
| Jump list / dock menu | `app_dock_menu`, `app_recent_documents` | Jump List | dock menu, "Recent Items" | desktop actions (static, at packaging time) | app shortcuts | not available |
| File dialogs | `FILE_DIALOG` | `IFileDialog` | `NSOpenPanel`, `NSSavePanel` | XDG portal FileChooser | Storage Access Framework | `<input type=file>` or File System Access API |
| Message boxes | `MESSAGE_BOX` | `TaskDialog` | `NSAlert` | XDG portal or own dialog | `AlertDialog` | own dialog |
| Open URI | `OPEN_URI` | `ShellExecute` | `NSWorkspace` | XDG portal OpenURI | intent | `window.open` |
| Reveal in file manager | `REVEAL_IN_FILE_MANAGER` | Explorer with selection | Finder with selection | portal or `xdg-open` of the folder | not available | not available |
| Haptics | `HAPTIC`, `haptic` | not available | trackpad (Force Touch) | not available | `HapticFeedbackConstants` | Vibration API |
| Clipboard | `CLIPBOARD_WRITE`, query `clipboard_read` | yes | yes | yes (Wayland only with focus) | yes | asynchronous, user gesture required |

File associations, deep links and autostart are a matter of packaging, not of the core. The core does, however, report opened files and URLs uniformly through `OPEN_URLS`, even when the app is already running (single instance forwarding is up to the binding or the app).

## 17.6 Mobile specifics

- **Android:** From target API 36 on, edge-to-edge is mandatory. The core translates system bars, display cutout and keyboard into insets. The back gesture arrives as `BACK` with phases and progress (predictive back); the next item defines who handles it. Lifecycle through `APP_LIFECYCLE`. Dynamic colors appear in `SYSTEM_SETTINGS` as the accent color.
- **Back handling:** If the app sets the bit `keys` in `events` on the window, it claims back for itself; the core sends `BACK` and performs no system action unless the app reacts with `WINDOW_ACTION close` or `hide`. Without the bit, back finishes the activity as usual.
- **iOS:** after 1.0 (proposal). This chapter then applies accordingly with UIKit.

## 17.7 Sources

- [DWM_SYSTEMBACKDROP_TYPE (Microsoft)](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type)
- [Build an AppKit app with the new design, WWDC25 (Apple)](https://developer.apple.com/videos/play/wwdc2025/310/)
- [ext-background-effect-v1 (Wayland protocols)](https://wayland.app/protocols/ext-background-effect-v1)
- [GNOME adopts ext-background-effect-v1 (Phoronix)](https://phoronix.com/news/GNOME-Mutter-Background-Blur)
- [Android 16: behavior changes (Google)](https://developer.android.com/about/versions/16/behavior-changes-16)
