# 21 Templates and widgets

The core knows no widgets. Still, nobody should have to build a button from primitives. Widgets therefore come in three tiers, each written **once** and available in every language:

| Tier | Content | Written in |
| --- | --- | --- |
| 1 Templates | subtree with parameters, theme tokens, state variants and behavior | KDL (D-010) |
| 2 Native components | widgets with a lot of logic: `DataGrid` (table, list with columns, tree) | Rust in the core |
| 3 Generated API | classes or functions per widget in every language, with familiar signals | produced by the generator from the template manifests ([23](23-bindings.md)) |

## 21.1 Template files

A template file is a KDL document (KDL version 2) and is registered as a resource of kind `template`. It MAY contain several templates.

```kdl
strata-template version=1

template "Checkbox" {
    description "Checkbox with label"
    role "checkbox"
    param "checked" type="bool" default=#false id=0x8101
    param "label" type="string" default="" id=0x8102
    param "disabled" type="bool" default=#false id=0x8103
    behavior "focusable"
    behavior "toggle" param="checked"

    root {
        set flex_direction="row" align_items="center" gap_column="token(spacing/sm)"
        bind checked="checked" disabled="disabled" label="label"

        node "box" part="box" {
            set width="18px" height="18px" corner_radius="token(radius/sm)"
            set background_color="token(bg/surface)"
            set border_width="1px" border_color="token(border/strong)"
            set background_color="token(accent/default)" border_width="0px" when="checked"
            set background_color="token(bg/subtle)" border_color="token(border/default)" when="disabled"
            set outline_width="2px" outline_offset="2px" outline_color="token(focus/ring)" when="focus_visible"
            transition "background_color" duration=120 easing="standard"

            node "path" part="check" {
                set width="12px" height="12px" view_box="0 0 12 12"
                set path_data="M2.5 6.2L5 8.5L9.5 3.5"
                set stroke_color="token(text/on-accent)" stroke_width="1.8" stroke_cap="round" stroke_join="round"
                bind visible="checked"
            }
        }
        node "text" part="label" {
            set style="token(type/body)"
            bind text="label"
            set color="token(text/disabled)" when="disabled"
        }
    }
}
```

### Elements

| Element | Meaning |
| --- | --- |
| `strata-template version=1` | header; required as the first line |
| `template "Name"` | one template; the name is unique per style |
| `description`, `role` | description; semantic role of the instance |
| `param "name" type= default= id=` | parameter. Types: `f32`, `i32`, `u32`, `bool`, `color`, `length`, `vec2`, `vec4`, `string`, `resource`, `node`, `enum:<Name>`, `data:<Type>`. `id` (0x8000 to 0xFFFF) is required for standard templates, otherwise optional (the core then assigns it) |
| `slot "name"` | attachment point for the app's children; the first declared slot has index 0 |
| `behavior "name" ...` | behavior building block (21.3) |
| `root { ... }` | content of the instance itself (the instance behaves like a `box`) |
| `node "type" part="name" { ... }` | internal node; `part` makes it addressable for styles and behavior |
| `node "slot" name="default" type="box"` | placeholder: the slot's children are attached here. `type` is `box` (default) or `scroll`; the placeholder behaves like a node of that type and takes its properties ([RFC 0002](rfcs/0002-slot-type-widget-aliases.md)) |
| `node "template" use="Name"` | nested instance of another template |
| `overlay part="name" kind="menu" anchor="part"` | overlay belonging to the template (for menus, popups) |
| `set prop=value ... when="expression"` | fixed values; with `when` only under the condition |
| `bind prop="expression"` | value computed from parameters, evaluated again on change |
| `transition "prop" duration= easing= delay=` | transition for the property of the current node |

### Values

| Notation | Type |
| --- | --- |
| `8`, `0.5` | number |
| `"8px"`, `"50%"`, `"1.5em"`, `"1fr"`, `"auto"`, `"none"` | `length` |
| `"#RRGGBB"`, `"#RRGGBBAA"` | `color` |
| `"1 2"`, `"1 2 3 4"` | `vec2`, `vec4`, `rect` |
| `"row"`, `"center"` | enum value by name |
| `#true`, `#false` | `bool` |
| `"token(name)"` | theme token ([22](22-styles-themes.md)); for typography tokens, `style=` sets all font properties at once |

