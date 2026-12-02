# 04 Value encoding

This chapter defines how values are encoded in the 16-byte field `v` and in the data area. All structures are little endian and 4-byte aligned. Field sizes are exact; there are no implicit padding bytes other than the ones listed.

## 4.1 Fixed-size values (command `SET`)

| Type | Encoding in `v` | Rules |
| --- | --- | --- |
| `f32` | `f32[0]` | NaN and ±inf only where the property allows them (default `NaN` or `inf`), otherwise `INVALID_VALUE` |
| `i32` | `i32[0]` | |
| `u32` | `u32[0]` | |
| `bool` | `u32[0]` | only 0 or 1 |
| `enum:X` | `u32[0]` | value of enum X ([07](07-properties.md)); unknown values: `INVALID_VALUE` |
| `flags:X` | `u32[0]` | bit mask; unknown bits are ignored and reported with `VALIDATE` |
| `color` | `f32[0..3]` = R, G, B, A | sRGB (gamma-encoded), **not** premultiplied, range 0..1; values outside are clamped |
| `length` | `f32[0]` value, `u32[1]` unit | see 4.2 |
| `vec2` | `f32[0..1]` | |
| `vec4` | `f32[0..3]` | order per property (e.g. top, right, bottom, left) |
| `rect` | `f32[0..3]` = x, y, width, height | |
| `resource` | `u32[0]` | resource ID, 0 = none |
| `node` | `u32[0]` | node ID, 0 = none |
| `gridline` | `i32[0]` start line, `i32[1]` end line, `u32[2]` span | 0 = auto; negative lines count from the end; a span > 0 takes precedence over the end line |

Properties of type `string` or `data:*` MUST be set with `SET_DATA`. `SET` on such a property (and vice versa) produces `INVALID_VALUE`.

Properties whose default is `system` (e.g. `selection_color`) take the system value. `RESET` restores it.

## 4.2 Lengths and units

| Unit | Value | Meaning |
| --- | --- | --- |
| `px` (0) | number | logical pixels |
| `percent` (1) | number (50 = 50 %) | reference as in CSS: widths and horizontal and vertical padding/margin refer to the width of the containing block, heights to its height |
| `auto` (2) | ignored | automatic |
| `fr` (3) | number | share of the free space, only in grid tracks |
| `min_content` (4) | ignored | smallest content size, only sizes and grid tracks |
| `max_content` (5) | ignored | largest content size |
| `none` (6) | ignored | no limit (only `max_width`, `max_height`) |
| `em` (7) | number | multiple of the node's effective `font_size` |

A unit that is not allowed for the property produces `INVALID_VALUE`.

## 4.3 Colors

- Colors in commands are sRGB, gamma-encoded, with straight alpha (D-007).
- The core may compute internally however it likes, but MUST render blending, gradients and transparency so that the result equals interpolation in gamma-encoded sRGB space (D-015, as in Figma and CSS).
- Bindings SHOULD offer helpers for `#RRGGBB`, `#RRGGBBAA` and 0..255 values.
- Extension (after 1.0, proposal): property `color_space` on the window and a color type with Display P3 values.

## 4.4 Sub-formats in the data area

The following structures are referenced through a DataRef. A `DataRef` inside a structure consists of `u32 offset, u32 length` (8 bytes), with offsets relative to the data area.

### StringList

```
u32 count
repeated count times:
  u32 byte_length
  u8  utf8[byte_length]
  padding to the next 4-byte boundary
```

Used for `font_family`, `app_recent_documents`, path lists and button labels.

### PaintList (`background`)

```
u32 count
repeated count times (entries of variable size):
  u32 kind        0 = solid, 1 = linear, 2 = radial, 3 = conic, 4 = image
  u32 size        size of this entry in bytes including this 12-byte header
  f32 opacity     opacity of the fill 0..1
  ... body depending on kind
```

