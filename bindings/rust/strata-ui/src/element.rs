//! Elements: immutable descriptions of nodes, built fresh on every view.

use std::fmt;
use std::rc::Rc;

use strata_binding::Event;
use strata_binding::ids::{event_mask, event_type, flex_direction, node_type, prop, unit};

use crate::value::{FromParam, PropValue};
use crate::widget::ParamKind;

/// A stable key: siblings with the same key keep their node across views (spec 23.4).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// A number, e.g. a row ID.
    Int(u64),
    /// A name.
    Text(String),
}

impl From<u64> for Key {
    fn from(v: u64) -> Self {
        Self::Int(v)
    }
}

impl From<u32> for Key {
    fn from(v: u32) -> Self {
        Self::Int(u64::from(v))
    }
}

impl From<&str> for Key {
    fn from(v: &str) -> Self {
        Self::Text(v.to_owned())
    }
}

impl From<String> for Key {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}

pub(crate) type HandlerFn<M> = Rc<dyn Fn(&Event) -> Option<M>>;
pub(crate) type ParamFn<M> = Rc<dyn Fn(&PropValue) -> Option<M>>;

/// A `VALUE_CHANGED` handler of one parameter, with the parameter types its Rust type takes.
pub(crate) struct ParamHandler<M> {
    pub(crate) name: Rc<str>,
    pub(crate) f: ParamFn<M>,
    pub(crate) accepts: fn(ParamKind) -> bool,
    /// The Rust type, for the error.
    pub(crate) ty: &'static str,
}

/// One node of a description. `M` is the message type its handlers produce.
pub struct Element<M> {
    pub(crate) kind: u32,
    pub(crate) key: Option<Key>,
    /// Property, state variant, value; one entry per property and state.
    pub(crate) props: Vec<(u16, u32, PropValue)>,
    pub(crate) handlers: Vec<(u16, HandlerFn<M>)>,
    pub(crate) events: u32,
    pub(crate) children: Vec<Element<M>>,
    /// The template of a widget (spec 21.2); `kind` is then `template_instance`.
    pub(crate) widget: Option<Rc<str>>,
    /// Template parameters by name, typed when the template is known.
    pub(crate) params: Vec<(Rc<str>, PropValue)>,
    /// `VALUE_CHANGED` handlers by parameter name.
    pub(crate) param_handlers: Vec<ParamHandler<M>>,
    /// The slot of the parent widget this element goes into; `None` is the first slot.
    pub(crate) slot: Option<Rc<str>>,
}

impl<M> fmt::Debug for Element<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Element")
            .field("kind", &self.kind)
            .field("widget", &self.widget)
            .field("key", &self.key)
            .field("slot", &self.slot)
            .field("props", &self.props)
            .field("params", &self.params)
            .field(
                "handlers",
                &self.handlers.iter().map(|(e, _)| *e).collect::<Vec<_>>(),
            )
            .field(
                "param_handlers",
                &self
                    .param_handlers
                    .iter()
                    .map(|h| &h.name)
                    .collect::<Vec<_>>(),
            )
            .field("events", &self.events)
            .field("children", &self.children)
            .finish()
    }
}

