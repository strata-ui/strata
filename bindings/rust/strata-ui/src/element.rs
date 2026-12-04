//! Elements: immutable descriptions of nodes, built fresh on every view.

use std::fmt;
use std::rc::Rc;

use strata_binding::ids::{
    event_mask, event_type, flex_direction, focusable, node_type, prop, role, unit,
};
use strata_binding::{Event, Value};

/// A property value owned by an element (the owned form of layer 1's [`Value`]).
#[derive(Clone, Debug, PartialEq)]
pub enum PropValue {
    /// `f32`.
    F32(f32),
    /// `i32`.
    I32(i32),
    /// `u32`, `enum`, `flags`, `resource` and `node`.
    U32(u32),
    /// `bool`.
    Bool(bool),
    /// `color`, `vec4` and `rect`.
    F32x4([f32; 4]),
    /// `vec2`.
    F32x2([f32; 2]),
    /// `length`: value and `Unit`.
    Length(f32, u32),
    /// `gridline`: start, end, span.
    Grid(i32, i32, u32),
    /// `string`.
    Text(String),
    /// `data:*`, already encoded.
    Bytes(Vec<u8>),
}

impl PropValue {
    /// Equal for the diff: floats by their bits, so a NaN is not sent again on every render.
    pub(crate) fn same(&self, other: &Self) -> bool {
        let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<_>>();
        match (self, other) {
            (Self::F32(a), Self::F32(b)) => a.to_bits() == b.to_bits(),
            (Self::F32x4(a), Self::F32x4(b)) => bits(a) == bits(b),
            (Self::F32x2(a), Self::F32x2(b)) => bits(a) == bits(b),
            (Self::Length(a, u), Self::Length(b, w)) => a.to_bits() == b.to_bits() && u == w,
            _ => self == other,
        }
    }

    pub(crate) fn as_value(&self) -> Value<'_> {
        match self {
            Self::F32(v) => Value::F32(*v),
            Self::I32(v) => Value::I32(*v),
            Self::U32(v) => Value::U32(*v),
            Self::Bool(v) => Value::Bool(*v),
            Self::F32x4(v) => Value::F32x4(*v),
            Self::F32x2(v) => Value::F32x2(*v),
            Self::Length(v, u) => Value::Length(*v, *u),
            Self::Grid(s, e, n) => Value::Grid(*s, *e, *n),
            Self::Text(t) => Value::Text(t),
            Self::Bytes(b) => Value::Bytes(b),
        }
    }
}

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

/// One node of a description. `M` is the message type its handlers produce.
pub struct Element<M> {
    pub(crate) kind: u32,
    pub(crate) key: Option<Key>,
    /// Property, state variant, value; one entry per property and state.
    pub(crate) props: Vec<(u16, u32, PropValue)>,
    pub(crate) handlers: Vec<(u16, HandlerFn<M>)>,
    pub(crate) events: u32,
    pub(crate) children: Vec<Element<M>>,
}

impl<M> fmt::Debug for Element<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Element")
            .field("kind", &self.kind)
            .field("key", &self.key)
            .field("props", &self.props)
            .field(
                "handlers",
                &self.handlers.iter().map(|(e, _)| *e).collect::<Vec<_>>(),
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
        }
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

    /// Appends a child.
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
        Element {
            kind: self.kind,
            key: self.key,
            props: self.props,
            handlers,
            events: self.events,
            children: self.children.into_iter().map(|c| c.map_rc(f)).collect(),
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

// --- elements with accessibility defaults (spec 23.4: components set role and name) ------

/// A window with a title; shown when it is mounted.
pub fn window<M: 'static>(title: &str) -> Element<M> {
    Element::new(node_type::WINDOW).text(prop::TITLE, title)
}

/// A `text` node.
pub fn label<M: 'static>(text: &str) -> Element<M> {
    Element::new(node_type::TEXT).text(prop::TEXT, text)
}

/// An activatable, focusable box with a caption that sends `msg` when activated; role
/// `button`, the caption as its name.
pub fn button<M: Clone + 'static>(caption: &str, msg: M) -> Element<M> {
    Element::new(node_type::BOX)
        .u32(prop::ROLE, role::BUTTON)
        .text(prop::LABEL, caption)
        .flag(prop::ACTIVATABLE, true)
        .u32(prop::FOCUSABLE, focusable::TAB)
        .px(prop::PADDING_LEFT, 16.0)
        .px(prop::PADDING_RIGHT, 16.0)
        .px(prop::PADDING_TOP, 6.0)
        .px(prop::PADDING_BOTTOM, 6.0)
        .on_activate(msg)
        .child(label(caption))
}

/// An `input`. Its value is written only when the description changes it, never mirrored
/// back from `TEXT_CHANGED` (spec 23.4, 12.7).
pub fn text_field<M: 'static>() -> Element<M> {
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
    use super::{Element, PropValue, button, mask_of};
    use strata_binding::ids::{event_mask, event_type, node_type, prop};

    #[test]
    fn setting_a_property_twice_keeps_the_last_value() {
        let e: Element<()> = Element::new(node_type::BOX)
            .f32(prop::OPACITY, 0.5)
            .f32(prop::OPACITY, 1.0);
        assert_eq!(e.props, [(prop::OPACITY, 0, PropValue::F32(1.0))]);
    }

    #[test]
    fn handlers_set_the_events_they_need_and_map_messages() {
        let e: Element<u8> = Element::new(node_type::BOX)
            .on(event_type::CLICK, |_| Some(1))
            .events(event_mask::LAYOUT);
        assert_eq!(e.event_mask(), event_mask::CLICK | event_mask::LAYOUT);
        assert_eq!(mask_of(event_type::ACTIVATE), 0);
        let mapped = button("ok", 7u8).map(|m| u32::from(m) * 2);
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
    }
}
