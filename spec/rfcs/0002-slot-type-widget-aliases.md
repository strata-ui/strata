# RFC 0002: Scroll slots, widget aliases and `VirtualList.first_index`

| Field    | Value                                                                                    |
| -------- | ---------------------------------------------------------------------------------------- |
| Status   | draft                                                                                    |
| Decision | none yet (decision log entry on acceptance)                                              |
| Affects  | template language (spec 21.1), standard widgets and manifest (spec 21.4), style packages |

## Motivation

Spec 21.4 makes `VirtualList` a "template on `scroll`" with the parameters `count` and `estimated_size`, but the template language cannot express it:

- A slot placeholder `node "slot"` "behaves like a `box`" (spec 21.1). The app's rows are the slot's children, so they can never be the children of a virtual `scroll` (spec 11.9) inside the template.
- Spec 11.9 has the app set `virtual_first_index` on the scroll node. Inside a template that node is internal, and the app reaches it only through a parameter. Spec 21.4 lists none, so each style would have to invent its own (from `0xC000` on), and the generated cross-style API could not drive a `VirtualList`.

Spec 21.4 also gives some widgets two names (`Collapsible` / `Accordion`, `NavigationList` / `Sidebar`), but the manifest `widgets.kdl` has no way to say so. The core's `DataGrid` (spec 21.5) already needs its slot `rows` to be a virtual `scroll`, which the kernel special-cased by template name.

## Design

- **Slot type (spec 21.1).** `node "slot"` takes an optional `type`: `box` (the default, as today) or `scroll`. The placeholder is a node of that type and takes that type's properties, for example `virtual_count`. Any other value is a compile error. The `strata:DataGrid` template's slot is always a `scroll` and takes no `type`.
- **`VirtualList.first_index` (spec 21.4).** `VirtualList` gets a third fixed parameter `first_index` (`u32`, default 0, ID `0x84C2` after `count` `0x84C0` and `estimated_size` `0x84C1`): the row shown by the first child of slot `items`, bound to `virtual_first_index` like the `DataGrid`'s `first_index` (spec 21.5).
- **Manifest alias (spec 21.4, 22.1).** `widget "Name" file="..." alias="Other"` gives a widget its second name. Every name and alias names exactly one widget of the manifest; a duplicate is an error at the position of the repeating `widget` line. The core records the alias only; generators and bindings register the template under both names.

The spec text of this change is part of the merge request that implements it (`spec/21-templates-widgets.md`, 21.1 elements table and 21.4).

## Impact

- **Schema:** none. No ID, type or default value of `schema/strata.schema.toml` changes; the widget parameter IDs live in the style's templates (spec 21.4).
- **Style format:** additive. Existing templates and manifests stay valid; `type` and `alias` are new optional settings. Every official style MUST provide `VirtualList.first_index` with ID `0x84C2`.
- **Bindings:** generators emit `first_index` for `VirtualList` and a second name for aliased widgets.
- **Conformance tests:** `interaction/standard-widgets-3` (VirtualList `VISIBLE_RANGE` and `first_index`), unit tests of the template compiler (slot `type`, DataGrid slot) and of the manifest parser (`alias`, duplicates).

## Alternatives

- **A style-specific parameter for `first_index` (`0xC013`).** Rejected: spec 21.4 lets other official styles omit or renumber it, so cross-style code could not use a `VirtualList`.
- **A `scroll` element around a `box` slot.** Rejected: the rows would be children of the `box`, not of the virtual `scroll`, so spec 11.9's per-child virtualization would not apply.
- **Register aliased widgets twice in the manifest.** Rejected: two entries with the same file would read as two widgets with the same parameter IDs, and the unique-ID check across widgets could not hold.
