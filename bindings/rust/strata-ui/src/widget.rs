//! Template widgets (spec 21): the bundled Strata Standard templates and the templates of
//! `strata-ui` itself, what the core reports about their parameters and slots, and the typing
//! of parameter values.

use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use crate::value::PropValue;
use strata_binding::Event;
use strata_binding::ids::unit;

macro_rules! standard {
    ($($name:literal => $file:literal),* $(,)?) => {
        /// The widgets of `styles/strata-standard/widgets.kdl`: name, file, source.
        const STANDARD: &[(&str, &str, &[u8])] = &[$((
            $name,
            $file,
            include_bytes!(concat!("../../../../styles/strata-standard/", $file)),
        )),*];
    };
}

standard! {
    "Button" => "templates/button.kdl",
    "ToggleButton" => "templates/toggle-button.kdl",
    "Checkbox" => "templates/checkbox.kdl",
    "Radio" => "templates/radio.kdl",
    "RadioGroup" => "templates/radio-group.kdl",
    "Switch" => "templates/switch.kdl",
    "Slider" => "templates/slider.kdl",
    "ProgressBar" => "templates/progress-bar.kdl",
    "TextField" => "templates/text-field.kdl",
    "Badge" => "templates/badge.kdl",
    "Tag" => "templates/tag.kdl",
    "Card" => "templates/card.kdl",
    "Divider" => "templates/divider.kdl",
    "Link" => "templates/link.kdl",
    "Collapsible" => "templates/collapsible.kdl",
    "Popover" => "templates/popover.kdl",
    "Dialog" => "templates/dialog.kdl",
    "Tooltip" => "templates/tooltip.kdl",
    "Toast" => "templates/toast.kdl",
    "Toolbar" => "templates/toolbar.kdl",
    "StatusBar" => "templates/status-bar.kdl",
    "TextArea" => "templates/text-area.kdl",
    "SearchField" => "templates/search-field.kdl",
    "NumberField" => "templates/number-field.kdl",
    "Tabs" => "templates/tabs.kdl",
    "Tab" => "templates/tab.kdl",
    "Avatar" => "templates/avatar.kdl",
    "Image" => "templates/image.kdl",
    "Splitter" => "templates/splitter.kdl",
    "NavigationList" => "templates/navigation-list.kdl",
    "Spinner" => "templates/spinner.kdl",
    "IconButton" => "templates/icon-button.kdl",
    "VirtualList" => "templates/virtual-list.kdl",
}

/// The templates of `strata-ui` itself (not widgets of spec 21.4): name and source. They use
/// only the tokens every official style defines (spec 22.4), so they work with each style.
const OWN: &[(&str, &[u8])] = &[("Text", include_bytes!("../templates/text.kdl"))];

/// The second names of spec 21.4 (`alias` in the manifest).
const ALIASES: &[(&str, &str)] = &[("Accordion", "Collapsible"), ("Sidebar", "NavigationList")];

/// The type of a template parameter (`value_kind` of the `ParamList`, spec 04.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamKind {
    /// `f32`.
    F32,
    /// `i32`.
    I32,
    /// `u32`.
    U32,
    /// `bool`.
    Bool,
    /// `color`.
    Color,
    /// `length`.
    Length,
    /// `vec2`.
    Vec2,
    /// `vec4`.
    Vec4,
    /// `string`.
    String,
    /// `resource`.
    Resource,
    /// `node`.
    Node,
    /// `enum:<Name>`, by value.
    Enum,
    /// `data:<Type>`, already encoded.
    Data,
}

impl ParamKind {
    fn from_code(code: u32) -> Option<Self> {
        Some(match code {
            0 => Self::F32,
            1 => Self::I32,
            2 => Self::U32,
            3 => Self::Bool,
            4 => Self::Color,
            5 => Self::Length,
            6 => Self::Vec2,
            7 => Self::Vec4,
            8 => Self::String,
            9 => Self::Resource,
            10 => Self::Node,
            11 => Self::Enum,
            12 => Self::Data,
            _ => return None,
        })
    }

    /// Whether the value travels in the data area (`SET_DATA`, a `DataRef` in events).
    pub(crate) fn is_data(self) -> bool {
        matches!(self, Self::String | Self::Data)
    }