| kind | Body |
| --- | --- |
| 0 solid | `f32 rgba[4]` |
| 1 linear | `f32 angle_deg`, `u32 stop_count`, `Stop[stop_count]`. Angle as in CSS: 0 = to the top, 90 = to the right |
| 2 radial | `f32 center_x, center_y` (fraction of the box), `f32 radius_x, radius_y` (fraction of the box), `u32 stop_count`, `Stop[]` |
| 3 conic | `f32 center_x, center_y`, `f32 start_angle_deg`, `u32 stop_count`, `Stop[]` |
| 4 image | `u32 resource`, `u32 object_fit` (ObjectFit), `f32 position_x, position_y`, `u32 repeat` (0 = no, 1 = yes) |

`Stop` = `f32 position` (0..1), `f32 rgba[4]` (20 bytes). Stops MUST be sorted by position. Fills are painted in list order from bottom to top above `background_color`.

### ShadowList (`box_shadow`)

```
u32 count
repeated (40 bytes):
  f32 offset_x, offset_y
  f32 blur            blur radius in px (standard deviation = blur / 2)
  f32 spread          spread in px
  f32 rgba[4]
  u32 inset           0 = outer, 1 = inner
  u32 reserved        0
```

As in CSS, the first shadow of the list is on top.

### TrackList (grid tracks)

```
u32 count
repeated (20 bytes):
  u32 kind     0 = single track, 1 = minmax, 2 = fit_content,
               3 = repeat(auto-fill, minmax), 4 = repeat(auto-fit, minmax)
  f32 value1
  u32 unit1    Unit
  f32 value2   (minmax: maximum; fit_content: limit; otherwise 0)
  u32 unit2
```

A `repeat` with a fixed count is expanded by the bindings. At most one entry of kind 3 or 4 MAY appear per list.

### KeyChordList (`shortcut`, `item_shortcut`)

```
u32 count
repeated (8 bytes):
  u32 key        logical key (see 4.5)
  u32 modifiers  Modifiers flags
```

Every entry is an independent alternative. Key sequences (e.g. two shortcuts in a row) are not part of version 1. The modifier `primary` means Ctrl on Windows, Linux, Android and web, and Cmd on macOS and iOS. Bindings SHOULD use `primary` instead of `ctrl` or `meta` for platform-typical shortcuts.

### FontFeatures

```
u32 count
repeated (8 bytes):
  u8  tag[4]     OpenType feature tag, e.g. "tnum"
  u32 value      0 = off, 1 = on, >1 = alternate
```

### DashArray (`stroke_dash`)

```
u32 count
f32 offset
f32 lengths[count]   alternating dash and gap in view_box space
```

### RichText (`rich_text`)

```
u32 text_offset, text_length     DataRef to the complete UTF-8 text
u32 span_count
repeated span_count times:
  u32 start          code point index, inclusive
  u32 end            code point index, exclusive
  u32 prop_count
  u32 reserved
  repeated prop_count times (20 bytes):
    u16 prop_id
    u16 kind         0 = fixed-size value, 1 = DataRef
    u8  value[16]    value as with SET; for kind 1: u32 offset, u32 length, 0, 0
```

Allowed are the inheritable properties of the Text group plus `span_link` and `span_background`. Spans MAY overlap; spans listed later take precedence.

### ClipboardData (`CLIPBOARD_WRITE`, `drag_data`, `DROP`)

```
u32 count
repeated (20 bytes):
  u32 format       ClipboardFormat
  u32 mime_offset, mime_length   only for custom (MIME type, UTF-8)
  u32 data_offset, data_length   content
```

Content per format: `text`, `html`, `rtf` as UTF-8; `png` as PNG bytes; `file_list` and `uri_list` as StringList.

### FormatList (`drop_target`, `DRAG_ENTER`, query `clipboard_formats`)

```
u32 count
repeated (12 bytes):
  u32 format
  u32 mime_offset, mime_length
```

### SurfaceHandle (`host_surface`)

