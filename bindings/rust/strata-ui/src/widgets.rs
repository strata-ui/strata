//! Typed constructors for the standard widgets of Strata Standard (spec 21.4) and the themed
//! [`text`] of `strata-ui`. Each is an [`Element::widget`] with its main parameters set;
//! further parameters go through [`Element::param`], children through [`Element::child`] and
//! [`Element::slot`], events through [`Element::on_activate`], [`Element::on_toggle`],
//! [`Element::on_value`], [`Element::on_param`] and [`Element::on_dismiss`].

use crate::element::Element;

/// `Button` with a label that sends `msg` when activated (`ACTIVATE`). `variant`: primary,
/// secondary (default), ghost, danger; `size`: sm, md, lg; `disabled`.
pub fn button<M: Clone + 'static>(label: &str, msg: M) -> Element<M> {
    Element::widget("Button")
        .param("label", label)
        .on_activate(msg)
}

/// `IconButton` with an icon (an image or svg resource) and its accessible label.
pub fn icon_button<M: Clone + 'static>(icon: u32, label: &str, msg: M) -> Element<M> {
    Element::widget("IconButton")
        .param("icon", icon)
        .param("label", label)
        .on_activate(msg)
}

/// `ToggleButton`; [`Element::on_toggle`] hears `checked` change.
pub fn toggle_button<M: 'static>(label: &str, checked: bool) -> Element<M> {
    Element::widget("ToggleButton")
        .param("label", label)
        .param("checked", checked)
}

/// `Checkbox`; [`Element::on_toggle`] hears `checked` change; `mixed` shows the third state.
pub fn checkbox<M: 'static>(label: &str, checked: bool) -> Element<M> {
    Element::widget("Checkbox")
        .param("label", label)
        .param("checked", checked)
}

/// `Switch`; [`Element::on_toggle`] hears `checked` change.
pub fn switch<M: 'static>(label: &str, checked: bool) -> Element<M> {
    Element::widget("Switch")
        .param("label", label)
        .param("checked", checked)
}

/// `RadioGroup` with the selected `value`; its [`radio`] children go into slot `items`,
/// [`Element::on_value`] hears the selection change. `orientation`: vertical, horizontal.
pub fn radio_group<M: 'static>(value: &str) -> Element<M> {
    Element::widget("RadioGroup").param("value", value)
}

/// `Radio`, an entry of a [`radio_group`] that selects `value`.
pub fn radio<M: 'static>(label: &str, value: &str) -> Element<M> {
    Element::widget("Radio")
        .param("label", label)
        .param("value", value)
}

/// `Slider` from `min` to `max`; [`Element::on_value`] hears `value` (`f32`) change. `step`
/// (0: continuous), `orientation`.
pub fn slider<M: 'static>(value: f32, min: f32, max: f32) -> Element<M> {
    Element::widget("Slider")
        .param("value", value)
        .param("min", min)
        .param("max", max)
}

/// `ProgressBar` from 0 to 1; NaN is indeterminate. `label`, `show_value`.
pub fn progress_bar<M: 'static>(value: f32) -> Element<M> {
    Element::widget("ProgressBar").param("value", value)
}

/// `Spinner`; `size`: sm, md, lg.
pub fn spinner<M: 'static>() -> Element<M> {
    Element::widget("Spinner")
}

/// `TextField` with a label; [`Element::on_value`] hears the text (`String`),
/// [`Element::on_submit`] Enter. `placeholder`, `kind` (`ids::input_kind`), `error`,
/// `help`, `leading_icon`, slot `trailing`.
pub fn text_field<M: 'static>(label: &str, value: &str) -> Element<M> {
    Element::widget("TextField")
        .param("label", label)
        .param("value", value)
}

/// `TextArea` with a label; like [`text_field`], plus `rows`.
pub fn text_area<M: 'static>(label: &str, value: &str) -> Element<M> {
    Element::widget("TextArea")
        .param("label", label)
        .param("value", value)
}

/// `SearchField`; [`Element::on_value`] hears the text, [`Element::on_submit`] Enter.
pub fn search_field<M: 'static>(value: &str) -> Element<M> {
    Element::widget("SearchField").param("value", value)
}

/// `NumberField`; [`Element::on_value`] hears `value` (`f32`). `min`, `max`, `step`,
/// `decimals`.
pub fn number_field<M: 'static>(value: f32) -> Element<M> {
    Element::widget("NumberField").param("value", value)
}

/// `Badge`; `tone`: neutral, accent, success, warning, danger.
pub fn badge<M: 'static>(label: &str) -> Element<M> {
    Element::widget("Badge").param("label", label)
}

/// `Tag`; `tone`, `removable` (its remove button sends `ACTIVATE`).
pub fn tag<M: 'static>(label: &str) -> Element<M> {
    Element::widget("Tag").param("label", label)
}

/// `Card` with a title; children go into slot `content`, buttons into slot `actions`.
pub fn card<M: 'static>(title: &str) -> Element<M> {
    Element::widget("Card").param("title", title)
}

/// `Divider`; `orientation`: horizontal (default), vertical.
pub fn divider<M: 'static>() -> Element<M> {
    Element::widget("Divider")
}

/// `Link` that sends `msg` when activated; `href` is for the app, the core opens nothing.
pub fn link<M: Clone + 'static>(label: &str, href: &str, msg: M) -> Element<M> {
    Element::widget("Link")
        .param("label", label)
        .param("href", href)
        .on_activate(msg)
}

