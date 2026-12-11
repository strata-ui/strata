# 07 Properties

## 7.1 Effective value

The effective value of a node's property is determined in this order:

1. A running animation of the property (current intermediate value), see [15](15-animation.md).
2. A matching state variant (7.2).
3. The set base value.
4. For inheritable properties: the effective value of the parent (recursively).
5. The default from the schema.

For inheritance the parent is: the tree parent; for an `overlay` its `owner_window`; for internal template nodes the respective internal parent up to the instance.

## 7.2 State variants

With `SET` and `SET_DATA`, besides the base value (`b = 0`), a value can be set for a state mask (`b` = bit mask of `StateMask`). This way the interface reacts to hover, press or focus **without involving the app**.

**Selection rule.** A variant with mask M applies when all bits of M are set in the node's current state. Of all applicable variants, the one with the most bits set wins. On a tie the one set last wins. If none applies, the base value applies.

*Example:* A button has `background_color` gray as its base value, light gray for `hover`, dark gray for `pressed` and pale gray for `disabled`. When it is pressed while the mouse is over it, `hover` and `pressed` are both active; both variants have one bit, so the one set later wins. To be unambiguous, also set a variant for `hover | pressed`.

**States and who sets them:**

| State | Active when |
| --- | --- |
| `hover` | a mouse pointer or pen hovers over the node or a descendant and `pointer_events` is not `none`. Touch does not produce hover. |
| `pressed` | a primary button, finger or pen was pressed on the node or a descendant and is still inside the node (plus `hit_slop`); also for 100 ms after triggering with Enter or Space |
| `focus` | the node itself has focus |
| `focus_visible` | the node has focus and it came from the keyboard, assistive technology or `FOCUS` with `b = 1` |
| `focus_within` | the node or a descendant has focus |
| `disabled` | `disabled` is set on the node or an ancestor |
| `selected` | `selected` is set |
| `checked` | `checked` is `true` (not with `mixed`) |
| `expanded` | `expanded` is `expanded` |
| `invalid` | `invalid` is set |
| `read_only` | `read_only` is set on an `input` |
| `drag_over` | a drag with a matching format hovers over the drop target |

State changes trigger transitions when they change the effective value of a property that has a transition. Disabled nodes get neither `hover` nor `pressed`.

State variants are also allowed for inheritable properties; the variant then affects the descendants that inherit the value.

## 7.3 Applicability

The column "Nodes" in the catalog names a node type or a group from [05](05-data-model.md). Inheritable properties MAY additionally be set on all nodes of the group `text_host`, so containers can pass font values on to their children.

## 7.4 Dynamic properties

The range `0x8000` to `0xFFFF` is reserved for template parameters. The core assigns these IDs when a template is registered and reports them with `TEMPLATE_REGISTERED`. For the standard templates shipped with Strata the IDs are fixed and listed in the respective style package ([21](21-templates-widgets.md)), so bindings can generate them statically.

## 7.5 Catalog

<!-- GENERATED:properties -->

Legend: A = animatable, I = inherited.

#### Layout (0x0001 to 0x00FF)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0001 | `display` | `enum:Display` | `flex` | `visual` |  | Layout mode for the children; none removes the node from layout and rendering. |
| 0x0002 | `position` | `enum:Position` | `relative` | `item` |  | absolute takes the node out of the flow; inset_* refer to the parent. |
| 0x0003 | `inset_top` | `length` | `auto` | `item` | A | Distance to the top edge (with position absolute). |
| 0x0004 | `inset_right` | `length` | `auto` | `item` | A | Distance to the right edge. |
| 0x0005 | `inset_bottom` | `length` | `auto` | `item` | A | Distance to the bottom edge. |
| 0x0006 | `inset_left` | `length` | `auto` | `item` | A | Distance to the left edge. |
| 0x0007 | `width` | `length` | `auto` | `item` | A | Width (border box, including padding and border). |
| 0x0008 | `height` | `length` | `auto` | `item` | A | Height. |
| 0x0009 | `min_width` | `length` | `auto` | `item` | A | Minimum width. |
| 0x000A | `min_height` | `length` | `auto` | `item` | A | Minimum height. |
| 0x000B | `max_width` | `length` | `none` | `item` | A | Maximum width. |
| 0x000C | `max_height` | `length` | `none` | `item` | A | Maximum height. |
| 0x000D | `aspect_ratio` | `f32` | `0` | `item` | A | Aspect ratio width/height; 0 = none. |
| 0x000E | `padding_top` | `length` | `0px` | `visual` | A | Inner spacing at the top (px or percent). |
| 0x000F | `padding_right` | `length` | `0px` | `visual` | A | Inner spacing on the right. |
| 0x0010 | `padding_bottom` | `length` | `0px` | `visual` | A | Inner spacing at the bottom. |
| 0x0011 | `padding_left` | `length` | `0px` | `visual` | A | Inner spacing on the left. |
| 0x0012 | `margin_top` | `length` | `0px` | `item` | A | Outer spacing at the top (px, percent, auto). |
| 0x0013 | `margin_right` | `length` | `0px` | `item` | A | Outer spacing on the right. |
| 0x0014 | `margin_bottom` | `length` | `0px` | `item` | A | Outer spacing at the bottom. |
| 0x0015 | `margin_left` | `length` | `0px` | `item` | A | Outer spacing on the left. |
| 0x0016 | `flex_direction` | `enum:FlexDirection` | `row` | `container` |  | Main axis of the flex layout. |
| 0x0017 | `flex_wrap` | `enum:FlexWrap` | `nowrap` | `container` |  | Wrapping of the children. |
| 0x0018 | `flex_grow` | `f32` | `0` | `item` | A | Share of the free space. |
| 0x0019 | `flex_shrink` | `f32` | `1` | `item` | A | Shrink factor when space is short. |
| 0x001A | `flex_basis` | `length` | `auto` | `item` | A | Initial size on the main axis. |
| 0x001B | `justify_content` | `enum:JustifyContent` | `start` | `container` |  | Distribution on the main axis. |
| 0x001C | `align_items` | `enum:AlignItems` | `stretch` | `container` |  | Alignment of the children on the cross axis. |
| 0x001D | `align_self` | `enum:AlignSelf` | `auto` | `item` |  | Overrides align_items for this child. |
| 0x001E | `align_content` | `enum:AlignContent` | `stretch` | `container` |  | Distribution of several lines (with wrapping or grid). |
| 0x001F | `gap_row` | `length` | `0px` | `container` | A | Spacing between rows. |
| 0x0020 | `gap_column` | `length` | `0px` | `container` | A | Spacing between columns (with flex row: between children). |
| 0x0021 | `grid_template_columns` | `data:TrackList` | `empty` | `container` |  | Column tracks of the grid. |
| 0x0022 | `grid_template_rows` | `data:TrackList` | `empty` | `container` |  | Row tracks of the grid. |
| 0x0023 | `grid_auto_flow` | `enum:GridAutoFlow` | `row` | `container` |  | Automatic placement. |
| 0x0024 | `grid_auto_columns` | `data:TrackList` | `empty` | `container` |  | Size of implicitly created columns. |
| 0x0025 | `grid_auto_rows` | `data:TrackList` | `empty` | `container` |  | Size of implicitly created rows. |
| 0x0026 | `grid_column` | `gridline` | `auto` | `item` |  | Column placement: start, end, span. |
| 0x0027 | `grid_row` | `gridline` | `auto` | `item` |  | Row placement. |
| 0x0028 | `overflow` | `enum:Overflow` | `visible` | `container` |  | clip cuts children off at the inner edge (with corner radius). Scrolling only through scroll nodes. |
| 0x0029 | `z_index` | `i32` | `0` | `item` |  | Paint order among siblings; higher is on top. |
| 0x002A | `visible` | `bool` | `true` | `visual` |  | false: invisible and not interactive, but still takes up space. |
| 0x002B | `layout_direction` | `enum:LayoutDirection` | `inherit` | `visual` | I | Writing direction for start/end and mirroring. |
| 0x002C | `sticky` | `enum:Sticky` | `none` | `item` |  | Sticks to an edge of the nearest scroll ancestor. |
| 0x002D | `sticky_offset` | `f32` | `0` | `item` |  | Distance to the edge while sticking (px). |