```
u32 kind        SurfaceKind
u32 input_mode  0 = forwarded (HOST_* commands), 1 = direct (the core reads the surface's input itself)
u64 handle0     HWND, NSView*, UIView*, X11 Window, wl_display*, ANativeWindow*
u64 handle1     only wayland_surface: wl_surface*; otherwise 0
```

With `web_canvas_id`, `handle0` holds a DataRef (u32 offset, u32 length) to the element ID as UTF-8.

### BulkEntries (`SET_BULK`)

```
repeated a times (20 bytes):
  u32 node
  u8  value[16]
```

### TransitionSpec (`SET_TRANSITION`)

```
f32 duration_ms
f32 delay_ms
u32 easing          Easing
u32 flags           AnimationFlags
f32 params[4]       easing parameters (see spec/15)
```
32 bytes.

### AnimationSpec (`ANIMATE`)

```
u8  target[16]      target value as with SET
f32 duration_ms
f32 delay_ms
u32 easing
u32 flags
f32 params[4]
f32 iterations      1 = once; inf = endless
u32 reserved
```
56 bytes.

### Keyframes (resource `keyframes`)

```
u32 value_type     0 f32, 1 vec2, 2 vec4, 3 color, 4 length
u32 count
repeated (48 bytes):
  f32 offset       0..1, ascending
  u32 easing       easing towards the next keyframe
  f32 params[4]
  u8  value[16]
  u32 reserved[2]
```

### PixelWrite (`RESOURCE_WRITE`)

```
u32 image_width, image_height   total size; if it changes, the image is recreated
u32 x, y, width, height         written sub-rectangle
u32 stride                      bytes per row in the following pixel data
u32 reserved
u8  pixels[stride * height]
```

### NotificationSpec (`NOTIFY`)

```
DataRef title
DataRef body
u32     icon           resource or 0
u32     flags          bit 0 = silent, bit 1 = stays until the user reacts
DataRef actions        StringList with action labels (at most 3)
DataRef tag            grouping key or empty
```

### FileDialogSpec (`FILE_DIALOG`)

```
DataRef title
DataRef start_directory
DataRef default_name     only save_file
DataRef filters          FilterList
```

FilterList: `u32 count`, then per entry `DataRef name` and `DataRef patterns` (StringList with patterns such as `*.esp`).

### MessageBoxSpec (`MESSAGE_BOX`)

```
DataRef title
DataRef message
DataRef detail
DataRef buttons          StringList; empty = one OK button in the system language
u32     default_button   index
u32     cancel_button    index (Escape)
```

### ImeState (`HOST_IME`)

```
DataRef preedit
u32     cursor_start     code point in the preedit text
u32     cursor_end
```

### Insets (`WINDOW_INSETS_CHANGED`)

```
f32 titlebar_height
f32 titlebar_inset_left       space taken on the left (macOS traffic lights)
f32 titlebar_inset_right      space taken on the right (Windows buttons)
f32 safe_top, safe_right, safe_bottom, safe_left
f32 keyboard_bottom           height of the on-screen keyboard
f32 caption_rect[4]           rectangle of the system buttons in window coordinates (0 if none)
```
48 bytes.

### SystemSettings

```
u32     color_scheme          ColorScheme
f32     accent_rgba[4]
f32     highlight_rgba[4]     selection color
u32     contrast              Contrast
u32     reduce_motion         0/1
u32     reduce_transparency   0/1
f32     text_scale            1.0 = default
u32     caret_blink_ms        0 = no blinking
u32     double_click_ms
f32     double_click_distance
u32     overlay_scrollbars    0/1
DataRef locale                BCP 47
DataRef ui_font_family
f32     ui_font_size
u32     reserved[3]
```

### Capabilities