/// `Collapsible` (alias `Accordion`); children go into slot `content`,
/// `on_param("expanded", ...)` hears it open and close.
pub fn collapsible<M: 'static>(title: &str, expanded: bool) -> Element<M> {
    Element::widget("Collapsible")
        .param("title", title)
        .param("expanded", expanded)
}

/// `Tabs` with the selected `value`; [`tab`] children go into slot `tabs` (the first),
/// the content into slot `panel`; [`Element::on_value`] hears the selection change.
pub fn tabs<M: 'static>(value: &str) -> Element<M> {
    Element::widget("Tabs").param("value", value)
}

/// `Tab`, an entry of [`tabs`] or [`navigation_list`] that selects `value`.
pub fn tab<M: 'static>(label: &str, value: &str) -> Element<M> {
    Element::widget("Tab")
        .param("label", label)
        .param("value", value)
}

/// `Tooltip` showing `text` for `target` (slot `target`); `placement`
/// (`ids::placement`).
pub fn tooltip<M: 'static>(text: &str, target: Element<M>) -> Element<M> {
    Element::widget("Tooltip")
        .param("text", text)
        .slot("target", target)
}

/// `Popover`; children go into slot `content`; [`Element::on_dismiss`] hears it close.
pub fn popover<M: 'static>(open: bool) -> Element<M> {
    Element::widget("Popover").param("open", open)
}

/// `Dialog` (modal); children go into slot `content`, buttons into slot `actions`;
/// [`Element::on_dismiss`] hears Escape close it.
pub fn dialog<M: 'static>(title: &str, open: bool) -> Element<M> {
    Element::widget("Dialog")
        .param("title", title)
        .param("open", open)
}

/// `Toast`; `tone`, `action_label` (its button sends `ACTIVATE`), `duration_ms`;
/// [`Element::on_dismiss`] hears it close.
pub fn toast<M: 'static>(message: &str, open: bool) -> Element<M> {
    Element::widget("Toast")
        .param("message", message)
        .param("open", open)
}

/// `Avatar` with initials; `image` takes an image resource.
pub fn avatar<M: 'static>(initials: &str) -> Element<M> {
    Element::widget("Avatar").param("initials", initials)
}

/// `Toolbar`; children go into slot `items`, arrow keys move between them.
pub fn toolbar<M: 'static>() -> Element<M> {
    Element::widget("Toolbar")
}

/// `StatusBar`; children go into slot `leading` (the first) or `trailing`.
pub fn status_bar<M: 'static>() -> Element<M> {
    Element::widget("StatusBar")
}

/// `NavigationList` (alias `Sidebar`) with the selected `value`; choices such as [`tab`]
/// go into slot `items`; [`Element::on_value`] hears the selection change.
pub fn navigation_list<M: 'static>(value: &str) -> Element<M> {
    Element::widget("NavigationList").param("value", value)
}

/// `Splitter` sharing its space at `ratio` (0..1) between slot `first` and slot `second`;
/// `on_param("ratio", ...)` hears a drag of the handle. `min`, `max`, `orientation`.
pub fn splitter<M: 'static>(ratio: f32, first: Element<M>, second: Element<M>) -> Element<M> {
    Element::widget("Splitter")
        .param("ratio", ratio)
        .slot("first", first)
        .slot("second", second)
}

/// `VirtualList` of `count` rows; the app provides the rows of the range `VISIBLE_RANGE`
/// reports in slot `items` and sets `first_index`; `estimated_size`.
pub fn virtual_list<M: 'static>(count: u32) -> Element<M> {
    Element::widget("VirtualList").param("count", count)
}

/// `Image` widget showing an image resource; `fit` (`ids::object_fit`), `alt`.
pub fn image<M: 'static>(source: u32, alt: &str) -> Element<M> {
    Element::widget("Image")
        .param("source", source)
        .param("alt", alt)
}

/// `Text`, the themed text of `strata-ui` (its own template, not a widget of spec 21.4): text
/// in the type scale and text color of the active style and mode, drawn again when either
/// changes. `variant`: body (default), body-strong, label, caption, code, heading, title,
/// display; `tone`: primary (default), secondary, disabled, accent, success, warning, danger.
/// Color and font properties the app sets on it win. A [`label`](crate::label) is a plain
/// `text` node with the schema's defaults instead (spec 07.1: black, 14 px `system-ui`).
pub fn text<M: 'static>(content: &str) -> Element<M> {
    Element::widget("Text").param("text", content)
}

/// [`text`] as a heading (role `heading`, `heading_level` = `level`): level 1 in
/// `type/display`, 2 in `type/title`, 3 to 6 in `type/heading`. `level` is clamped to 1..=6,
/// the range of the schema's `heading_level`.
pub fn heading<M: 'static>(level: u8, content: &str) -> Element<M> {
    let level = level.clamp(1, 6);
    let variant = match level {
        1 => "display",
        2 => "title",
        _ => "heading",
    };
    text(content)
        .param("variant", variant)
        .param("level", u32::from(level))
}

/// [`text`] in `type/caption` and the secondary text color.
pub fn caption<M: 'static>(content: &str) -> Element<M> {
    text(content)
        .param("variant", "caption")
        .param("tone", "secondary")
}