#### Appearance (0x0100 to 0x01FF)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0100 | `background` | `data:PaintList` | `empty` | `visual` |  | List of fills (color, gradients, image), painted bottom to top above background_color. |
| 0x0101 | `background_color` | `color` | `transparent` | `visual` | A | Solid background. The fastest way to fill simple areas. |
| 0x0102 | `border_width` | `vec4` | `0,0,0,0` | `visual` | A | Border widths top, right, bottom, left (px). Part of the border box. |
| 0x0103 | `border_color` | `color` | `transparent` | `visual` | A | Border color. |
| 0x0104 | `border_style` | `enum:BorderStyle` | `solid` | `visual` |  | Line style of the border. |
| 0x0105 | `corner_radius` | `vec4` | `0,0,0,0` | `visual` | A | Corner radii top-left, top-right, bottom-right, bottom-left (px). |
| 0x0106 | `corner_smoothing` | `f32` | `0` | `visual` | A | Corner smoothing 0..1 (0 = circular arc, 0.6 is close to the iOS squircle). |
| 0x0107 | `box_shadow` | `data:ShadowList` | `empty` | `visual` |  | List of outer and inner shadows. |
| 0x0108 | `outline_width` | `f32` | `0` | `visual` | A | Outline outside the border, does not affect layout (focus rings). |
| 0x0109 | `outline_color` | `color` | `transparent` | `visual` | A | Outline color. |
| 0x010A | `outline_offset` | `f32` | `0` | `visual` | A | Distance of the outline from the border (px, negative allowed). |
| 0x010B | `opacity` | `f32` | `1` | `visual` | A | Opacity of the whole subtree 0..1. Values below 1 create a layer of their own. |
| 0x010C | `blur` | `f32` | `0` | `visual` | A | Blur of the node's own subtree (px). |
| 0x010D | `backdrop_blur` | `f32` | `0` | `visual` | A | In-app material: blur of what was already painted behind the node (px). |
| 0x010E | `backdrop_saturation` | `f32` | `1` | `visual` | A | Saturation of the backdrop behind the node (with backdrop_blur). |
| 0x010F | `blend_mode` | `enum:BlendMode` | `normal` | `visual` |  | Blend mode with what lies below. |
| 0x0110 | `clip_path` | `resource` | `0` | `visual` |  | Path resource used as clip (coordinates relative to the border box). |
| 0x0111 | `mask` | `resource` | `0` | `visual` |  | Image resource used as alpha mask, stretched to the border box. |
| 0x0112 | `shader` | `resource` | `0` | `visual` |  | Fragment shader (WGSL) used as fill of the node, between background and content. |
| 0x0113 | `shader_param_0` | `vec4` | `0,0,0,0` | `visual` | A | Free shader parameter 0. |
| 0x0114 | `shader_param_1` | `vec4` | `0,0,0,0` | `visual` | A | Free shader parameter 1. |
| 0x0115 | `shader_param_2` | `vec4` | `0,0,0,0` | `visual` | A | Free shader parameter 2. |
| 0x0116 | `shader_param_3` | `vec4` | `0,0,0,0` | `visual` | A | Free shader parameter 3. |
| 0x0117 | `shader_param_4` | `vec4` | `0,0,0,0` | `visual` | A | Free shader parameter 4. |
| 0x0118 | `shader_param_5` | `vec4` | `0,0,0,0` | `visual` | A | Free shader parameter 5. |
| 0x0119 | `shader_param_6` | `vec4` | `0,0,0,0` | `visual` | A | Free shader parameter 6. |
| 0x011A | `shader_param_7` | `vec4` | `0,0,0,0` | `visual` | A | Free shader parameter 7. |

#### Transform (0x0200 to 0x027F)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0200 | `translate` | `vec2` | `0,0` | `item` | A | Translation in px. Does not affect layout. |
| 0x0201 | `scale` | `vec2` | `1,1` | `item` | A | Scale. |
| 0x0202 | `rotate` | `f32` | `0` | `item` | A | Rotation in degrees, clockwise. |
| 0x0203 | `skew` | `vec2` | `0,0` | `item` | A | Skew in degrees. |
| 0x0204 | `transform_origin` | `vec2` | `0.5,0.5` | `item` | A | Origin as a fraction of the border box. |

