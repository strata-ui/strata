# 12 Text

## 12.1 Fonts

**Sources.** The core finds fonts in this order: fonts registered with `RESOURCE_CREATE` (in registration order), installed system fonts, the bundled emergency font.

**Generic families** in `font_family`:

| Name | Windows | macOS / iOS | Linux | Android | Web |
| --- | --- | --- | --- | --- | --- |
| `system-ui` | Segoe UI Variable, otherwise Segoe UI | SF Pro (system font) | desktop font from the XDG portal, otherwise Cantarell, Noto Sans, DejaVu Sans | Roboto or the system font | `system-ui` |
| `sans-serif` | Segoe UI | Helvetica Neue | fontconfig `sans-serif` | Roboto | `sans-serif` |
| `serif` | Cambria | New York, otherwise Times | fontconfig `serif` | Noto Serif | `serif` |
| `monospace` | Cascadia Mono, otherwise Consolas | SF Mono, otherwise Menlo | fontconfig `monospace` | Roboto Mono, otherwise Droid Sans Mono | `monospace` |
| `emoji` | Segoe UI Emoji | Apple Color Emoji | Noto Color Emoji | Noto Color Emoji | `emoji` |

**Selection.** Font faces are chosen with the CSS font matching algorithm (weight, style, stretch). Variable fonts MUST be addressed continuously through `font_weight` and `font_stretch`.

**Fallback per character.** If a character is missing, the core searches the further families in the list, then a platform-specific fallback chain for the script of the character. If it is missing everywhere, the core draws a replacement box.

**Emergency font.** The core MUST bundle a small font with Latin, Greek and Cyrillic characters (OFL license) so that text can be rendered even without system fonts. In headless mode the core uses only bundled fonts, so that screenshot tests look the same on every machine ([27](27-testing-tools.md)).

## 12.2 Shaping and Unicode

- Shaping with full OpenType support (ligatures, kerning, contextual forms, combining characters) for all scripts of the Unicode standard.
- Bidirectional text according to UAX #9; paragraph direction from `layout_direction`.
- Line breaking according to UAX #14, hyphenation (`hyphens auto`) with dictionaries for the language from `lang`, where available.
- Grapheme clusters according to UAX #29 for caret movement and deletion; word boundaries according to UAX #29 (with dictionaries for Thai, Chinese and Japanese where available) for double click and word-wise navigation.
- Emoji sequences (ZWJ, skin tones, flags) are treated as one character.

## 12.3 Lines and alignment

- `line_height auto` uses ascent, descent and line gap of the first available font. With px or em values, the extra space is split half above and half below the line, as in CSS.
- `text_wrap balance` evens out line lengths for up to six lines (for headings).
- `text_overflow ellipsis` truncates the last visible line (with `max_lines` or `text_wrap nowrap` and too little width) and appends "…" (U+2026), respecting the writing direction.
- Tabs are aligned to multiples of eight space widths.

## 12.4 Rich text and links

- `rich_text` takes precedence over `text` ([04](04-value-encoding.md)).
- Spans with `span_link` are links: they are reachable with Tab (separate focus stops inside the text node), have the role `link` in the semantics tree, show the cursor `pointer`, and trigger `ACTIVATE` with `b` = span index on click, Enter or assistive technology. The app defines the appearance (color, underline) through span properties.

## 12.5 Selectable static text

With `selectable`, a `text` supports selection by dragging, double click (word), triple click (paragraph), Shift+arrow keys (when focused) and copying with primary+C. Selection changes produce `SELECTION_CHANGED`. A press elsewhere in the window and new text clear the selection; a collapsed selection counts as none and is reported as 0, 0. Where the keys sit in the processing order: [08.5](08-events.md#85-keyboard-processing-order).

## 12.6 Rendering

- Grayscale anti-aliasing with subpixel positioning on all platforms. Colored subpixel anti-aliasing (ClearType style) is not used because it does not work correctly with transparency and transforms.
- Color fonts (COLRv0, COLRv1, CBDT, sbix) MUST be rendered.
- Text is rasterized in device pixels and rasterized again when the scale factor changes.

## 12.7 Text input (`input`)

`input` is a smart primitive. The core implements the complete editing behavior itself, in the way each platform expects.

**Editing**

- Caret movement by character (grapheme), word, line, paragraph and document with the usual platform keys (e.g. Alt+arrow on macOS, Ctrl+arrow on Windows and Linux, Cmd+arrow or Home/End).
- Selection with Shift, mouse, double and triple click, dragging with automatic scrolling, touch handles on mobile devices.
- Clipboard: cut, copy, paste (paste inserts text only; formatting is removed).
- Undo and redo with at least 100 steps. Continuous typing is merged into one step (a pause over 1 s or a caret jump ends the step).
- Long content scrolls inside the input; the caret stays visible.

**IME and on-screen keyboard**

- The preedit text of a composition is shown underlined at the caret. The core reports the caret position to the operating system so that the candidate window appears in the right place.
- Dead keys, the system emoji picker and dictation work through the platform IME.
- On mobile devices, focus opens the on-screen keyboard; `input_kind` chooses the keyboard type. The keyboard height appears in the insets ([16](16-windows-overlays.md)), and the core scrolls the input into view.

**Kinds** (`input_kind`)

| Kind | Behavior |
| --- | --- |
| `text` | single line; line breaks become spaces when pasting |
| `password` | shown as "•" (U+2022); copy and cut disabled; IME limited to Latin input where possible; content does not appear in the semantics tree |
| `number` | input limited to digits, sign, decimal separator and exponent; validating the value is up to the app |
| `email`, `url`, `search` | matching on-screen keyboard; `search` shows a clear button on some platforms |
| `multiline` | multiple lines; Enter inserts a line, primary+Enter produces `SUBMIT` (with `submit_on_enter`) |

**Spell checking.** With `spellcheck` the core uses the system spell checker (macOS, Windows, Android, web). Errors get a red wavy underline; suggestions appear in the context menu. Linux: optional, when a spell checking library is available.

**Context menu.** Without the bit `context_menu` in `events`, the core shows a standard context menu (Undo, Cut, Copy, Paste, Delete, Select All, spelling suggestions). The core ships the labels in at least English, German, French, Spanish, Italian, Portuguese, Russian, Chinese, Japanese and Korean and chooses them by `locale` from the system settings. With the bit set, the core delivers `CONTEXT_MENU` instead and the app shows its own menu.

**Value and events**

- User changes produce `TEXT_CHANGED` with the complete new content, at most once per frame.
- When the app sets `value`, the core replaces the content without `TEXT_CHANGED`. If the new content equals the current one, nothing happens (caret and selection stay). Otherwise the caret stays at the same code point position, limited to the new length. Setting the value is not an undo step and clears the redo history.
- Layer 2 bindings SHOULD only set `value` when the app actually changes the content and SHOULD NOT mirror every `TEXT_CHANGED` back. Otherwise fast input is lost.
- `INPUT_REPLACE` is the way for programmatic edits that can be undone (e.g. autocompletion).
- `input` is not intended for large documents (code editors). Such editors are built by apps from `text`, `canvas`, `TEXT_INPUT` and `KEY_DOWN`.