impl<M: 'static> Element<M> {
    /// An element of a `NodeType` (`ids::node_type`).
    pub fn new(kind: u32) -> Self {
        Self {
            kind,
            key: None,
            props: Vec::new(),
            handlers: Vec::new(),
            events: 0,
            children: Vec::new(),
            widget: None,
            params: Vec::new(),
            param_handlers: Vec::new(),
            slot: None,
        }
    }

    /// An instance of the template widget `name` (spec 21.2), e.g. `"Button"`: a Strata
    /// Standard widget (spec 21.4) or one added with
    /// [`App::add_template`](crate::App::add_template). The app registers the template the
    /// first time a view uses it.
    pub fn widget(name: &str) -> Self {
        let mut e = Self::new(node_type::TEMPLATE_INSTANCE);
        e.widget = Some(Rc::from(name));
        e
    }

    /// The key that keeps this element's node when its siblings change.
    #[must_use]
    pub fn key(mut self, key: impl Into<Key>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Sets property `id` (`ids::prop`) in the base state.
    #[must_use]
    pub fn set(self, id: u16, value: PropValue) -> Self {
        self.set_in(0, id, value)
    }

    /// Sets property `id` for a state variant (spec 07.2; `ids::state`, 0 is the base).
    #[must_use]
    pub fn set_in(mut self, state: u32, id: u16, value: PropValue) -> Self {
        if let Some(entry) = self
            .props
            .iter_mut()
            .find(|(p, s, _)| *p == id && *s == state)
        {
            entry.2 = value;
        } else {
            self.props.push((id, state, value));
        }
        self
    }

    /// Sets the widget parameter `name` (spec 21.1). The value is checked against the type
    /// the core reports when the view is rendered: an unknown name or another type fails
    /// the render with [`Error::UnknownParam`](crate::Error::UnknownParam) or
    /// [`Error::ParamType`](crate::Error::ParamType). Integers convert to `f32` and a number
    /// to a `length` in px; `enum` parameters take the value (`ids::placement::TOP`).
    ///
    /// Like an `input`'s text (spec 23.4), a value a behavior changed (a toggled checkbox)
    /// is written again only when the description changes it.
    #[must_use]
    pub fn param(mut self, name: &str, value: impl Into<PropValue>) -> Self {
        let value = value.into();
        if let Some(entry) = self.params.iter_mut().find(|(p, _)| &**p == name) {
            entry.1 = value;
        } else {
            self.params.push((Rc::from(name), value));
        }
        self
    }

    /// A `length` property in px.
    #[must_use]
    pub fn px(self, id: u16, value: f32) -> Self {
        self.set(id, PropValue::Length(value, unit::PX))
    }

    /// An `f32` property.
    #[must_use]
    pub fn f32(self, id: u16, value: f32) -> Self {
        self.set(id, PropValue::F32(value))
    }

    /// A `u32`, `enum` or `flags` property.
    #[must_use]
    pub fn u32(self, id: u16, value: u32) -> Self {
        self.set(id, PropValue::U32(value))
    }

    /// A `bool` property.
    #[must_use]
    pub fn flag(self, id: u16, value: bool) -> Self {
        self.set(id, PropValue::Bool(value))
    }

    /// A `color` property (RGBA, 0..1).
    #[must_use]
    pub fn color(self, id: u16, value: [f32; 4]) -> Self {
        self.set(id, PropValue::F32x4(value))
    }

    /// A `string` property.
    #[must_use]
    pub fn text(self, id: u16, value: &str) -> Self {
        self.set(id, PropValue::Text(value.to_owned()))
    }

    /// `EventMask` bits the node reports in addition to those its handlers need.
    #[must_use]
    pub fn events(mut self, mask: u32) -> Self {
        self.events |= mask;
        self
    }

    /// A handler for event type `event` (`ids::event_type`); it may answer with a message.
    /// The `events` bit the event needs is set by itself.
    #[must_use]
    pub fn on(mut self, event: u16, handler: impl Fn(&Event) -> Option<M> + 'static) -> Self {
        self.handlers.retain(|(e, _)| *e != event);
        self.handlers.push((event, Rc::new(handler)));
        self
    }

    /// `msg` on `ACTIVATE` (pointer, keyboard, shortcut, assistive technology).
    #[must_use]
    pub fn on_activate(self, msg: M) -> Self
    where
        M: Clone,
    {
        self.on(event_type::ACTIVATE, move |_| Some(msg.clone()))
    }

    /// A handler for `VALUE_CHANGED` of widget parameter `name` (spec 21.2): a behavior
    /// changed it, `f` gets the new value as `T`. A `T` the parameter's type does not
    /// convert into ([`FromParam::accepts`]) fails the render with
    /// [`Error::ParamType`](crate::Error::ParamType).
    #[must_use]
    pub fn on_param<T: FromParam>(mut self, name: &str, f: impl Fn(T) -> M + 'static) -> Self {
        self.param_handlers.retain(|h| &*h.name != name);
        let handler: ParamFn<M> = Rc::new(move |v: &PropValue| T::from_param(v).map(&f));
        let ty = std::any::type_name::<T>();
        self.param_handlers.push(ParamHandler {
            name: Rc::from(name),
            f: handler,
            accepts: T::accepts,
            // `alloc::string::String` reads `String`
            ty: ty.rsplit("::").next().unwrap_or(ty),
        });
        self
    }

    /// [`Element::on_param`] for `checked` (`Checkbox`, `Switch`, `ToggleButton`).
    #[must_use]
    pub fn on_toggle(self, f: impl Fn(bool) -> M + 'static) -> Self {
        self.on_param("checked", f)
    }

    /// [`Element::on_param`] for `value` (`Slider`, `TextField`, `RadioGroup`, `Tabs`, ...).
    #[must_use]
    pub fn on_value<T: FromParam>(self, f: impl Fn(T) -> M + 'static) -> Self {
        self.on_param("value", f)
    }

    /// `msg` on `DISMISS`: an overlay (Dialog, Popover, Toast) was closed by the user.
    #[must_use]
    pub fn on_dismiss(self, msg: M) -> Self
    where
        M: Clone,
    {
        self.on(event_type::DISMISS, move |_| Some(msg.clone()))
    }

    /// `msg` on `SUBMIT`: Enter in a text field.
    #[must_use]
    pub fn on_submit(self, msg: M) -> Self
    where
        M: Clone,
    {
        self.on(event_type::SUBMIT, move |_| Some(msg.clone()))
    }

    /// `f` with the new text on `TEXT_CHANGED` (an `input`, or the `input` of a text field
    /// widget).
    #[must_use]
    pub fn on_text_changed(self, f: impl Fn(String) -> M + 'static) -> Self {
        self.on(event_type::TEXT_CHANGED, move |e: &Event| {
            let text = String::from_utf8_lossy(e.data.as_deref().unwrap_or_default());
            Some(f(text.into_owned()))
        })
    }

    /// Appends a child; in a widget it goes into the first slot.
    #[must_use]
    pub fn child(mut self, child: Self) -> Self {
        self.children.push(child);
        self
    }

    /// Appends children.
    #[must_use]
    pub fn children(mut self, children: impl IntoIterator<Item = Self>) -> Self {
        self.children.extend(children);
        self
    }

    /// Appends a child into the widget's slot `name` (spec 21.1, e.g. `"actions"` of a
    /// Card). An unknown slot fails the render with
    /// [`Error::UnknownSlot`](crate::Error::UnknownSlot).
    #[must_use]
    pub fn slot(mut self, name: &str, mut child: Self) -> Self {
        child.slot = Some(Rc::from(name));
        self.children.push(child);
        self
    }

    /// The same element with its messages (and its children's) turned into `N`.
    pub fn map<N: 'static>(self, f: impl Fn(M) -> N + 'static) -> Element<N> {
        self.map_rc(&(Rc::new(f) as Rc<dyn Fn(M) -> N>))
    }

    fn map_rc<N: 'static>(self, f: &Rc<dyn Fn(M) -> N>) -> Element<N> {
        let handlers = self
            .handlers
            .into_iter()
            .map(|(event, handler)| {
                let f = Rc::clone(f);
                let mapped: HandlerFn<N> = Rc::new(move |e: &Event| handler(e).map(|m| f(m)));
                (event, mapped)
            })
            .collect();
        let param_handlers = self
            .param_handlers
            .into_iter()
            .map(|h: ParamHandler<M>| {
                let f = Rc::clone(f);
                let handler = h.f;
                let mapped: ParamFn<N> = Rc::new(move |v: &PropValue| handler(v).map(|m| f(m)));
                ParamHandler {
                    name: h.name,
                    f: mapped,
                    accepts: h.accepts,
                    ty: h.ty,
                }
            })
            .collect();
        Element {
            kind: self.kind,
            key: self.key,
            props: self.props,
            handlers,
            events: self.events,
            children: self.children.into_iter().map(|c| c.map_rc(f)).collect(),
            widget: self.widget,
            params: self.params,
            param_handlers,
            slot: self.slot,
        }
    }

    /// The `events` bits this element needs: its own plus its handlers'.
    pub(crate) fn event_mask(&self) -> u32 {
        self.handlers
            .iter()
            .fold(self.events, |mask, (event, _)| mask | mask_of(*event))
    }
}