#### Text (0x0280 to 0x02FF)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0280 | `text` | `string` | `empty` | `text` |  | Text content (plain text). |
| 0x0281 | `rich_text` | `data:RichText` | `empty` | `text` |  | Formatted text made of spans. Takes precedence over text when set. |
| 0x0282 | `font_family` | `data:StringList` | `system-ui` | `text_host` | I | Font families in priority order; generic names see spec/12. |
| 0x0283 | `font_size` | `f32` | `14` | `text_host` | A I | Font size in px. |
| 0x0284 | `font_weight` | `f32` | `400` | `text_host` | A I | Font weight 1..1000 (continuous for variable fonts). |
| 0x0285 | `font_style` | `enum:FontStyle` | `normal` | `text_host` | I | Italic or oblique. |
| 0x0286 | `font_stretch` | `f32` | `1` | `text_host` | A I | Width of the font (1 = normal, 0.5..2). |
| 0x0287 | `line_height` | `length` | `auto` | `text_host` | A I | Line height: auto (font metrics), px or em. |
| 0x0288 | `letter_spacing` | `f32` | `0` | `text_host` | A I | Additional letter spacing in px. |
| 0x0289 | `color` | `color` | `#000000FF` | `text_host` | A I | Text color. |
| 0x028A | `text_align` | `enum:TextAlign` | `start` | `text_host` | I | Horizontal alignment. |
| 0x028B | `text_wrap` | `enum:TextWrap` | `wrap` | `text_host` | I | Wrapping behavior. |
| 0x028C | `text_overflow` | `enum:TextOverflow` | `clip` | `text` |  | Rendering of truncated text. |
| 0x028D | `max_lines` | `u32` | `0` | `text` |  | Maximum number of lines; 0 = unlimited. |
| 0x028E | `text_decoration` | `flags:TextDecoration` | `0` | `text_host` | I | Underline, line-through, overline. |
| 0x028F | `font_features` | `data:FontFeatures` | `empty` | `text_host` | I | OpenType features, e.g. tnum for tabular figures. |
| 0x0290 | `selectable` | `bool` | `false` | `text` |  | Static text can be selected and copied with mouse and keyboard. |
| 0x0291 | `hyphens` | `enum:Hyphens` | `none` | `text_host` | I | Hyphenation (needs lang). |
| 0x0292 | `selection_color` | `color` | `system` | `text_host` | I | Background color of the selection; defaults to the system color. |
| 0x02F0 | `span_link` | `string` | `empty` | `text` |  | Only in RichText spans: link target. Activation produces ACTIVATE with b = span index. |
| 0x02F1 | `span_background` | `color` | `transparent` | `text` |  | Only in RichText spans: highlight. |

#### Interaction (0x0300 to 0x037F)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0300 | `pointer_events` | `enum:PointerEvents` | `auto` | `interactive` |  | none lets pointer events pass through the node and its children; children_only only through the node itself. |
| 0x0301 | `cursor` | `enum:Cursor` | `default` | `interactive` |  | Mouse cursor over the node. |
| 0x0302 | `focusable` | `enum:Focusable` | `none` | `interactive` |  | tab: reachable with Tab; programmatic: only via FOCUS or click. |
| 0x0303 | `tab_index` | `i32` | `0` | `interactive` |  | Sort key inside the focus scope; equal values in tree order. |
| 0x0304 | `focus_scope` | `enum:FocusScope` | `none` | `container` |  | contain keeps Tab inside the subtree (dialogs); group turns the subtree into an arrow-key group. |
| 0x0305 | `disabled` | `bool` | `false` | `interactive` |  | Disables node and subtree; sets the disabled state. |
| 0x0306 | `selected` | `bool` | `false` | `interactive` |  | Sets the selected state. |
| 0x0307 | `checked` | `enum:Checked` | `false` | `interactive` |  | Sets the checked state (true or mixed). |
| 0x0308 | `invalid` | `bool` | `false` | `interactive` |  | Sets the invalid state (validation error). |
| 0x0309 | `events` | `flags:EventMask` | `0` | `interactive` |  | Which events the node reports. Without the bit, the matching events are not produced. |
| 0x030A | `activatable` | `bool` | `false` | `interactive` |  | The node produces ACTIVATE on click, Enter/Space (when focused), shortcut and assistive technology. |
| 0x030B | `shortcut` | `data:KeyChordList` | `empty` | `interactive` |  | Keyboard shortcuts that trigger ACTIVATE (source shortcut) while the node is visible and enabled. |
| 0x030C | `draggable` | `bool` | `false` | `interactive` |  | The node can be dragged; payload from drag_data. |
| 0x030D | `drag_data` | `data:ClipboardData` | `empty` | `interactive` |  | Payload while dragging. |
| 0x030E | `drop_target` | `data:FormatList` | `empty` | `interactive` |  | Accepted formats for dropping; empty = not a target. |
| 0x030F | `drop_effect` | `enum:DropEffect` | `copy` | `interactive` |  | Effect shown when dropping on this target. |
| 0x0310 | `haptic` | `enum:Haptic` | `none` | `interactive` |  | Haptics on press (mobile devices). |
| 0x0311 | `hit_slop` | `vec4` | `0,0,0,0` | `interactive` |  | Enlarges the hit area top, right, bottom, left (px). |
| 0x0312 | `cursor_image` | `resource` | `0` | `interactive` |  | Custom mouse cursor (resource cursor_image); takes precedence over cursor. |

#### Semantics (0x0380 to 0x03FF)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0380 | `role` | `enum:Role` | `generic` | `semantic` |  | Role for assistive technology and agents. |
| 0x0381 | `label` | `string` | `empty` | `semantic` |  | Accessible name. |
| 0x0382 | `description` | `string` | `empty` | `semantic` |  | Additional description. |
| 0x0383 | `value_text` | `string` | `empty` | `semantic` |  | Value as text (e.g. 62 percent). |
| 0x0384 | `value_now` | `f32` | `NaN` | `semantic` |  | Current numeric value. |
| 0x0385 | `value_min` | `f32` | `NaN` | `semantic` |  | Minimum. |
| 0x0386 | `value_max` | `f32` | `NaN` | `semantic` |  | Maximum. |
| 0x0387 | `expanded` | `enum:Expanded` | `none` | `semantic` |  | Expanded or collapsed; sets the expanded state. |
| 0x0388 | `live_region` | `enum:LiveRegion` | `off` | `semantic` |  | Changes are announced. |
| 0x0389 | `labelled_by` | `node` | `0` | `semantic` |  | Node whose text serves as the name. |
| 0x038A | `described_by` | `node` | `0` | `semantic` |  | Node whose text serves as the description. |
| 0x038B | `controls` | `node` | `0` | `semantic` |  | Node that this node controls. |
| 0x038C | `heading_level` | `u32` | `0` | `semantic` |  | Heading level 1..6 with role heading. |
| 0x038D | `a11y_hidden` | `bool` | `false` | `semantic` |  | Hides the subtree from assistive technology and agents. |
| 0x038E | `a11y_actions` | `flags:A11yActions` | `0` | `semantic` |  | Additionally offered actions (click is included automatically when activatable). |
| 0x038F | `window_role` | `enum:WindowRole` | `none` | `item` |  | Role for the window hit test (dragging, title bar buttons). |
| 0x0390 | `test_id` | `string` | `empty` | `semantic` |  | Stable identifier for tests and agents. |
| 0x0391 | `lang` | `string` | `empty` | `semantic` | I | Language as BCP 47 (hyphenation, font selection, assistive technology). |

