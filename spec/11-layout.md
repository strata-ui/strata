# 11 Layout

Strata adopts the CSS layout semantics for Flexbox, Grid and Block (D-013). Unless this chapter says otherwise, the result MUST match that of CSS. The reference implementation uses Taffy.

## 11.1 Coordinates and box model

- Coordinates in logical px, origin top left, y pointing down.
- **Border box:** `width` and `height` include padding and border (equivalent to `box-sizing: border-box`). There is no other box model.
- **Content box** = border box minus border minus padding.
- Transforms (`translate`, `scale`, `rotate`, `skew`) take effect after layout and do not influence it.

## 11.2 Layout modes

| `display` | Behavior |
| --- | --- |
| `flex` (default) | CSS Flexible Box Layout Level 1. Main axis from `flex_direction` (default `row`). |
| `grid` | CSS Grid Layout Level 1 without subgrid and without named areas. Tracks from `grid_template_*`, placement by lines and spans (`grid_column`, `grid_row`), automatic placement according to `grid_auto_flow`. |
| `block` | Children stacked like CSS block elements, including collapsing vertical margins. No inline flow; text always lives in its own `text` nodes. |
| `none` | The node and its subtree take no part in layout and are not rendered. |

## 11.3 Sizes without a given value

| Node type | Content size (min-content / max-content) |
| --- | --- |
| `box`, `template_instance` | from the children |
| `text` | from the text layout: min-content = longest unbreakable piece, max-content = text without wrapping |
| `image` | natural size of the resource (1 image pixel = 1 logical px; for high-resolution images the app sets the size); 0 × 0 before loading |
| `path` | size of the `view_box`, otherwise the path bounds |
| `canvas` | 0 × 0 (the size MUST be set or come from layout) |
| `input` | width 200 px, height one line (three lines with `multiline`) plus padding and border |
| `scroll` | like `box`; on the scroll axis, however, the automatic minimum size is 0 so that a scroll node can shrink in flex layouts |
| `window` | `window_size` |
| `overlay` | max-content of its children, limited to the available space (16.5) |

Percentages against an indefinite reference size behave like `auto`.

## 11.4 Absolute positioning

`position absolute` takes the node out of the flow. `inset_*` refer to the padding box of the parent. If opposite insets are set and the size is `auto`, the size results from the distance between them.

## 11.5 Sticky

`sticky` keeps the node at the chosen edge of the nearest `scroll` ancestor while scrolling, at a distance of `sticky_offset`, but never outside its parent (like CSS `position: sticky`). Sticky nodes are drawn above their siblings.

## 11.6 Writing direction

With `layout_direction rtl`, `row` and `row_reverse` are mirrored, `start` and `end` swapped, grid columns counted from the right, horizontal scroll areas start at the right (their horizontal position, in `scroll_offset`, `SCROLL` and `scroll_state`, counts leftwards from the right edge), and `text_align start` means right aligned. Insets, padding, margin and corner radii stay physical (left stays left); templates use their own bindings for mirrored spacing ([21](21-templates-widgets.md)).

## 11.7 Pixel grid

After layout, the core MUST round the edges of border boxes to physical pixels so that adjacent nodes meet without gaps (rounding the absolute edges, not the sizes). Text baselines MUST be rounded vertically to physical pixels. Transforms and animations are not rounded.

## 11.8 Paint order and `z_index`

Siblings are drawn in tree order; `z_index` reorders them stably (higher is on top). `z_index` only acts among siblings; it does not break through layers of ancestors with `opacity` below 1, a transform, blur, shader or `overflow clip`. Overlays are always above the window content.

## 11.9 Virtualized lists

If `virtual_count` on a `scroll` is greater than 0:

- The core lays out the children as a list along `scroll_axis` (with `vertical` stacked, full width). The `display` and flex properties of the `scroll` are ignored for this.
- The first child shows row `virtual_first_index`, every further child the next row.
- The total size results from measured row sizes and `virtual_estimated_size` for rows not yet measured. The core stores measured sizes per index until `virtual_count` decreases or the app discards them with `RESET` on `virtual_count`.
- When the required range (visible plus `virtual_overscan`) changes, the core reports `VISIBLE_RANGE`. The app then creates or moves the children and sets `virtual_first_index`.
- If a measured size differs from the estimate, the core corrects the scroll position so that the visible content does not jump (`scroll_anchoring`).
- Until the app reacts, the core shows empty space of the estimated size for missing rows.

## 11.10 Layout events

`LAYOUT` (bit `layout` in `events`) reports the rectangle of the border box in window coordinates after pixel snapping, at most once per frame and only when it changed.

## 11.11 Scroll range

The maximum scroll position of a `scroll` node on each axis (`scroll_offset`, `SCROLL`, `scroll_state` in [9.3](09-queries.md#93-query-kinds)) is how far its scrollable overflow area reaches past its padding box, as in CSS for `overflow: auto`; it is never negative. The area holds the margin boxes of the children plus the end padding of the `scroll`, and the overflow of descendants with `overflow visible`, absolutely positioned ones included, without further padding. A node with `overflow clip`, a nested `scroll`, an `image` and an `input` add only their border box; text that does not fit its box adds the full text. With `rtl` the horizontal area extends to the left ([11.6](#116-writing-direction)); a virtualized list uses its total size on the list axis ([11.9](#119-virtualized-lists)).