    /// `value` as this type, with the conversions a literal needs (an integer for an `f32`, a
    /// number of px for a `length`); `None` when it has another type.
    #[expect(
        clippy::cast_precision_loss,
        reason = "integer literals for f32 parameters are small"
    )]
    pub(crate) fn coerce(self, value: &PropValue) -> Option<PropValue> {
        use PropValue as V;
        Some(match (self, value) {
            (Self::F32, V::F32(v)) => V::F32(*v),
            (Self::F32, V::I32(v)) => V::F32(*v as f32),
            (Self::F32, V::U32(v)) => V::F32(*v as f32),
            (Self::I32, V::I32(v)) => V::I32(*v),
            (Self::I32, V::U32(v)) => V::I32(i32::try_from(*v).ok()?),
            (Self::U32 | Self::Resource | Self::Node | Self::Enum, V::U32(v)) => V::U32(*v),
            (Self::U32 | Self::Resource | Self::Node | Self::Enum, V::I32(v)) => {
                V::U32(u32::try_from(*v).ok()?)
            }
            (Self::Bool, V::Bool(v)) => V::Bool(*v),
            (Self::Color | Self::Vec4, V::F32x4(v)) => V::F32x4(*v),
            (Self::Vec2, V::F32x2(v)) => V::F32x2(*v),
            (Self::Length, V::Length(v, u)) => V::Length(*v, *u),
            (Self::Length, V::F32(v)) => V::Length(*v, unit::PX),
            (Self::Length, V::I32(v)) => V::Length(*v as f32, unit::PX),
            (Self::String, V::Text(t)) => V::Text(t.clone()),
            (Self::Data, V::Bytes(b)) => V::Bytes(b.clone()),
            _ => return None,
        })
    }

    /// The value a `VALUE_CHANGED` reports (spec 21.2): `v`, or the data for strings and data.
    pub(crate) fn decode(self, event: &Event) -> PropValue {
        let v = event.v;
        let f = |i: usize| f32::from_bits(v[i]);
        match self {
            Self::F32 => PropValue::F32(f(0)),
            Self::I32 => PropValue::I32(i32::from_le_bytes(v[0].to_le_bytes())),
            Self::U32 | Self::Resource | Self::Node | Self::Enum => PropValue::U32(v[0]),
            Self::Bool => PropValue::Bool(v[0] != 0),
            Self::Color | Self::Vec4 => PropValue::F32x4([f(0), f(1), f(2), f(3)]),
            Self::Length => PropValue::Length(f(0), v[1]),
            Self::Vec2 => PropValue::F32x2([f(0), f(1)]),
            Self::String => PropValue::Text(
                String::from_utf8_lossy(event.data.as_deref().unwrap_or_default()).into_owned(),
            ),
            Self::Data => PropValue::Bytes(event.data.clone().unwrap_or_default()),
        }
    }
}

impl fmt::Display for ParamKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::F32 => "f32",
            Self::I32 => "i32",
            Self::U32 => "u32",
            Self::Bool => "bool",
            Self::Color => "color",
            Self::Length => "length",
            Self::Vec2 => "vec2",
            Self::Vec4 => "vec4",
            Self::String => "string",
            Self::Resource => "resource",
            Self::Node => "node",
            Self::Enum => "enum",
            Self::Data => "data",
        })
    }
}

/// A parameter as `TEMPLATE_REGISTERED` reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamInfo {
    /// The name in the template.
    pub name: String,
    /// The dynamic property ID (0x8000 to 0xFFFF).
    pub id: u16,
    /// The type.
    pub kind: ParamKind,
}

/// A registered template: its resource, parameters and slots (spec 21.1, 04.4).
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetInfo {
    /// The template name.
    pub name: String,
    /// The template resource.
    pub resource: u32,
    /// The parameters in declaration order.
    pub params: Vec<ParamInfo>,
    /// The slot names; the index is the `b` of `APPEND`.
    pub slots: Vec<String>,
}

impl WidgetInfo {
    /// The parameter called `name`.
    pub fn param(&self, name: &str) -> Option<&ParamInfo> {
        self.params.iter().find(|p| p.name == name)
    }