#### Image (0x0400 to 0x040F)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0400 | `image` | `resource` | `0` | `image` |  | Image or SVG resource. |
| 0x0401 | `object_fit` | `enum:ObjectFit` | `contain` | `image` |  | Fit into the content box. |
| 0x0402 | `object_position` | `vec2` | `0.5,0.5` | `image` | A | Alignment as a fraction. |
| 0x0403 | `image_rendering` | `enum:ImageRendering` | `smooth` | `image` |  | Scaling filter. |
| 0x0404 | `nine_slice` | `vec4` | `0,0,0,0` | `image` |  | Insets for nine-slice scaling top, right, bottom, left (image pixels). |
| 0x0405 | `tint` | `color` | `transparent` | `image` | A | Tint (for single-color icons). transparent = none. |

#### Path (0x0410 to 0x041F)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0410 | `path_data` | `string` | `empty` | `path` |  | SVG path syntax (d attribute). |
| 0x0411 | `view_box` | `rect` | `0,0,0,0` | `path` |  | Coordinate space of the path data; zero size = path bounds. |
| 0x0412 | `fill_color` | `color` | `#000000FF` | `path` | A | Fill color. |
| 0x0413 | `fill_rule` | `enum:FillRule` | `nonzero` | `path` |  | Fill rule. |
| 0x0414 | `stroke_color` | `color` | `transparent` | `path` | A | Stroke color. |
| 0x0415 | `stroke_width` | `f32` | `1` | `path` | A | Stroke width in view_box space. |
| 0x0416 | `stroke_cap` | `enum:StrokeCap` | `butt` | `path` |  | Line caps. |
| 0x0417 | `stroke_join` | `enum:StrokeJoin` | `miter` | `path` |  | Line joins. |
| 0x0418 | `stroke_dash` | `data:DashArray` | `empty` | `path` |  | Dash pattern. |
| 0x0419 | `trim` | `vec2` | `0,1` | `path` | A | Visible part of the path from..to (for drawing animations). |

#### Canvas (0x0420 to 0x047F)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0420 | `draw_list` | `data:DrawList` | `empty` | `canvas` |  | Drawing commands (see spec/14). |
| 0x0421 | `canvas_image` | `resource` | `0` | `canvas` |  | Image resource that is written with RESOURCE_WRITE. |

#### Input (0x0480 to 0x04FF)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0480 | `value` | `string` | `empty` | `input` |  | Content. Setting it from the app replaces the content and does not clear the undo history. |
| 0x0481 | `placeholder` | `string` | `empty` | `input` |  | Placeholder text. |
| 0x0482 | `placeholder_color` | `color` | `#00000080` | `input` | A | Color of the placeholder. |
| 0x0483 | `input_kind` | `enum:InputKind` | `text` | `input` |  | Kind of input (controls keyboard, masking, multi-line). |
| 0x0484 | `read_only` | `bool` | `false` | `input` |  | Selectable but not editable. |
| 0x0485 | `max_length` | `u32` | `0` | `input` |  | Maximum length in code points; 0 = unlimited. |
| 0x0486 | `caret_color` | `color` | `system` | `input` |  | Caret color. |
| 0x0487 | `spellcheck` | `bool` | `true` | `input` |  | Spell checking where the platform offers it. |
| 0x0488 | `autocomplete` | `enum:Autocomplete` | `off` | `input` |  | Hint for autofill and password managers. |
| 0x0489 | `submit_on_enter` | `bool` | `true` | `input` |  | Enter produces SUBMIT (with multiline: only with the primary modifier). |
| 0x048A | `select_on_focus` | `bool` | `false` | `input` |  | Select the whole content when focused by keyboard. |

#### Scroll (0x0500 to 0x057F)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0500 | `scroll_axis` | `enum:ScrollAxis` | `vertical` | `scroll` |  | Scroll direction(s). |
| 0x0501 | `scroll_offset` | `vec2` | `0,0` | `scroll` |  | Position; setting it jumps immediately (for smooth scrolling use SCROLL_TO). |
| 0x0502 | `scrollbar` | `enum:Scrollbar` | `auto` | `scroll` |  | Visibility of the scrollbars; auto follows the platform. |
| 0x0503 | `overscroll` | `enum:Overscroll` | `auto` | `scroll` |  | Behavior at the edge. |
| 0x0504 | `virtual_count` | `u32` | `0` | `scroll` |  | Number of virtual rows; 0 = not virtual. |
| 0x0505 | `virtual_estimated_size` | `f32` | `32` | `scroll` |  | Estimated row size in px for rows not measured yet. |
| 0x0506 | `virtual_overscan` | `u32` | `4` | `scroll` |  | Additional rows before and after the visible range. |
| 0x0507 | `scroll_snap` | `enum:ScrollSnap` | `none` | `scroll` |  | Snapping to children. |
| 0x0508 | `scroll_anchoring` | `bool` | `true` | `scroll` |  | Keep visible content in place when content above it changes. |
| 0x0509 | `stick_to_end` | `bool` | `false` | `scroll` |  | Stay at the end when content is appended and the view was already at the end (logs, chats). |
| 0x050A | `virtual_first_index` | `u32` | `0` | `scroll` |  | Index of the row the first child represents (set by the app after VISIBLE_RANGE). |

