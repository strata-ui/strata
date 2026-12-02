# 09 Queries

Some information is only known to the core: the size of a text, the position of a node after layout, the content of the clipboard. For this there is the command `QUERY`. The answer arrives asynchronously as the event `QUERY_RESULT` (D-005).

## 9.1 Sequence

1. The app chooses a request ID (`b`), writes `QUERY` with a `QueryKind` in `a` and arguments in `v` into a batch and submits it.
2. The core answers the query
   - **without layout dependency** ("after layout: no") immediately when the command is applied, i.e. with the state of all previous commands;
   - **with layout dependency** ("after layout: yes") after the layout of the same frame, i.e. with the state of **all** commands of that frame.
3. The answer `QUERY_RESULT` carries the same request ID in `b`, the status in `a`, the `QueryKind` in `sub` and the result in `v` or in the data area.
4. Every query receives exactly one answer. If the queried node is destroyed before, the status is `cancelled`.

Platform queries (`clipboard_read`, `monitors`) MAY take several frames. On the web, `clipboard_read` needs a user gesture; without one the status is `denied`.

## 9.2 Synchronous waiting in bindings

Bindings MAY offer a seemingly synchronous convenience function (e.g. `await ui.measure_text(...)` in Python or TypeScript). It MUST send `QUERY` internally and call `strata_frame` with `timeout_ms = 0` until the answer arrives. Other events arriving in the meantime MUST be buffered and delivered normally later. A blocking variant MUST NOT be offered on the UI thread if it drops events.

## 9.3 Query kinds

<!-- GENERATED:queries -->

| Value | QueryKind | node | Arguments (v) | Result | After layout |
| --- | --- | --- | --- | --- | --- |
| 1 | `node_rect` | node | none | v: rect in window coordinates (after layout, without transform) | yes |
| 2 | `node_content_size` | node | f32[0] available width (inf allowed) | v: f32[0] min-content width, f32[1] max-content width, f32[2] height at the available width | yes |
| 3 | `text_measure` | node with text style | f32[0] maximum width, u32[2..3] DataRef to UTF-8 text in the request buffer | v: f32[0] width, f32[1] height, f32[2] first baseline, u32[3] line count | no |
| 4 | `text_hit_test` | text or input | f32[0..1] local position | v: u32[0] code point index, u32[1] 0 = before, 1 = after the character | yes |
| 5 | `text_caret_rect` | text or input | u32[0] code point index | v: rect, local | yes |
| 6 | `scroll_state` | scroll | none | v: f32[0..1] position, f32[2..3] maximum | yes |
| 7 | `hit_test` | window | f32[0..1] window position | v: u32[0] topmost interactive node or 0 | yes |
| 8 | `node_state` | node | none | v: u32[0] StateMask | no |
| 9 | `clipboard_read` | 0 | u32[0] ClipboardFormat, u32[2..3] DataRef to MIME type for custom | data: content | no |
| 10 | `clipboard_formats` | 0 | none | data: FormatList | no |
| 11 | `window_geometry` | window | none | data: opaque geometry blob for saving | no |
| 12 | `monitors` | 0 | none | data: MonitorList | no |
| 13 | `system_settings` | 0 | none | data: SystemSettings | no |
| 14 | `capabilities` | 0 | none | data: Capabilities | no |
| 15 | `font_families` | 0 | none | data: StringList | no |
| 16 | `template_info` | template resource | none | data: ParamList | no |
| 17 | `a11y_snapshot` | node (subtree) | none | data: UTF-8 JSON of the semantics tree | yes |
| 18 | `property_value` | node | u32[0] property ID | v: effective fixed-size value; data for variable length | no |

<!-- /GENERATED:queries -->

## 9.4 Example

Measuring a text before positioning a tooltip:

```
QUERY  node=17 (text node with the desired style)  a=text_measure  b=4711
       v.f32[0] = 240.0 (maximum width)
       v.u32[2..3] = DataRef to "Migrating mods"
...
QUERY_RESULT  sub=text_measure  node=17  a=ok  b=4711
       v = (112.5, 20.0, 15.0, 1)   width, height, baseline, lines
```