    /// The parameter with ID `id`.
    pub(crate) fn param_by_id(&self, id: u32) -> Option<&ParamInfo> {
        self.params.iter().find(|p| u32::from(p.id) == id)
    }

    /// The index of slot `name`.
    pub fn slot(&self, name: &str) -> Option<u32> {
        let i = self.slots.iter().position(|s| s == name)?;
        u32::try_from(i).ok()
    }
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let w = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
}

/// The bytes of a nested `DataRef` at `at`: its offset counts from the start of the event
/// data area (spec 03.5), where the payload starts at `base`.
fn nested(payload: &[u8], at: usize, base: u32) -> Option<&[u8]> {
    let start = usize::try_from(word(payload, at)?.checked_sub(base)?).ok()?;
    let len = usize::try_from(word(payload, at + 4)?).ok()?;
    payload.get(start..start.checked_add(len)?)
}

fn string_list(bytes: &[u8]) -> Option<Vec<String>> {
    let count = word(bytes, 0)?;
    let mut at = 4usize;
    let mut out = Vec::new();
    for _ in 0..count {
        let len = usize::try_from(word(bytes, at)?).ok()?;
        let text = bytes.get(at + 4..(at + 4).checked_add(len)?)?;
        out.push(String::from_utf8_lossy(text).into_owned());
        at = (at + 4 + len).next_multiple_of(4);
    }
    Some(out)
}

/// Reads a `TEMPLATE_REGISTERED` (spec 04.4 `ParamList`); `None` for a malformed one.
pub(crate) fn widget_info(name: &str, event: &Event) -> Option<WidgetInfo> {
    let payload = event.data.as_deref()?;
    let base = event.v[2];
    let count = usize::try_from(word(payload, 0)?).ok()?;
    let slots = string_list(nested(payload, 8, base)?)?;
    let mut params = Vec::with_capacity(count.min(256));
    for i in 0..count {
        let at = 16 + 32 * i;
        let head = word(payload, at)?;
        let id = u16::try_from(head & 0xFFFF).ok()?;
        let kind = ParamKind::from_code(head >> 16)?;
        let name = String::from_utf8_lossy(nested(payload, at + 4, base)?).into_owned();
        params.push(ParamInfo { name, id, kind });
    }
    Some(WidgetInfo {
        name: name.to_owned(),
        resource: event.node,
        params,
        slots,
    })
}

/// The templates an app can use and those the core has registered.
#[derive(Debug, Default)]
pub(crate) struct Templates {
    /// Templates added by the app, by name.
    custom: HashMap<String, Rc<[u8]>>,
    registered: HashMap<String, Rc<WidgetInfo>>,
    /// Templates the core rejected: name, message.
    failed: HashMap<String, String>,
}

impl Templates {
    /// The name `name` stands for: an alias becomes its widget.
    pub(crate) fn canonical(name: &str) -> &str {
        ALIASES
            .iter()
            .find(|(alias, _)| *alias == name)
            .map_or(name, |(_, widget)| widget)
    }

    /// The source of widget `name`: the app's own, else a bundled one.
    pub(crate) fn source(&self, name: &str) -> Option<Rc<[u8]>> {
        let name = Self::canonical(name);
        if let Some(s) = self.custom.get(name) {
            return Some(Rc::clone(s));
        }
        STANDARD
            .iter()
            .map(|(n, _, bytes)| (*n, *bytes))
            .chain(OWN.iter().copied())
            .find(|(n, _)| *n == name)
            .map(|(_, bytes)| Rc::from(bytes))
    }

    /// Adds an app template (an alias names its widget); false when it is registered
    /// already. A template that failed may be added again.
    pub(crate) fn add(&mut self, name: &str, source: Vec<u8>) -> bool {
        let name = Self::canonical(name);
        if self.registered.contains_key(name) {
            return false;
        }
        self.failed.remove(name);
        self.custom.insert(name.to_owned(), Rc::from(source));
        true
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Rc<WidgetInfo>> {
        self.registered.get(Self::canonical(name))
    }

    pub(crate) fn insert(&mut self, info: WidgetInfo) {
        self.failed.remove(&info.name);
        self.registered.insert(info.name.clone(), Rc::new(info));
    }

    /// Why the core rejected the template of `name`, if it did.
    pub(crate) fn failure(&self, name: &str) -> Option<&str> {
        self.failed.get(Self::canonical(name)).map(String::as_str)
    }

    /// Remembers that the core rejected the template `name` (canonical), so later renders
    /// fail at once instead of registering it again.
    pub(crate) fn fail(&mut self, name: &str, message: &str) {
        self.failed.insert(name.to_owned(), message.to_owned());
    }
}

/// The names of the bundled widgets, aliases included.
pub fn standard_widgets() -> impl Iterator<Item = &'static str> {
    STANDARD
        .iter()
        .map(|(name, _, _)| *name)
        .chain(ALIASES.iter().map(|(alias, _)| *alias))
}