### Expressions (`when`, `bind`)

A small language without side effects:

- Identifiers: parameters, state names (`hover`, `pressed`, `focus`, `focus_visible`, `focus_within`, `disabled`, `selected`, `checked`, `expanded`, `invalid`, `read_only`, `drag_over`), `mode` (current theme mode as text) and `platform` (name from the enum `Platform`).
- Operators: `!`, `&&`, `||`, `==`, `!=`, `<`, `<=`, `>`, `>=`, `+`, `-`, `*`, `/`, `? :`, parentheses.
- Functions: `token(name)`, `icon(name)`, `mix(color, color, t)`, `alpha(color, a)`, `px(number)`, `percent(number)`, `min(a, b)`, `max(a, b)`, `clamp(x, a, b)`, `len(string)`, `format(string, ...)` with `{}` as the placeholder.

**Translation:** A `when` that only combines states with `&&` becomes a state variant ([07](07-properties.md)) and costs nothing at runtime. All other expressions become bindings that the core evaluates when parameters change (stage 3 of the pipeline, [10](10-frame-model.md)). States in bindings (e.g. `hover ? 1 : 0.5`) are allowed and are evaluated on state changes.

### Precedence

On an instance the app can set parameters (dynamic IDs) and normal properties (e.g. `flex_grow`, `margin_top`). For the instance itself, the app's values take precedence over the template's `set` and `bind`. The app cannot address internal nodes; only styles change them (through `part`).

### Errors

Compile errors produce `RESOURCE_FAILED` with the diagnostic `TEMPLATE_ERROR` and a message with line and column. A template is only usable after `TEMPLATE_REGISTERED`.

## 21.2 Instances

- `TEMPLATE_INSTANTIATE` creates a `template_instance` with the role from `role`.
- `APPEND` with `b` = slot index attaches children to a slot.
- Behavior that changes a parameter (e.g. `toggle`) sets it in the core and reports `VALUE_CHANGED` with the parameter ID in `a` and the new value in `v` (for type `string` or `data:*` as a DataRef in `v.u32[2..3]`). The app does not have to write the value back.
- When the app sets a parameter, no `VALUE_CHANGED` is produced.

## 21.3 Behavior building blocks

| Behavior | Parameters | Effect |
| --- | --- | --- |
| `focusable` | `order` (optional) | the instance is reachable with Tab |
| `press` | | the instance is `activatable`: click, Enter, Space, shortcut and assistive technology produce `ACTIVATE` |
| `toggle` | `param` (bool) | like `press`, and the parameter is toggled as well |
| `choice_group` | `param` (value of the group) | container of a choice group; focus group with arrow keys |
| `choice` | `value` (value of this entry), `group` (part or ancestor with `choice_group`) | triggering sets the group parameter to `value`; `checked` or `selected` is true when both are equal |
| `drag_value` | `param` (f32), `min`, `max`, `step`, `axis`, `track` (part) | dragging on the part sets the value proportionally; arrow keys ±`step`, Page keys ±10 × `step`, Home/End minimum/maximum; sets `value_now`, `value_min`, `value_max` |
| `increment` | `param`, `step`, `min`, `max`, `up` and `down` (parts) | step buttons and arrow keys, e.g. for number fields |
| `disclosure` | `param` (bool) | triggering expands or collapses; sets `expanded` |
| `overlay_trigger` | `overlay` (part), `mode` = `click`, `hover` or `press` | opens and closes a template overlay, sets `expanded` |
| `dismiss` | | triggering closes the enclosing overlay |
| `roving_focus` | `axis` | makes the instance a focus group (`focus_scope group`) |
| `text_field` | `part` (an `input`), `param` (string) | focus of the instance goes to the `input`; the parameter is connected with the `input`'s `value` in both directions; user input produces `VALUE_CHANGED` |
| `split` | `param` (f32, ratio 0..1), `handle` (part), `axis`, `min`, `max` | dragging the handle distributes space between two slots |
| `window_drag` | `role` = WindowRole | sets `window_role` for custom title bars |

