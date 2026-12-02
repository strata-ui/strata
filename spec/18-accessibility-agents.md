# 18 Accessibility and agents

Because the core knows no widgets, accessibility comes from semantic properties (`role`, `label`, states, actions). From these the core builds a **semantics tree**. Screen readers, voice control, test tools and AI agents all use it alike.

## 18.1 Semantics tree

A node appears in the semantics tree when it is visible and attached, `a11y_hidden` is not set (not on ancestors either), and at least one of these holds:

- `role` is neither `generic` nor `none`,
- it has an accessible name (18.2),
- it is focusable, `activatable`, or an `input`, `scroll` or `text` with content,
- it is a `window` or an open `overlay`.

Other nodes are skipped; their children hang from the nearest included ancestor. `role none` removes only the node itself, not its children. Template instances appear with the role of their template; internal nodes only when the template explicitly exposes them.

## 18.2 Accessible name and description

Name, in this order:

1. Text of the node from `labelled_by`
2. `label`
3. For the roles `button`, `toggle_button`, `link`, `checkbox`, `radio`, `switch`, `tab`, `menu_item*`, `option`, `tree_item`, `list_item`, `cell`, `column_header`, `row_header`, `heading`, `tooltip`: the combined text of all descendants
4. For `input`: `placeholder`
5. `title` for windows

Description: text from `described_by`, otherwise `description`.

## 18.3 States, values, actions

- States come from `disabled`, `selected`, `checked` (including `mixed`), `expanded`, `invalid`, `read_only`, focus, and visibility within the scroll area.
- Values: `value_now`, `value_min`, `value_max`, `value_text`; for `input`, the content (except `password`) together with selection and caret through the platform's text interfaces.
- Actions: `click` for `activatable` (leads to `ACTIVATE` with source `a11y`), `focus` for focusable nodes (performed by the core itself), `scroll_into_view` (core), scrolling for `scroll` (core), further actions from `a11y_actions` (lead to `A11Y_ACTION`).
- `live_region` makes changes of text and name be announced.
- Relations: `labelled_by`, `described_by`, `controls`; `heading_level`; `lang`.

## 18.4 Platform connection

The core translates the semantics tree through AccessKit into the platform interface: UI Automation (Windows), NSAccessibility (macOS), AT-SPI (Linux), the Android accessibility API, and on the web into a hidden DOM tree with ARIA attributes ([20](20-transport-web.md)). Updates MUST be incremental and happen at the latest with the frame in which the change becomes visible.

The roles of the enum `Role` map to the AccessKit roles of the same name; landmarks (`navigation`, `main`, `banner`, `content_info`, `complementary`, `search`, `form`) map to the platform's landmark roles.

## 18.5 High contrast and scaling

- In system high contrast mode (Windows) or with "Increase contrast", `SYSTEM_SETTINGS` reports the contrast. Styles MUST offer their own modes for this ([22](22-styles-themes.md)).
- Text scaling: see [17](17-platform.md).
- Focus rings must be visible with every style; the lint check `LINT_FOCUS_UNREACHABLE` and the conformance tests of the standard templates verify this.

## 18.6 Lint checks

In debug mode or with `DEBUG_SET` bit 2, the core reports diagnostics with codes from 100 on ([24](24-errors-diagnostics.md)): missing role or missing name on interactive nodes, too little text contrast (WCAG 2.2, AA), too small hit areas (below 24 × 24 px), unreachable focusable nodes. Each lint message is produced only once per node until the node changes.

## 18.7 Agent endpoint

Every Strata app can offer its semantics tree through a local endpoint. Agents (AI assistants, test automation) can read and operate the app through it without analyzing screenshots.

**Activation.** Controlled by `agent_access` on the app node:

| Value | Meaning |
| --- | --- |
| `false` (default) | no endpoint |
| `mixed` | endpoint active; for every new connection the core shows a native dialog "Program X wants to control this app" with Allow and Deny. The permission lasts until the connection ends. |
| `true` | endpoint active without asking (intended only for development and tests) |

**Transport.** Unix domain socket (permissions 0600) or a named pipe restricted to the current user. Path: `$XDG_RUNTIME_DIR/strata/<app_id>-<pid>.sock`, `~/Library/Caches/strata/<app_id>-<pid>.sock` or `\\.\pipe\strata-<app_id>-<pid>`. Network access is excluded.

**Protocol.** JSON-RPC 2.0, one message per line (UTF-8, separated by newlines).

| Method | Parameters | Result |
| --- | --- | --- |
| `strata.hello` | `{ "client": "Name", "version": "..." }` | app name, app ID, protocol version, windows |
| `tree.get` | `{ "root": id?, "depth": n? }` | semantics tree as JSON (role, name, description, value, states, actions, rectangle, `test_id`) |
| `tree.find` | `{ "role": ..., "name": ..., "test_id": ... }` | matching nodes |
| `node.action` | `{ "id": id, "action": "click" \| "focus" \| "increment" \| ... }` | success or error |
| `node.set_text` | `{ "id": id, "text": "..." }` | replaces the content of an `input` (like user input, with `TEXT_CHANGED`) |
| `node.set_value` | `{ "id": id, "value": number }` | for sliders and similar (`A11Y_ACTION` with `set_value`) |
| `keys.send` | `{ "chord": "primary+s" }` | simulates a keyboard shortcut in the active window |
| `tree.subscribe` | `{ }` | notifications `tree.changed` on changes |

Actions through the endpoint produce the same events as assistive technology, with source `agent` for `ACTIVATE`. Password fields never reveal their content; `node.set_text` is only allowed for them with `agent_access true`.

**Note.** An MCP server that talks to this endpoint is planned as a separate tool ([27](27-testing-tools.md)), not as part of the core.