#### Window (0x0580 to 0x05FF)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0580 | `title` | `string` | `empty` | `window` |  | Window title (also taskbar, assistive technology). |
| 0x0581 | `window_size` | `vec2` | `800,600` | `window` |  | Inner size in logical px. |
| 0x0582 | `window_min_size` | `vec2` | `0,0` | `window` |  | Minimum size. |
| 0x0583 | `window_max_size` | `vec2` | `inf,inf` | `window` |  | Maximum size. |
| 0x0584 | `window_position` | `vec2` | `NaN,NaN` | `window` |  | Position in desktop coordinates; NaN = the system decides. No effect on Wayland. |
| 0x0585 | `resizable` | `bool` | `true` | `window` |  | The user can resize the window. |
| 0x0586 | `titlebar` | `enum:Titlebar` | `native` | `window` |  | Title bar mode. |
| 0x0587 | `caption_buttons` | `enum:CaptionButtons` | `system` | `window` |  | Window buttons drawn by the system or by the app (only with titlebar extended/hidden). |
| 0x0588 | `backdrop` | `enum:Backdrop` | `none` | `window` |  | System material behind the window. |
| 0x0589 | `window_theme` | `enum:WindowTheme` | `system` | `window` |  | Light/dark for system parts of the window. |
| 0x058A | `corner_preference` | `enum:CornerPreference` | `default` | `window` |  | Corner rounding of the window (Windows 11). |
| 0x058B | `always_on_top` | `bool` | `false` | `window` |  | Above other windows. |
| 0x058C | `window_kind` | `enum:WindowKind` | `normal` | `window` |  | Kind of window; only effective before the first show. |
| 0x058D | `modal_for` | `node` | `0` | `window` |  | Window that this window blocks modally. |
| 0x058E | `icon` | `resource` | `0` | `window` |  | Window icon. |
| 0x058F | `window_state` | `enum:WindowState` | `normal` | `window` |  | Target state; the actual state arrives as WINDOW_STATE_CHANGED. |
| 0x0590 | `show_in_taskbar` | `bool` | `true` | `window` |  | Show in the taskbar or dock. |
| 0x0591 | `prevent_close` | `bool` | `false` | `window` |  | Only the app closes the window; the user only produces WINDOW_CLOSE_REQUESTED. |
| 0x0592 | `transparent` | `bool` | `false` | `window` |  | Transparent window background (for custom shapes); only before the first show. |
| 0x0593 | `host_surface` | `data:SurfaceHandle` | `empty` | `window` |  | Foreign native surface for embedded mode; only before the first show. |
| 0x0594 | `menu_bar` | `node` | `0` | `window` |  | menu used as the menu bar of this window (Windows, Linux: native where available). |
| 0x0595 | `frame_events` | `bool` | `false` | `window` |  | FRAME event on every display refresh while true. |
| 0x0596 | `default_button` | `node` | `0` | `window` |  | Node that receives ACTIVATE on Enter when nothing else consumes it. |
| 0x0597 | `cancel_button` | `node` | `0` | `window` |  | Node that receives ACTIVATE on Escape when nothing else consumes it. |
| 0x0598 | `titlebar_height` | `f32` | `0` | `window` |  | Height of the title bar with extended/hidden in px; 0 = platform default (Windows 32, 48 is common with a search field or tabs; macOS 28, or 52 with a toolbar). |
| 0x0599 | `style_mode` | `string` | `empty` | `window` |  | Theme mode for this window only (e.g. dark); empty = the application's mode. |

#### Overlay (0x0600 to 0x067F)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0600 | `overlay_kind` | `enum:OverlayKind` | `popover` | `overlay` |  | Kind of overlay (sets default behavior and role). |
| 0x0601 | `owner_window` | `node` | `0` | `overlay` |  | Window the overlay belongs to. Required. |
| 0x0602 | `anchor` | `node` | `0` | `overlay` |  | Node the overlay is positioned against. |
| 0x0603 | `anchor_rect` | `rect` | `0,0,0,0` | `overlay` |  | Alternatively: rectangle in window coordinates (when anchor is 0). |
| 0x0604 | `placement` | `enum:Placement` | `bottom_start` | `overlay` |  | Preferred position relative to the anchor. |
| 0x0605 | `placement_offset` | `vec2` | `0,4` | `overlay` |  | Offset along the cross and the main axis (px); the default keeps 4 px between anchor and overlay. |
| 0x0606 | `flip` | `bool` | `true` | `overlay` |  | Switch to the opposite side when space is short and shift inside screen edges. |
| 0x0607 | `modal` | `bool` | `false` | `overlay` |  | Blocks input in the owner window. |
| 0x0608 | `dismiss` | `flags:Dismiss` | `outside_pointer\|escape` | `overlay` |  | When the kernel reports DISMISS and closes the overlay. |
| 0x0609 | `open` | `bool` | `false` | `overlay` |  | Show the overlay. |
| 0x060A | `overlay_surface` | `enum:OverlaySurface` | `auto` | `overlay` |  | Forces a layer inside the window or an OS window of its own. |
| 0x060B | `scrim_color` | `color` | `transparent` | `overlay` | A | Dimming behind modal overlays. |
| 0x060C | `match_anchor_width` | `bool` | `false` | `overlay` |  | Minimum width = anchor width (combo boxes). |
| 0x060D | `hover_delay` | `vec2` | `500,100` | `overlay` |  | Open/close delay in ms for tooltips with an anchor. |

#### Menu (0x0680 to 0x06BF)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x0680 | `item_label` | `string` | `empty` | `menu_item` |  | Label; & marks the access key (Windows, Linux). |
| 0x0681 | `item_shortcut` | `data:KeyChordList` | `empty` | `menu_item` |  | Displayed and active keyboard shortcut. |
| 0x0682 | `item_kind` | `enum:MenuItemKind` | `normal` | `menu_item` |  | Kind of entry. |
| 0x0683 | `item_checked` | `bool` | `false` | `menu_item` |  | Check mark for checkbox and radio. |
| 0x0684 | `item_enabled` | `bool` | `true` | `menu_item` |  | Entry enabled. |
| 0x0685 | `item_icon` | `resource` | `0` | `menu_item` |  | Icon (not shown on every platform). |
| 0x0686 | `submenu` | `node` | `0` | `menu_item` |  | Submenu with item_kind submenu. |
| 0x0687 | `system_role` | `enum:MenuSystemRole` | `none` | `menu_item` |  | Standard entry that the platform implements itself (macOS). |

#### Tray (0x06C0 to 0x06DF)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x06C0 | `tray_icon` | `resource` | `0` | `tray` |  | Icon; used as a template image on macOS. |
| 0x06C1 | `tray_tooltip` | `string` | `empty` | `tray` |  | Tooltip. |
| 0x06C2 | `tray_menu` | `node` | `0` | `tray` |  | Menu on click or right-click (platform dependent). |
| 0x06C3 | `tray_visible` | `bool` | `true` | `tray` |  | Show the icon. |