Further behavior building blocks are added through the RFC process. Building blocks MUST NOT run arbitrary code.

## 21.4 Standard widgets

Every official style ([22](22-styles-themes.md)) MUST provide these templates with exactly these parameters and IDs. Beyond that, a style may have additional parameters (from `0xC000` on).

| Widget | Kind | Main parameters | Events |
| --- | --- | --- | --- |
| `Button` | template | `label`, `icon`, `variant` (primary, secondary, ghost, danger), `size`, `disabled` | `ACTIVATE` |
| `IconButton` | template | `icon`, `label` (accessible), `variant`, `toggled` | `ACTIVATE` |
| `ToggleButton` | template | `label`, `checked` | `VALUE_CHANGED` |
| `Checkbox` | template | `label`, `checked` (including mixed through `mixed`), `disabled` | `VALUE_CHANGED` |
| `Radio`, `RadioGroup` | template | `label`, `value`; group: `value`, `orientation` | `VALUE_CHANGED` on the group |
| `Switch` | template | `label`, `checked` | `VALUE_CHANGED` |
| `Slider` | template | `value`, `min`, `max`, `step`, `orientation` | `VALUE_CHANGED` |
| `ProgressBar` | template | `value` (NaN = indeterminate), `label`, `show_value` | none |
| `Spinner` | template | `size` | none |
| `TextField` | template | `value`, `label`, `placeholder`, `kind`, `error`, `help`, `leading_icon`, `trailing` (slot) | `VALUE_CHANGED`, `SUBMIT` |
| `TextArea` | template | like `TextField`, `rows` | `VALUE_CHANGED` |
| `NumberField` | template | `value`, `min`, `max`, `step`, `decimals` | `VALUE_CHANGED` |
| `SearchField` | template | `value`, `placeholder` | `VALUE_CHANGED`, `SUBMIT` |
| `Select` / `ComboBox` | template | `value`, `options` (data:StringList), `editable`, `placeholder` | `VALUE_CHANGED` |
| `Tabs`, `Tab` | template | `value`; tab: `label`, `value`, `icon` | `VALUE_CHANGED` on `Tabs` |
| `SegmentedControl` | template | `value`, `options` | `VALUE_CHANGED` |
| `Badge`, `Tag` | template | `label`, `tone` (neutral, accent, success, warning, danger), `removable` | `ACTIVATE` (remove) |
| `Tooltip` | template (overlay) | `text`, `placement` | none |
| `Popover` | template (overlay) | `open`, `placement`, slot `content` | `DISMISS` |
| `Menu`, `MenuItem`, `MenuBar`, `ContextMenu` | template based on `menu` nodes | like the `menu_item` properties | `MENU_ACTIVATED` |
| `Dialog` | template (overlay) | `open`, `title`, slots `content` and `actions` | `DISMISS` |
| `Toast` | template (overlay) | `message`, `tone`, `action_label`, `duration_ms` | `ACTIVATE`, `DISMISS` |
| `Card` | template | `title`, slots `content`, `actions` | none |
| `Divider` | template | `orientation` | none |
| `Collapsible` / `Accordion` | template | `title`, `expanded` | `VALUE_CHANGED` |
| `Splitter` | template | `ratio`, `orientation`, `min`, `max`, slots `first`, `second` | `VALUE_CHANGED` |
| `Toolbar`, `StatusBar` | template | slots | none |
| `TitleBar` | template | `title`, `icon`, slots `leading`, `center`, `trailing`; sets window roles and uses insets | none |
| `NavigationList` / `Sidebar` | template | `value`, slot `items` | `VALUE_CHANGED` |
| `VirtualList` | template on `scroll` | `count`, `estimated_size`, `first_index` (row shown by the first child of slot `items`, like `virtual_first_index`) | `VISIBLE_RANGE` |
| `DataGrid` | native component | see 21.5 | see 21.5 |
| `Link` | template | `label`, `href` | `ACTIVATE` |
| `Avatar` | template | `image`, `initials` | none |
| `Image` | template | `source`, `fit`, `alt` | none |
| `FileDropZone` | template | `formats`, `label` | `DROP` |
| `Breadcrumb` | template | `items` (data:StringList) | `ACTIVATE` with index |

