# 22 Styles and themes

A **style** determines the appearance of all widgets: tokens, templates, icons and fonts. A **theme mode** is a variant of a style (light, dark, high contrast). The core itself has no appearance; without a style there are only primitives with default values.

## 22.1 Style packages

A style is a directory or a ZIP file with this layout:

```
strata-standard/
  style.kdl          metadata, modes, tokens
  widgets.kdl        manifest: all templates with parameters, IDs, slots, events
  templates/*.kdl    template files
  icons/*.svg        icon set (single color, 24 × 24, stroke width 1.5)
  fonts/*            bundled fonts (optional)
  LICENSE
```

It is registered as a resource of kind `style` and activated through `app_style`. Without a style set, the core uses the bundled standard style.

`style.kdl`:

```kdl
strata-style version=1

style "strata-standard" {
    name "Strata Standard"
    version "1.0.0"
    license "MIT OR Apache-2.0"
    extends ""                       // optional: another style as the base
    modes "light" "dark" "high_contrast_light" "high_contrast_dark"
    system-mapping light="light" dark="dark" more_contrast_light="high_contrast_light" more_contrast_dark="high_contrast_dark"
    accent-from-system #false
}

tokens {
    color "bg/canvas" light="#F7F7F8" dark="#111113" high_contrast_light="#FFFFFF" high_contrast_dark="#000000"
    length "spacing/sm" "8px"
    length "radius/md" "8px"
    typography "type/body" family="Inter, system-ui" size=14 line_height="20px" weight=400 letter_spacing=0
    shadow "shadow/sm" "0 1 3 0 token(shadow/color)"
    duration "duration/normal" 150
    easing "easing/standard" "standard"
}
```

A style with `extends` inherits all tokens and templates of its base and overrides only what it defines itself. This way brand variants take only a few lines.

## 22.2 Mode selection

1. If `style_mode` is set on the window, that mode applies to the window and its overlays.
2. Otherwise `app_style_mode` on the app node applies.
3. With `auto`, the core chooses the mode through `system-mapping` from `color_scheme` and `contrast` of the system settings.
4. If a mode is missing in the style, the closest one applies (high contrast light → light, high contrast dark → dark).

A mode change resolves all token references again. It is applied without animation unless the app sets transitions on the affected properties of the instances on the app node.

## 22.3 System accent

With `accent-from-system #true` the core derives the accent tokens from the system accent color:

| Token | Derivation |
| --- | --- |
| `accent/default` | system accent, darkened or lightened in OKLCH so that `text/on-accent` has at least 4.5:1 contrast |
| `accent/hover`, `accent/pressed` | `accent/default` with lightness −8 % or −16 % (OKLCH L) |
| `accent/subtle` | 12 % `accent/default` over `bg/surface` |
| `accent/text` | `accent/default` with adjusted lightness for 4.5:1 on `bg/surface` |
| `focus/ring` | `accent/default` |

## 22.4 Token categories and names

| Category | Naming scheme | Type |
| --- | --- | --- |
| Colors | `bg/*`, `border/*`, `text/*`, `accent/*`, `focus/*`, `success/*`, `warning/*`, `danger/*`, `shadow/color` | color, per mode |
| Spacing | `spacing/2xs` to `spacing/2xl` | length |
| Radii | `radius/sm`, `radius/md`, `radius/lg`, `radius/full` | length |
| Typography | `type/display`, `type/title`, `type/heading`, `type/body`, `type/body-strong`, `type/label`, `type/caption`, `type/code` | family, size, line height, weight, letter spacing |
| Shadows | `shadow/sm`, `shadow/md`, `shadow/lg` | ShadowList |
| Motion | `duration/fast`, `duration/normal`, `duration/slow`, `easing/standard`, `easing/emphasized` | number, easing |
| Materials | `bg/canvas-on-material`, `bg/surface-on-material` | color with alpha |

Every official style MUST define all tokens of this table so that templates stay interchangeable between styles.

## 22.5 Standard style "Strata Standard"

Neutral, modern, with indigo as the only accent color. It is based on the Figma file "Strata Standard Style"; deviations from it are marked below and SHOULD be carried over into Figma.

### Colors

| Token | Light | Dark |
| --- | --- | --- |
| `bg/canvas` | `#F7F7F8` | `#111113` |
| `bg/surface` | `#FFFFFF` | `#18181B` |
| `bg/raised` | `#FFFFFF` | `#1F1F23` |
| `bg/subtle` | `#EFEFF1` | `#2A2A2F` |
| `bg/hover` | `#EFEFF1` | `#2A2A2F` |
| `bg/pressed` | `#E2E2E6` | `#3F3F46` |
| `bg/canvas-on-material` | `#F7F7F88C` | `#1111138C` |
| `bg/surface-on-material` | `#FFFFFFB3` | `#18181BB3` |
| `border/default` | `#E2E2E6` | `#3F3F46` |
| `border/strong` | `#CDCDD3` | `#52525B` |
| `text/primary` | `#18181B` | `#F7F7F8` |
| `text/secondary` | `#52525B` | `#A1A1AA` |
| `text/disabled` | `#A1A1AA` | `#52525B` |
| `text/on-accent` | `#FFFFFF` | `#FFFFFF` |
| `accent/default` | `#5048E5` | `#5048E5` ¹ |
| `accent/hover` | `#4338CA` | `#4338CA` ¹ |
| `accent/pressed` | `#3730A3` | `#3730A3` ¹ |
| `accent/subtle` | `#EEF0FF` | `#25235E` |
| `accent/text` | `#4338CA` | `#A5ABFC` |
| `focus/ring` | `#6366F1` | `#8189F8` |
| `success/fg` | `#15803D` ² | `#4ADE80` |
| `success/bg` | `#F0FDF4` | `#0B2A17` |
| `warning/fg` | `#B45309` ² | `#FBBF24` |
| `warning/bg` | `#FFFBEB` | `#3A2106` |
| `danger/fg` | `#B91C1C` ² | `#F87171` |
| `danger/bg` | `#FEF2F2` | `#3B0D0D` |
| `danger/solid` | `#DC2626` ³ | `#DC2626` ³ |
| `shadow/color` | `#12121A1A` | `#00000073` |