#### Application (0x06E0 to 0x06FF)

| ID | Name | Type | Default | Nodes | A/I | Description |
| --- | --- | --- | --- | --- | --- | --- |
| 0x06E0 | `app_menu_bar` | `node` | `0` | `app` |  | Global menu bar (macOS, KDE with a global menu). |
| 0x06E1 | `app_badge_count` | `u32` | `0` | `app` |  | Number on the app icon (dock, taskbar overlay, launcher). |
| 0x06E2 | `app_badge_text` | `string` | `empty` | `app` |  | Short text instead of a number where supported. |
| 0x06E3 | `app_dock_menu` | `node` | `0` | `app` |  | Dock menu (macOS) or jump list tasks (Windows). |
| 0x06E4 | `app_recent_documents` | `data:StringList` | `empty` | `app` |  | Recently used files for jump list and dock. |
| 0x06E5 | `agent_access` | `enum:Checked` | `false` | `app` |  | Agent endpoint: false = off, true = on, mixed = ask the user. |
| 0x06E6 | `native_context_menus` | `bool` | `true` | `app` |  | Show context menus natively where the platform offers it. |
| 0x06E7 | `follow_system_settings` | `bool` | `true` | `app` |  | The kernel itself reacts to reduced motion and reduced transparency. |
| 0x06E8 | `app_style` | `resource` | `0` | `app` |  | Active style (resource style); 0 = the bundled standard style. |
| 0x06E9 | `app_style_mode` | `string` | `auto` | `app` |  | Theme mode: auto (follows the system), light, dark, high_contrast_light, high_contrast_dark or a custom mode of the style. |

<!-- /GENERATED:properties -->

## 7.6 Enums

All enums and flag enums with their numeric values:

<!-- GENERATED:enums -->