/// Spec 08: the `EventMask` bit an event type needs (the schema names the mask in the event's
/// description; the matching end events share it).
fn mask_of(event: u16) -> u32 {
    match event {
        event_type::POINTER_DOWN | event_type::POINTER_UP => event_mask::POINTER_BUTTONS,
        event_type::POINTER_MOVE => event_mask::POINTER_MOVE,
        event_type::POINTER_ENTER | event_type::POINTER_LEAVE => event_mask::HOVER,
        event_type::WHEEL => event_mask::WHEEL,
        event_type::CLICK => event_mask::CLICK,
        event_type::CONTEXT_MENU => event_mask::CONTEXT_MENU,
        event_type::PINCH | event_type::ROTATE => event_mask::GESTURES,
        event_type::KEY_DOWN | event_type::KEY_UP => event_mask::KEYS,
        event_type::TEXT_INPUT => event_mask::TEXT_INPUT,
        event_type::FOCUS | event_type::BLUR => event_mask::FOCUS,
        event_type::SCROLL => event_mask::SCROLL,
        event_type::LAYOUT => event_mask::LAYOUT,
        _ => 0,
    }
}

// --- primitives with accessibility defaults (spec 23.4: components set role and name) ----

/// A window with a title; shown when it is mounted.
pub fn window<M: 'static>(title: &str) -> Element<M> {
    Element::new(node_type::WINDOW).text(prop::TITLE, title)
}