¹ Deviation from Figma: in dark mode, white text on `#6366F1` only had 4.47:1 contrast. With `#5048E5` it is 6.18:1.
² Deviation from Figma: status colors as text on their background only reached 3.1:1 (green, yellow) or 4.4:1 (red). The darker values reach 4.8:1 to 5.9:1.
³ New: filled danger buttons use `danger/solid` (white on it: 4.83:1). In Figma the danger button in dark mode used `#F87171`, on which white text only reaches 2.77:1.

### Spacing, radii, motion

| Token | Value | Token | Value |
| --- | --- | --- | --- |
| `spacing/2xs` | 2 px | `radius/sm` | 4 px |
| `spacing/xs` | 4 px | `radius/md` | 8 px |
| `spacing/sm` | 8 px | `radius/lg` | 12 px |
| `spacing/md` | 12 px | `radius/full` | 999 px |
| `spacing/lg` | 16 px | `duration/fast` | 100 ms |
| `spacing/xl` | 24 px | `duration/normal` | 150 ms |
| `spacing/2xl` | 32 px | `duration/slow` | 250 ms |

### Typography

Font: Inter (OFL, included in the style package), fallback `system-ui`. Code: `monospace`.

| Token | Size | Line height | Weight | Letter spacing |
| --- | --- | --- | --- | --- |
| `type/display` | 32 | 40 | 600 | −0.5 |
| `type/title` | 20 | 28 | 600 | −0.2 |
| `type/heading` | 16 | 24 | 600 | 0 |
| `type/body` | 14 | 20 | 400 | 0 |
| `type/body-strong` | 14 | 20 | 500 | 0 |
| `type/label` | 13 | 16 | 500 | 0 |
| `type/caption` | 12 | 16 | 400 | 0 |
| `type/code` | 13 | 20 | 400 | 0 |

### Shadows

| Token | Offset y | Blur | Color |
| --- | --- | --- | --- |
| `shadow/sm` | 1 | 3 | `shadow/color` |
| `shadow/md` | 4 | 12 | `shadow/color` |
| `shadow/lg` | 12 | 32 | `shadow/color` |

### High contrast (proposal)

| Token | High contrast light | High contrast dark |
| --- | --- | --- |
| `bg/canvas`, `bg/surface`, `bg/raised` | `#FFFFFF` | `#000000` |
| `bg/subtle`, `bg/hover` | `#F0F0F0` | `#1A1A1A` |
| `border/default`, `border/strong` | `#000000` | `#FFFFFF` |
| `text/primary` | `#000000` | `#FFFFFF` |
| `text/secondary` | `#1A1A1A` | `#E6E6E6` |
| `accent/default` | `#0037A3` | `#75A7FF` |
| `text/on-accent` | `#FFFFFF` | `#000000` |
| `focus/ring` | `#0050FF` | `#FFD400` |

In high contrast, borders are always at least 1 px wide, even where the normal mode has no border; templates set `when` conditions on the mode for this (`mode == "high_contrast_light"`). The Windows high contrast colors (system colors) are to be provided through the system settings after 1.0 (proposal).

## 22.6 Official styles

| Style | Purpose | License note |
| --- | --- | --- |
| **Strata Standard** | the face of Strata, platform neutral | Inter (OFL) included |
| **Fusion** | blends in next to Qt widgets in Fusion style; basis for embedding in Qt apps ([19](19-embedding.md)) | only a recreation of the look, no Qt components |
| **Fluent 2** | Windows look | Segoe UI is **not** bundled, only used when installed; otherwise falls back to `system-ui` |
| **Material 3** | Android and Material look | Roboto (Apache-2.0) may be included |

In addition there is the meta style **System** (`app_style` = resource with `system` in the header), which chooses one of the styles above per platform: Windows Fluent 2, Android Material 3, all others Strata Standard. Accent color and mode follow the system.

Further styles (e.g. Cupertino-like, libadwaita, Breeze) can be created by the community. For Apple platforms: SF Pro must not be bundled; a Cupertino-like style uses `system-ui`, which resolves to SF Pro on Apple systems.

Note on recreations: design languages such as Material and Fluent are publicly documented. Brand names, logos and fonts and icons that are not openly licensed MUST NOT be included in official styles. A legal review is planned before publication.

## 22.7 Icons

Every official style ships an icon set with at least these names: `check`, `chevron-down`, `chevron-up`, `chevron-left`, `chevron-right`, `close`, `menu`, `more-horizontal`, `more-vertical`, `search`, `plus`, `minus`, `settings`, `info`, `warning`, `error`, `success`, `copy`, `folder`, `file`, `external-link`, `arrow-left`, `arrow-right`, `window-minimize`, `window-maximize`, `window-restore`, `window-close`. Templates reference icons with `icon(name)`; bindings offer the names as constants.