- **A11yActions**, flags (u32 bit mask): `click` = 0x1, `focus` = 0x2, `increment` = 0x4, `decrement` = 0x8, `expand` = 0x10, `collapse` = 0x20, `scroll_into_view` = 0x40, `show_context_menu` = 0x80, `set_value` = 0x100, `dismiss` = 0x200
- **ActivateSource**, enum (u32): `pointer` = 0, `keyboard` = 1, `shortcut` = 2, `a11y` = 3, `agent` = 4, `programmatic` = 5
- **AlignContent**, enum (u32): `stretch` = 0, `start` = 1, `end` = 2, `center` = 3, `space_between` = 4, `space_around` = 5, `space_evenly` = 6
- **AlignItems**, enum (u32): `stretch` = 0, `start` = 1, `end` = 2, `center` = 3, `baseline` = 4
- **AlignSelf**, enum (u32): `auto` = 0, `stretch` = 1, `start` = 2, `end` = 3, `center` = 4, `baseline` = 5
- **AnimationFlags**, flags (u32 bit mask): `essential` = 0x1, `alternate` = 0x2, `keep_final` = 0x4
- **Autocomplete**, enum (u32): `off` = 0, `on` = 1, `username` = 2, `current_password` = 3, `new_password` = 4, `one_time_code` = 5, `email` = 6, `name` = 7, `tel` = 8, `url` = 9
- **BackPhase**, enum (u32): `started` = 0, `progressed` = 1, `committed` = 2, `cancelled` = 3
- **Backdrop**, enum (u32): `none` = 0, `mica` = 1, `mica_alt` = 2, `acrylic` = 3, `sidebar` = 4, `glass` = 5
- **BlendMode**, enum (u32): `normal` = 0, `multiply` = 1, `screen` = 2, `overlay` = 3, `darken` = 4, `lighten` = 5, `color_dodge` = 6, `color_burn` = 7, `hard_light` = 8, `soft_light` = 9, `difference` = 10, `exclusion` = 11, `hue` = 12, `saturation` = 13, `color` = 14, `luminosity` = 15
- **BorderStyle**, enum (u32): `solid` = 0, `dashed` = 1, `dotted` = 2
- **CaptionButtons**, enum (u32): `system` = 0, `custom` = 1
- **Checked**, enum (u32): `false` = 0, `true` = 1, `mixed` = 2
- **ClipboardFormat**, enum (u32): `text` = 0, `html` = 1, `rtf` = 2, `png` = 3, `file_list` = 4, `uri_list` = 5, `custom` = 6
- **ColorScheme**, enum (u32): `light` = 0, `dark` = 1
- **CompositionPhase**, enum (u32): `start` = 0, `update` = 1, `commit` = 2, `cancel` = 3
- **Contrast**, enum (u32): `normal` = 0, `more` = 1, `system_high_contrast` = 2
- **CornerPreference**, enum (u32): `default` = 0, `round` = 1, `round_small` = 2, `square` = 3
- **Cursor**, enum (u32): `default` = 0, `pointer` = 1, `text` = 2, `vertical_text` = 3, `crosshair` = 4, `move` = 5, `grab` = 6, `grabbing` = 7, `not_allowed` = 8, `wait` = 9, `progress` = 10, `help` = 11, `context_menu` = 12, `cell` = 13, `copy` = 14, `alias` = 15, `no_drop` = 16, `zoom_in` = 17, `zoom_out` = 18, `ew_resize` = 19, `ns_resize` = 20, `nesw_resize` = 21, `nwse_resize` = 22, `col_resize` = 23, `row_resize` = 24, `all_scroll` = 25, `none` = 26
- **Dismiss**, flags (u32 bit mask): `outside_pointer` = 0x1, `escape` = 0x2, `focus_loss` = 0x4, `scroll` = 0x8, `window_blur` = 0x10
- **DismissReason**, enum (u32): `outside_pointer` = 0, `escape` = 1, `focus_loss` = 2, `scroll` = 3, `window_blur` = 4, `programmatic` = 5
- **Display**, enum (u32): `flex` = 0, `grid` = 1, `block` = 2, `none` = 3
- **DragResult**, enum (u32): `none` = 0, `copy` = 1, `move` = 2, `link` = 3, `cancelled` = 4
- **DropEffect**, enum (u32): `none` = 0, `copy` = 1, `move` = 2, `link` = 3
- **Easing**, enum (u32): `linear` = 0, `ease` = 1, `ease_in` = 2, `ease_out` = 3, `ease_in_out` = 4, `standard` = 5, `emphasized` = 6, `cubic_bezier` = 7, `spring` = 8, `steps` = 9
- **EventMask**, flags (u32 bit mask): `pointer_buttons` = 0x1, `pointer_move` = 0x2, `hover` = 0x4, `wheel` = 0x8, `click` = 0x10, `context_menu` = 0x20, `keys` = 0x40, `focus` = 0x80, `gestures` = 0x100, `drag` = 0x200, `layout` = 0x400, `scroll` = 0x800, `text_input` = 0x1000
- **Expanded**, enum (u32): `none` = 0, `collapsed` = 1, `expanded` = 2
- **FileDialogKind**, enum (u32): `open_file` = 0, `open_files` = 1, `open_folder` = 2, `save_file` = 3
- **FillRule**, enum (u32): `nonzero` = 0, `evenodd` = 1
- **FlexDirection**, enum (u32): `row` = 0, `column` = 1, `row_reverse` = 2, `column_reverse` = 3
- **FlexWrap**, enum (u32): `nowrap` = 0, `wrap` = 1, `wrap_reverse` = 2
- **FocusExitDirection**, enum (u32): `next` = 0, `previous` = 1
- **FocusReason**, enum (u32): `pointer` = 0, `keyboard` = 1, `programmatic` = 2, `window_activation` = 3, `restore` = 4
- **FocusScope**, enum (u32): `none` = 0, `contain` = 1, `group` = 2
- **Focusable**, enum (u32): `none` = 0, `tab` = 1, `programmatic` = 2
- **FontStyle**, enum (u32): `normal` = 0, `italic` = 1, `oblique` = 2
- **GesturePhase**, enum (u32): `began` = 0, `changed` = 1, `ended` = 2, `cancelled` = 3
- **GridAutoFlow**, enum (u32): `row` = 0, `column` = 1, `row_dense` = 2, `column_dense` = 3
- **Haptic**, enum (u32): `none` = 0, `light` = 1, `medium` = 2, `heavy` = 3, `selection` = 4, `success` = 5, `warning` = 6, `error` = 7
- **HostFocus**, enum (u32): `leave` = 0, `enter_first` = 1, `enter_last` = 2, `enter_restore` = 3
- **HostPointerKind**, enum (u32): `down` = 0, `up` = 1, `move` = 2, `leave` = 3, `wheel` = 4, `cancel` = 5
- **Hyphens**, enum (u32): `none` = 0, `auto` = 1
- **ImageRendering**, enum (u32): `smooth` = 0, `pixelated` = 1
- **InputKind**, enum (u32): `text` = 0, `password` = 1, `number` = 2, `email` = 3, `url` = 4, `search` = 5, `multiline` = 6
- **JustifyContent**, enum (u32): `start` = 0, `end` = 1, `center` = 2, `space_between` = 3, `space_around` = 4, `space_evenly` = 5, `stretch` = 6
- **LayoutDirection**, enum (u32): `inherit` = 0, `ltr` = 1, `rtl` = 2
- **LifecyclePhase**, enum (u32): `resumed` = 0, `paused` = 1, `low_memory` = 2, `will_terminate` = 3, `backgrounded` = 4, `foregrounded` = 5
- **LiveRegion**, enum (u32): `off` = 0, `polite` = 1, `assertive` = 2
- **MenuItemKind**, enum (u32): `normal` = 0, `checkbox` = 1, `radio` = 2, `separator` = 3, `submenu` = 4, `header` = 5
- **MenuSystemRole**, enum (u32): `none` = 0, `about` = 1, `preferences` = 2, `quit` = 3, `hide` = 4, `hide_others` = 5, `show_all` = 6, `services` = 7, `window_menu` = 8, `help_menu` = 9, `undo` = 10, `redo` = 11, `cut` = 12, `copy` = 13, `paste` = 14, `paste_and_match_style` = 15, `delete` = 16, `select_all` = 17, `minimize` = 18, `zoom` = 19, `fullscreen` = 20, `bring_all_to_front` = 21
- **MessageBoxKind**, enum (u32): `info` = 0, `warning` = 1, `error` = 2, `question` = 3
- **Modifiers**, flags (u32 bit mask): `shift` = 0x1, `ctrl` = 0x2, `alt` = 0x4, `meta` = 0x8, `primary` = 0x10, `caps_lock` = 0x20, `num_lock` = 0x40
- **MouseButton**, enum (u32): `none` = 0, `primary` = 1, `secondary` = 2, `middle` = 3, `back` = 4, `forward` = 5, `pen_eraser` = 6
- **NodeType**, enum (u32): `window` = 1, `box` = 2, `text` = 3, `image` = 4, `path` = 5, `canvas` = 6, `input` = 7, `scroll` = 8, `overlay` = 9, `menu` = 10, `menu_item` = 11, `tray` = 12, `template_instance` = 13, `app` = 14
- **ObjectFit**, enum (u32): `fill` = 0, `contain` = 1, `cover` = 2, `none` = 3, `scale_down` = 4
- **Overflow**, enum (u32): `visible` = 0, `clip` = 1
- **OverlayKind**, enum (u32): `popover` = 0, `menu` = 1, `tooltip` = 2, `dialog` = 3, `toast` = 4, `sheet` = 5
- **OverlaySurface**, enum (u32): `auto` = 0, `in_window` = 1, `os_window` = 2
- **Overscroll**, enum (u32): `auto` = 0, `bounce` = 1, `none` = 2
- **PixelFormat**, enum (u32): `rgba8_srgb` = 0, `bgra8_srgb` = 1, `rgba8_srgb_premul` = 2, `r8_alpha` = 3
- **Placement**, enum (u32): `bottom_start` = 0, `bottom` = 1, `bottom_end` = 2, `top_start` = 3, `top` = 4, `top_end` = 5, `left_start` = 6, `left` = 7, `left_end` = 8, `right_start` = 9, `right` = 10, `right_end` = 11, `center` = 12, `cursor` = 13
- **Platform**, enum (u32): `headless` = 0, `windows` = 1, `macos` = 2, `linux_wayland` = 3, `linux_x11` = 4, `android` = 5, `ios` = 6, `web_canvas` = 7, `web_dom` = 8
- **PointerEvents**, enum (u32): `auto` = 0, `none` = 1, `children_only` = 2
- **PointerType**, enum (u32): `mouse` = 0, `touch` = 1, `pen` = 2
- **Position**, enum (u32): `relative` = 0, `absolute` = 1
- **QueryKind**, enum (u32): `node_rect` = 1, `node_content_size` = 2, `text_measure` = 3, `text_hit_test` = 4, `text_caret_rect` = 5, `scroll_state` = 6, `hit_test` = 7, `node_state` = 8, `clipboard_read` = 9, `clipboard_formats` = 10, `window_geometry` = 11, `monitors` = 12, `system_settings` = 13, `capabilities` = 14, `font_families` = 15, `template_info` = 16, `a11y_snapshot` = 17, `property_value` = 18
- **QueryStatus**, enum (u32): `ok` = 0, `not_found` = 1, `unsupported` = 2, `denied` = 3, `failed` = 4, `cancelled` = 5
- **Renderer**, enum (u32): `auto` = 0, `gpu` = 1, `software` = 2
- **ResourceFlags**, flags (u32 bit mask): `data_is_path` = 0x1, `data_is_url` = 0x2, `shader_animated` = 0x4, `shader_backdrop` = 0x8, `premultiplied` = 0x10, `no_shaders` = 0x20
- **ResourceKind**, enum (u32): `image` = 1, `svg` = 2, `font` = 3, `shader` = 4, `keyframes` = 5, `path` = 6, `template` = 7, `style` = 8, `cursor_image` = 9
- **Role**, enum (u32): `none` = 0, `generic` = 1, `group` = 2, `region` = 3, `button` = 4, `toggle_button` = 5, `link` = 6, `checkbox` = 7, `radio` = 8, `radio_group` = 9, `switch` = 10, `slider` = 11, `spin_button` = 12, `progress_bar` = 13, `meter` = 14, `text_input` = 15, `search_input` = 16, `password_input` = 17, `combo_box` = 18, `list_box` = 19, `option` = 20, `list` = 21, `list_item` = 22, `tree` = 23, `tree_item` = 24, `grid` = 25, `table` = 26, `row` = 27, `cell` = 28, `column_header` = 29, `row_header` = 30, `tab_list` = 31, `tab` = 32, `tab_panel` = 33, `menu` = 34, `menu_bar` = 35, `menu_item` = 36, `menu_item_checkbox` = 37, `menu_item_radio` = 38, `toolbar` = 39, `status` = 40, `alert` = 41, `log` = 42, `timer` = 43, `dialog` = 44, `alert_dialog` = 45, `tooltip` = 46, `heading` = 47, `paragraph` = 48, `label` = 49, `image` = 50, `figure` = 51, `separator` = 52, `splitter` = 53, `scroll_view` = 54, `navigation` = 55, `main` = 56, `banner` = 57, `content_info` = 58, `complementary` = 59, `search` = 60, `form` = 61, `title_bar` = 62, `window` = 63, `document` = 64, `application` = 65, `canvas` = 66
- **ScrollAlign**, enum (u32): `nearest` = 0, `start` = 1, `center` = 2, `end` = 3
- **ScrollAxis**, enum (u32): `vertical` = 0, `horizontal` = 1, `both` = 2
- **ScrollBehavior**, enum (u32): `instant` = 0, `smooth` = 1
- **ScrollSnap**, enum (u32): `none` = 0, `start` = 1, `center` = 2, `end` = 3
- **Scrollbar**, enum (u32): `auto` = 0, `always` = 1, `never` = 2, `overlay` = 3
- **SelectionMode**, enum (u32): Selection mode of the native component DataGrid (spec 21.5). `none` = 0, `single` = 1, `multiple` = 2
- **Severity**, enum (u32): `info` = 0, `warning` = 1, `error` = 2
- **StateMask**, flags (u32 bit mask): States for property state variants (field b of SET, SET_DATA, RESET). `hover` = 0x1, `pressed` = 0x2, `focus` = 0x4, `focus_visible` = 0x8, `disabled` = 0x10, `selected` = 0x20, `checked` = 0x40, `expanded` = 0x80, `invalid` = 0x100, `drag_over` = 0x200, `focus_within` = 0x400, `read_only` = 0x800
- **Sticky**, enum (u32): `none` = 0, `top` = 1, `bottom` = 2, `left` = 3, `right` = 4
- **StrokeCap**, enum (u32): `butt` = 0, `round` = 1, `square` = 2
- **StrokeJoin**, enum (u32): `miter` = 0, `round` = 1, `bevel` = 2
- **SurfaceKind**, enum (u32): `win32_hwnd` = 1, `appkit_nsview` = 2, `uikit_uiview` = 3, `x11_window` = 4, `wayland_surface` = 5, `android_native_window` = 6, `web_canvas_id` = 7
- **TaskbarState**, enum (u32): `none` = 0, `normal` = 1, `paused` = 2, `error` = 3, `indeterminate` = 4
- **TextAlign**, enum (u32): `start` = 0, `end` = 1, `left` = 2, `right` = 3, `center` = 4, `justify` = 5
- **TextDecoration**, flags (u32 bit mask): `underline` = 0x1, `line_through` = 0x2, `overline` = 0x4
- **TextOverflow**, enum (u32): `clip` = 0, `ellipsis` = 1
- **TextWrap**, enum (u32): `wrap` = 0, `nowrap` = 1, `balance` = 2
- **Titlebar**, enum (u32): `native` = 0, `extended` = 1, `hidden` = 2
- **TrayEventKind**, enum (u32): `click` = 0, `double_click` = 1, `context_click` = 2
- **Unit**, enum (u32): Unit of a length value. `px` = 0, `percent` = 1, `auto` = 2, `fr` = 3, `min_content` = 4, `max_content` = 5, `none` = 6, `em` = 7
- **WheelDeltaMode**, enum (u32): `pixel` = 0, `line` = 1, `page` = 2
- **WindowAction**, enum (u32): `show` = 0, `hide` = 1, `close` = 2, `focus` = 3, `minimize` = 4, `maximize` = 5, `restore` = 6, `enter_fullscreen` = 7, `exit_fullscreen` = 8, `center` = 9, `request_attention` = 10, `begin_move` = 11
- **WindowKind**, enum (u32): `normal` = 0, `utility` = 1, `dialog` = 2, `splash` = 3
- **WindowRole**, enum (u32): `none` = 0, `drag` = 1, `no_drag` = 2, `caption_minimize` = 3, `caption_maximize` = 4, `caption_close` = 5, `caption_menu` = 6
- **WindowState**, enum (u32): `normal` = 0, `minimized` = 1, `maximized` = 2, `fullscreen` = 3
- **WindowTheme**, enum (u32): `system` = 0, `light` = 1, `dark` = 2

<!-- /GENERATED:enums -->