```
u32     platform              Platform
u32     os_major, os_minor, os_build
u32     renderer              Renderer (actually used)
u32     features_lo           bits 0..31 of the feature table
u32     features_hi           bits 32..63
u32     backdrop_mask         bit n = Backdrop value n available
u32     max_texture_size
DataRef gpu_name
DataRef kernel_version
u32     reserved[4]
```

Feature bits:

| Bit | Capability | Bit | Capability |
| --- | --- | --- | --- |
| 0 | multiple windows | 16 | agent endpoint |
| 1 | window position can be set | 17 | haptics |
| 2 | overlays as OS windows | 18 | predictive back |
| 3 | native menu bar in the window | 19 | title bar insets |
| 4 | global menu bar | 20 | extended title bar |
| 5 | native context menus | 21 | Snap Layouts with custom buttons |
| 6 | tray | 22 | pen data |
| 7 | notifications | 23 | pinch and rotate gestures |
| 8 | taskbar progress | 24 | custom shaders |
| 9 | app badge | 25 | in-app blur |
| 10 | jump list / dock menu | 26 | fullscreen |
| 11 | native file dialogs | 27 | always on top |
| 12 | clipboard only asynchronous with a user gesture (web) | 28 | transparent windows |
| 13 | drag and drop with the system | 29 | "reduce transparency" setting |
| 14 | IME | 30 | dynamic system colors |
| 15 | assistive technology | 31 | high contrast mode |

Bits 32 to 63 are reserved.

### MonitorList

```
u32 count
repeated:
  u32     id
  f32     bounds[4]        x, y, width, height in desktop coordinates
  f32     work_area[4]     without taskbar, dock, panels
  f32     scale
  f32     refresh_hz
  u32     primary          0/1
  DataRef name
```

### ParamList (templates)

```
u32     param_count
u32     slot_count
DataRef slot_names        StringList
repeated param_count times (36 bytes):
  u16     prop_id         dynamic property ID (0x8000 to 0xFFFF)
  u16     value_kind      0 f32, 1 i32, 2 u32, 3 bool, 4 color, 5 length, 6 vec2, 7 vec4, 8 string, 9 resource, 10 node, 11 enum, 12 data
  DataRef name
  u8      default[16]
  u32     reserved
```

## 4.5 Key encoding

**Logical key** (`u32`):

- Values below `0x110000` are the Unicode scalar value of the character the key produces **without** modifiers, lowercase for letters (key A = `0x61`).
- Named keys: `0x00110000 + index` in this order:

| Index | Key | Index | Key | Index | Key |
| --- | --- | --- | --- | --- | --- |
| 0 | Enter | 12 | ArrowLeft | 24 | ContextMenu |
| 1 | Tab | 13 | ArrowRight | 25 | Shift |
| 2 | Backspace | 14 | ArrowUp | 26 | Control |
| 3 | Escape | 15 | ArrowDown | 27 | Alt |
| 4 | Delete | 16 | CapsLock | 28 | Meta |
| 5 | Insert | 17 | NumLock | 29 | MediaPlayPause |
| 6 | Home | 18 | ScrollLock | 30 | MediaStop |
| 7 | End | 19 | PrintScreen | 31 | MediaTrackNext |
| 8 | PageUp | 20 | Pause | 32 | MediaTrackPrevious |
| 9 | PageDown | 21 | BrowserBack | 33 | AudioVolumeUp |
| 10 | Space (named, in addition to 0x20) | 22 | BrowserForward | 34 | AudioVolumeDown |
| 11 | Clear | 23 | Help | 35 | AudioVolumeMute |

- F1 to F24: `0x00110100 + (n − 1)`.
- Unknown keys: `0x0011FFFF`; then only the physical code is meaningful.

**Physical code** (`u32`): USB HID usage as `(usage_page << 16) | usage_id`, for keyboards usage page `0x07` (e.g. key A = `0x00070004`). Independent of the keyboard layout; suitable for games and WASD controls.

**Location** (`u32`): 0 = standard, 1 = left, 2 = right, 3 = numpad.