#[cfg(test)]
mod tests {
    use super::{ALIASES, ParamKind, STANDARD, Templates, string_list, widget_info};
    use crate::value::PropValue;
    use strata_binding::Event;
    use strata_binding::ids::{event_type, unit};

    #[test]
    fn the_bundled_table_matches_the_manifest() {
        let manifest = include_str!("../../../../styles/strata-standard/widgets.kdl");
        let mut widgets = Vec::new();
        let mut aliases = Vec::new();
        for line in manifest.lines().filter(|l| l.starts_with("widget ")) {
            let quoted: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
            widgets.push((quoted[0], quoted[1]));
            if let Some(alias) = quoted.get(2) {
                aliases.push((*alias, quoted[0]));
            }
        }
        let table: Vec<(&str, &str)> = STANDARD.iter().map(|(n, f, _)| (*n, *f)).collect();
        assert_eq!(table, widgets);
        assert_eq!(ALIASES, aliases.as_slice());
        let mut t = Templates::default();
        assert!(t.source("Accordion").is_some());
        assert!(t.source("Text").is_some());
        assert!(t.source("Nope").is_none());
        // an alias replaces the widget it names
        assert!(t.add("Accordion", b"own".to_vec()));
        assert_eq!(t.source("Collapsible").as_deref(), Some(&b"own"[..]));
    }

    #[test]
    fn values_are_coerced_to_the_parameter_type() {
        assert_eq!(
            ParamKind::F32.coerce(&PropValue::I32(3)),
            Some(PropValue::F32(3.0))
        );
        assert_eq!(
            ParamKind::Length.coerce(&PropValue::F32(4.0)),
            Some(PropValue::Length(4.0, unit::PX))
        );
        assert_eq!(ParamKind::U32.coerce(&PropValue::I32(-1)), None);
        assert_eq!(ParamKind::Bool.coerce(&PropValue::Text("x".into())), None);
    }

    #[test]
    fn a_param_list_with_nested_refs_is_read() {
        // payload placed at offset 64 of the data area
        let base = 64u32;
        let mut p = Vec::new();
        let slots = {
            let mut s = 1u32.to_le_bytes().to_vec();
            s.extend(5u32.to_le_bytes());
            s.extend(b"items\0\0\0");
            s
        };
        p.extend(1u32.to_le_bytes());
        p.extend(1u32.to_le_bytes());
        // fixed part: 16 + 32 bytes; the slot names follow, then the parameter name
        p.extend((base + 48).to_le_bytes());
        p.extend(u32::try_from(slots.len()).unwrap_or(0).to_le_bytes());
        p.extend((0x8100u32 | (8 << 16)).to_le_bytes());
        p.extend((base + 48 + 16).to_le_bytes());
        p.extend(5u32.to_le_bytes());
        p.extend([0; 20]);
        p.extend(&slots);
        p.extend(b"label\0\0\0");
        assert_eq!(string_list(&slots), Some(vec!["items".to_owned()]));
        let event = Event {
            ty: event_type::TEMPLATE_REGISTERED,
            sub: 0,
            node: 9,
            a: 0,
            b: 0,
            v: [0, 0, base, 0],
            data: Some(p),
        };
        let info = widget_info("X", &event).unwrap_or_else(|| unreachable!());
        assert_eq!(info.resource, 9);
        assert_eq!(info.slots, ["items"]);
        assert_eq!(
            info.param("label").map(|p| (p.id, p.kind)),
            Some((0x8100, ParamKind::String))
        );
        assert_eq!(info.slot("items"), Some(0));
    }
}