The fixed parameter IDs of the standard widgets are in the manifest `widgets.kdl` of the standard style; the IDs are the same across all official styles. A widget with two names in the table (`Collapsible` / `Accordion`) is one template; the manifest gives the second name as `alias` (`widget "Collapsible" file="templates/collapsible.kdl" alias="Accordion"`). Every name and alias names exactly one widget of the manifest.

## 21.5 Native component `DataGrid`

`DataGrid` covers list with columns, table, tree and tree table. It is implemented in the core because column widths, sorting, multiple selection, keyboard navigation, tree expansion and virtualization must work identically in all languages. It is instantiated like a template (template name `strata:DataGrid`, provided by the core) and styled by the active style.

**Parameters**

| Parameter | Type | Meaning |
| --- | --- | --- |
| `columns` | `data:ColumnList` | columns: title, width, min/max, `sortable`, `resizable`, `reorderable`, alignment |
| `row_count` | `u32` | number of visible rows (for trees: expanded rows in display order) |
| `row_height` | `f32` | fixed row height, or 0 = variable |
| `selection_mode` | `enum` | none, single, multiple |
| `selection` | `data:IndexRanges` | selected rows |
| `focused_row` | `u32` | row with keyboard focus |
| `sort` | `vec2` | column index and direction (1 ascending, −1 descending, 0 none) |
| `tree` | `bool` | tree mode with indentation and expanders in the first column |
| `row_levels` | `data:U32Array` | level per visible row in tree mode (from `first_index` on) |
| `row_expandable` | `data:IndexRanges` | rows with children |
| `row_expanded` | `data:IndexRanges` | expanded rows |
| `first_index` | `u32` | row shown by the first child (like `virtual_first_index`) |

**Content.** As with virtual lists ([11](11-layout.md)), the component reports `VISIBLE_RANGE`. The app provides one row node per visible row in the slot `rows`, whose children are the cells in column order. The component sets widths, alignment, selection and focus state (`selected`, `focus_within`) and roles (`row`, `cell`, `tree_item`).

**Events** (all as `VALUE_CHANGED` with the respective parameter ID): `selection`, `focused_row`, `sort`, `row_expanded`, changed column widths and order (`columns`). Double click or Enter on a row produces `ACTIVATE` with `b` = row index. A context menu on a row produces `CONTEXT_MENU` on the row node.

**Keyboard.** Arrow keys, Home/End, Page keys, Shift for ranges, primary for single selection, primary+A for all, Space to toggle, right/left arrow to expand and collapse in tree mode. Typing jumps to the next loaded row whose first cell starts with the typed text. For rows that are not loaded, the app implements the search itself through `TEXT_INPUT` if needed.

The data types `ColumnList`, `IndexRanges` and `U32Array` are encoded as follows:

```
ColumnList: u32 count, then per column (40 bytes):
  DataRef title, f32 width, f32 min_width, f32 max_width,
  u32 flags (bit 0 sortable, 1 resizable, 2 reorderable, 3 hidden),
  u32 align (0 start, 1 center, 2 end), u32 id (from the app), u32 reserved[2]
IndexRanges: u32 count, then per range u32 start, u32 end (exclusive), ascending, non-overlapping
U32Array: u32 count, then u32 values
```

## 21.6 Generated API

Every style ships a manifest of its templates (name, parameters with types and IDs, slots, events). From it, the bindings generator produces widget classes per language ([23](23-bindings.md)):

```python
from strata.widgets import Checkbox, Button

backup = Checkbox(label="Create backup", checked=True)
backup.toggled.connect(lambda checked: print(checked))

start = Button(label="Start migration", variant="primary")
start.clicked.connect(run_migration)
```

```typescript
import { Checkbox, Button } from "@strata-ui/widgets";

const backup = Checkbox({ label: "Create backup", checked: true, onToggled: c => console.log(c) });
const start = Button({ label: "Start migration", variant: "primary", onClicked: runMigration });
```

A new template is therefore available in all languages after the next generator run, without anyone writing bindings by hand.