/// A `text` node.
pub fn label<M: 'static>(text: &str) -> Element<M> {
    Element::new(node_type::TEXT).text(prop::TEXT, text)
}

/// A bare `input` (spec 12.7). Its value is written only when the description changes it,
/// never mirrored back from `TEXT_CHANGED` (spec 23.4). The styled field is
/// [`text_field`](crate::text_field).
pub fn input<M: 'static>() -> Element<M> {
    Element::new(node_type::INPUT)
}

/// A box laying its children out top to bottom.
pub fn column<M: 'static>() -> Element<M> {
    Element::new(node_type::BOX).u32(prop::FLEX_DIRECTION, flex_direction::COLUMN)
}

/// A box laying its children out left to right.
pub fn row<M: 'static>() -> Element<M> {
    Element::new(node_type::BOX).u32(prop::FLEX_DIRECTION, flex_direction::ROW)
}

#[cfg(test)]
mod tests {
    use super::{Element, PropValue, mask_of};
    use strata_binding::ids::{event_mask, event_type, node_type, prop};

    #[test]
    fn setting_a_property_twice_keeps_the_last_value() {
        let e: Element<()> = Element::new(node_type::BOX)
            .f32(prop::OPACITY, 0.5)
            .f32(prop::OPACITY, 1.0)
            .param("label", "a")
            .param("label", "b");
        assert_eq!(e.props, [(prop::OPACITY, 0, PropValue::F32(1.0))]);
        assert_eq!(e.params.len(), 1);
        assert_eq!(e.params[0].1, PropValue::Text("b".into()));
    }

    #[test]
    fn handlers_set_the_events_they_need_and_map_messages() {
        let e: Element<u8> = Element::new(node_type::BOX)
            .on(event_type::CLICK, |_| Some(1))
            .events(event_mask::LAYOUT);
        assert_eq!(e.event_mask(), event_mask::CLICK | event_mask::LAYOUT);
        assert_eq!(mask_of(event_type::ACTIVATE), 0);
        let mapped = crate::button("ok", 7u8)
            .on_toggle(u8::from)
            .map(|m| u32::from(m) * 2);
        let event = strata_binding::Event {
            ty: event_type::ACTIVATE,
            sub: 0,
            node: 1,
            a: 0,
            b: 0,
            v: [0; 4],
            data: None,
        };
        assert_eq!((mapped.handlers[0].1)(&event), Some(14));
        assert_eq!(
            (mapped.param_handlers[0].f)(&PropValue::Bool(true)),
            Some(2)
        );
        assert_eq!((mapped.param_handlers[0].f)(&PropValue::F32(1.0)), None);
    }

    #[test]
    fn slots_mark_their_children() {
        let e: Element<()> = Element::widget("Card")
            .child(super::label("body"))
            .slot("actions", super::label("ok"));
        assert_eq!(e.kind, node_type::TEMPLATE_INSTANCE);
        assert_eq!(e.children[0].slot, None);
        assert_eq!(e.children[1].slot.as_deref(), Some("actions"));
    }
}
