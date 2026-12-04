//! Compiles template files (spec 21.1): a KDL document into checked templates with their
//! parameters, slots, behavior building blocks and node tree. Values are converted to the
//! types of their properties here, expressions are parsed here; the kernel only instantiates.

use super::expr::{self, Expr};
use super::kdl::{self, Node, Value};
use crate::schema::enums::unit;
use crate::schema::{EnumInfo, NodeType, PropertyInfo, ValueType};

/// Parameters per template at most.
const MAX_PARAMS: usize = 256;

/// Nodes per template at most (instances copy them).
const MAX_ELEMENTS: usize = 4096;

/// The first dynamic property ID (schema `dynamic_property_range`).
pub const DYNAMIC_FIRST: u16 = 0x8000;

/// The behavior building blocks of spec 21.3.
const BEHAVIORS: [&str; 14] = [
    "focusable",
    "press",
    "toggle",
    "choice_group",
    "choice",
    "drag_value",
    "increment",
    "disclosure",
    "overlay_trigger",
    "dismiss",
    "roving_focus",
    "text_field",
    "split",
    "window_drag",
];

/// The type of a parameter (spec 04.4 `ParamList` value kinds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamType {
    /// 0
    F32,
    /// 1
    I32,
    /// 2
    U32,
    /// 3
    Bool,
    /// 4
    Color,
    /// 5
    Length,
    /// 6
    Vec2,
    /// 7
    Vec4,
    /// 8
    String,
    /// 9
    Resource,
    /// 10
    Node,
    /// 11, with the enum
    Enum(&'static EnumInfo),
    /// 12
    Data,
}

impl ParamType {
    /// The `value_kind` of spec 04.4.
    pub fn kind(self) -> u16 {
        match self {
            Self::F32 => 0,
            Self::I32 => 1,
            Self::U32 => 2,
            Self::Bool => 3,
            Self::Color => 4,
            Self::Length => 5,
            Self::Vec2 => 6,
            Self::Vec4 => 7,
            Self::String => 8,
            Self::Resource => 9,
            Self::Node => 10,
            Self::Enum(_) => 11,
            Self::Data => 12,
        }
    }

    /// Whether values of this type are strings or data (set with `SET_DATA`).
    pub fn is_data(self) -> bool {
        matches!(self, Self::String | Self::Data)
    }

    /// The property value type the parameter's values have.
    fn value_type(self) -> ValueType {
        match self {
            Self::F32 => ValueType::F32,
            Self::I32 => ValueType::I32,
            Self::U32 | Self::Enum(_) => ValueType::U32,
            Self::Bool => ValueType::Bool,
            Self::Color => ValueType::Color,
            Self::Length => ValueType::Length,
            Self::Vec2 => ValueType::Vec2,
            Self::Vec4 => ValueType::Vec4,
            Self::String | Self::Data => ValueType::String,
            Self::Resource => ValueType::Resource,
            Self::Node => ValueType::Node,
        }
    }
}

/// A template parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    /// Its name.
    pub name: String,
    /// Its type.
    pub ty: ParamType,
    /// The default, as a property value.
    pub default: Fixed,
    /// Its dynamic property ID: the one the file asks for, else the lowest free one from
    /// 0x8000 on (spec 21.1).
    pub id: u16,
}

/// A property value of a template.
#[derive(Clone, Debug, PartialEq)]
pub enum Fixed {
    /// Four words, as with `SET`.
    Words([u32; 4]),
    /// Bytes, as with `SET_DATA`.
    Bytes(Vec<u8>),
    /// A theme token, resolved by the style (spec 22).
    Token(String),
}

/// A `set`: a value, with `when` only under a condition.
#[derive(Clone, Debug, PartialEq)]
pub struct Set {
    /// Property ID.
    pub prop: u16,
    /// The value.
    pub value: Fixed,
    /// The condition.
    pub when: Option<When>,
}

/// The condition of a `set`.
#[derive(Clone, Debug, PartialEq)]
pub enum When {
    /// Only states joined with `&&`: a state variant (`StateMask` bits).
    States(u32),
    /// Anything else: evaluated like a binding.
    Expr(Expr),
}

/// A `bind`: a property computed from parameters and states.
#[derive(Clone, Debug, PartialEq)]
pub struct Bind {
    /// Property ID, or a state bit of the node (`checked`, `disabled`, ...) when `state` is
    /// set.
    pub prop: u16,
    /// The state the binding drives instead of a property.
    pub state: Option<u32>,
    /// The expression.
    pub expr: Expr,
}

/// A `transition` of the current node.
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    /// Property ID.
    pub prop: u16,
    /// Duration in ms.
    pub duration: f32,
    /// Delay in ms.
    pub delay: f32,
    /// `Easing` value.
    pub easing: u32,
}

/// What an element of the template tree is.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// The instance itself (`root`).
    Root,
    /// An internal node of a type.
    Node(NodeType),
    /// A slot placeholder (behaves like a `box`).
    Slot(usize),
    /// A nested instance of another template of the same file.
    Use(String),
}

/// A node of the template tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// What it is.
    pub kind: Kind,
    /// Its `part` name.
    pub part: Option<String>,
    /// Fixed values.
    pub sets: Vec<Set>,
    /// Computed values.
    pub binds: Vec<Bind>,
    /// Transitions.
    pub transitions: Vec<Transition>,
    /// Children.
    pub children: Vec<Element>,
}

/// A behavior building block with its settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Behavior {
    /// Its name (spec 21.3).
    pub name: String,
    /// Its settings as text (`param`, `part`, `axis`, ...).
    pub settings: Vec<(String, String)>,
}

/// One compiled template.
#[derive(Clone, Debug, PartialEq)]
pub struct Template {
    /// Its name.
    pub name: String,
    /// `description`.
    pub description: String,
    /// `role` as an enum `Role` value.
    pub role: u32,
    /// Parameters in order.
    pub params: Vec<Param>,
    /// Slot names in order.
    pub slots: Vec<String>,
    /// Behavior building blocks.
    pub behaviors: Vec<Behavior>,
    /// The tree, starting with the `root` element.
    pub root: Element,
}

/// A compiled template file.
#[derive(Clone, Debug, PartialEq)]
pub struct TemplateFile {
    /// Its templates in order.
    pub templates: Vec<Template>,
}

/// A compile error with line and column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileError(pub String);

fn err(at: (u32, u32), message: impl std::fmt::Display) -> CompileError {
    CompileError(format!("{}:{}: {message}", at.0, at.1))
}

/// Compiles a template file.
///
/// # Errors
///
/// [`CompileError`] naming line, column and the problem.
pub fn compile(bytes: &[u8]) -> Result<TemplateFile, CompileError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| CompileError(format!("not UTF-8 at byte {}", e.valid_up_to())))?;
    let doc = kdl::parse(text).map_err(|e| CompileError(e.to_string()))?;
    let Some(header) = doc.first() else {
        return Err(CompileError("1:1: empty template file".into()));
    };
    if header.name != "strata-template" || header.prop("version") != Some(&Value::Int(1)) {
        return Err(err(
            header.at,
            "the first node must be `strata-template version=1`",
        ));
    }
    let mut templates: Vec<Template> = Vec::new();
    for node in &doc[1..] {
        if node.name != "template" {
            return Err(err(node.at, format!("unknown element `{}`", node.name)));
        }
        let t = template(node)?;
        if templates.iter().any(|o| o.name == t.name) {
            return Err(err(node.at, format!("template `{}` twice", t.name)));
        }
        templates.push(t);
    }
    if templates.is_empty() {
        return Err(err(header.at, "the file has no template"));
    }
    // nested instances name templates of the same file, without cycles
    for t in &templates {
        uses_known(&t.root, &templates, &mut vec![t.name.clone()])?;
    }
    Ok(TemplateFile { templates })
}

fn uses_known(e: &Element, all: &[Template], stack: &mut Vec<String>) -> Result<(), CompileError> {
    if let Kind::Use(name) = &e.kind {
        if stack.contains(name) {
            return Err(CompileError(format!("template `{name}` uses itself")));
        }
        let Some(t) = all.iter().find(|t| &t.name == name) else {
            return Err(CompileError(format!("unknown template `{name}`")));
        };
        stack.push(name.clone());
        uses_known(&t.root, all, stack)?;
        stack.pop();
    }
    e.children
        .iter()
        .try_for_each(|c| uses_known(c, all, stack))
}

fn arg_str(node: &Node) -> Result<String, CompileError> {
    node.args
        .first()
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| err(node.at, format!("`{}` needs a name", node.name)))
}

fn template(node: &Node) -> Result<Template, CompileError> {
    let mut t = Template {
        name: arg_str(node)?,
        description: String::new(),
        role: 0,
        params: Vec::new(),
        slots: Vec::new(),
        behaviors: Vec::new(),
        root: Element {
            kind: Kind::Root,
            part: None,
            sets: Vec::new(),
            binds: Vec::new(),
            transitions: Vec::new(),
            children: Vec::new(),
        },
    };
    let mut root = None;
    for c in &node.children {
        match c.name.as_str() {
            "description" => t.description = arg_str(c)?,
            "role" => {
                let name = arg_str(c)?;
                t.role = EnumInfo::by_name("Role")
                    .and_then(|e| e.value(&name))
                    .ok_or_else(|| err(c.at, format!("unknown role `{name}`")))?;
            }
            "param" => {
                if t.params.len() >= MAX_PARAMS {
                    return Err(err(c.at, "too many parameters"));
                }
                let p = param(c)?;
                if t.params.iter().any(|o| o.name == p.name) {
                    return Err(err(c.at, format!("parameter `{}` twice", p.name)));
                }
                t.params.push(p);
            }
            "slot" => t.slots.push(arg_str(c)?),
            "behavior" => {
                let name = arg_str(c)?;
                if !BEHAVIORS.contains(&name.as_str()) {
                    return Err(err(c.at, format!("unknown behavior `{name}`")));
                }
                let settings = c
                    .props
                    .iter()
                    .map(|(k, v)| (k.clone(), text_of(v)))
                    .collect();
                t.behaviors.push(Behavior { name, settings });
            }
            "root" => {
                if root.is_some() {
                    return Err(err(c.at, "`root` twice"));
                }
                root = Some(c);
            }
            other => return Err(err(c.at, format!("unknown element `{other}`"))),
        }
    }
    let root = root.ok_or_else(|| err(node.at, "the template has no `root`"))?;
    // parameters without `id` get the lowest IDs the others leave free
    let asked: Vec<u16> = t.params.iter().map(|p| p.id).filter(|i| *i != 0).collect();
    if asked
        .iter()
        .enumerate()
        .any(|(i, a)| asked[..i].contains(a))
    {
        return Err(err(node.at, "two parameters ask for the same `id`"));
    }
    let mut next = DYNAMIC_FIRST;
    for p in &mut t.params {
        if p.id == 0 {
            while asked.contains(&next) {
                next += 1;
            }
            p.id = next;
            next += 1;
        }
    }
    let mut count = 0usize;
    t.root = element(root, Kind::Root, &t, &mut count)?;
    Ok(t)
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
    }
}

fn param(node: &Node) -> Result<Param, CompileError> {
    let name = arg_str(node)?;
    let ty_text = node
        .prop("type")
        .and_then(Value::as_str)
        .ok_or_else(|| err(node.at, format!("parameter `{name}` needs `type`")))?;
    let ty = match ty_text {
        "f32" => ParamType::F32,
        "i32" => ParamType::I32,
        "u32" => ParamType::U32,
        "bool" => ParamType::Bool,
        "color" => ParamType::Color,
        "length" => ParamType::Length,
        "vec2" => ParamType::Vec2,
        "vec4" => ParamType::Vec4,
        "string" => ParamType::String,
        "resource" => ParamType::Resource,
        "node" => ParamType::Node,
        t if t.starts_with("data:") => ParamType::Data,
        t => match t.strip_prefix("enum:").and_then(EnumInfo::by_name) {
            Some(e) => ParamType::Enum(e),
            None => return Err(err(node.at, format!("unknown parameter type `{t}`"))),
        },
    };
    // 0 = not asked for; assigned when the template is complete
    let id = match node.prop("id") {
        None => 0,
        Some(Value::Int(i)) => u16::try_from(*i)
            .ok()
            .filter(|i| *i >= DYNAMIC_FIRST)
            .ok_or_else(|| err(node.at, "`id` must lie in 0x8000 to 0xFFFF"))?,
        Some(_) => return Err(err(node.at, "`id` must be a number")),
    };
    let default = match node.prop("default") {
        None => match ty {
            ParamType::String | ParamType::Data => Fixed::Bytes(Vec::new()),
            _ => Fixed::Words([0; 4]),
        },
        Some(v) => convert(ty.value_type(), v, ty)
            .map_err(|m| err(node.at, format!("default of `{name}`: {m}")))?,
    };
    Ok(Param {
        name,
        ty,
        default,
        id,
    })
}

fn element(
    node: &Node,
    kind: Kind,
    t: &Template,
    count: &mut usize,
) -> Result<Element, CompileError> {
    *count += 1;
    if *count > MAX_ELEMENTS {
        return Err(err(node.at, "too many nodes in the template"));
    }
    let node_type = match &kind {
        Kind::Node(nt) => *nt,
        Kind::Root | Kind::Slot(_) | Kind::Use(_) => NodeType::TemplateInstance,
    };
    let mut e = Element {
        kind,
        part: node.prop("part").and_then(Value::as_str).map(str::to_owned),
        sets: Vec::new(),
        binds: Vec::new(),
        transitions: Vec::new(),
        children: Vec::new(),
    };
    for c in &node.children {
        match c.name.as_str() {
            "set" => sets(c, node_type, &mut e.sets)?,
            "bind" => binds(c, node_type, t, &mut e.binds)?,
            "transition" => e.transitions.push(transition(c)?),
            "node" => e.children.push(child(c, t, count)?),
            other => return Err(err(c.at, format!("unknown element `{other}`"))),
        }
    }
    Ok(e)
}

fn child(c: &Node, t: &Template, count: &mut usize) -> Result<Element, CompileError> {
    let ty = arg_str(c)?;
    let kind = match ty.as_str() {
        "slot" => {
            let name = c.prop("name").and_then(Value::as_str).unwrap_or("default");
            let index = t
                .slots
                .iter()
                .position(|s| s == name)
                .ok_or_else(|| err(c.at, format!("unknown slot `{name}`")))?;
            Kind::Slot(index)
        }
        "template" => Kind::Use(
            c.prop("use")
                .and_then(Value::as_str)
                .ok_or_else(|| err(c.at, "a nested template needs `use`"))?
                .to_owned(),
        ),
        name => {
            let nt = NodeType::from_name(name)
                .filter(|nt| nt.creatable() && *nt != NodeType::TemplateInstance)
                .filter(|nt| !matches!(nt, NodeType::Window | NodeType::App))
                .ok_or_else(|| err(c.at, format!("`{name}` cannot be a template node")))?;
            Kind::Node(nt)
        }
    };
    element(c, kind, t, count)
}

fn property(
    name: &str,
    node_type: NodeType,
    at: (u32, u32),
) -> Result<&'static PropertyInfo, CompileError> {
    let info =
        PropertyInfo::by_name(name).ok_or_else(|| err(at, format!("unknown property `{name}`")))?;
    if !info.applies_to(node_type) {
        return Err(err(
            at,
            format!("property `{name}` does not apply to {}", node_type.name()),
        ));
    }
    Ok(info)
}

fn sets(c: &Node, node_type: NodeType, out: &mut Vec<Set>) -> Result<(), CompileError> {
    let when = match c.prop("when") {
        None => None,
        Some(v) => Some(when(&text_of(v)).map_err(|m| err(c.at, m))?),
    };
    for (key, value) in &c.props {
        if key == "when" {
            continue;
        }
        // `style="token(type/body)"`: a typography token sets all font properties
        if key == "style" {
            let token = value
                .as_str()
                .and_then(token_name)
                .ok_or_else(|| err(c.at, "`style` takes a typography token"))?;
            out.push(Set {
                prop: 0,
                value: Fixed::Token(token.to_owned()),
                when: when.clone(),
            });
            continue;
        }
        let info = property(key, node_type, c.at)?;
        let value = convert(info.ty, value, ParamType::Data)
            .map_err(|m| err(c.at, format!("`{key}`: {m}")))?;
        out.push(Set {
            prop: info.id,
            value,
            when: when.clone(),
        });
    }
    Ok(())
}

/// States a `when` may test (spec 21.1 identifiers).
fn state_bit(name: &str) -> Option<u32> {
    EnumInfo::by_name("StateMask")?.value(name)
}

fn when(text: &str) -> Result<When, String> {
    let e = expr::parse(text).map_err(|e| format!("`when` at {}: {}", e.at, e.message))?;
    if let Some(names) = e.conjunction()
        && let Some(bits) = names
            .iter()
            .map(|n| state_bit(n))
            .collect::<Option<Vec<_>>>()
    {
        return Ok(When::States(bits.into_iter().fold(0, |a, b| a | b)));
    }
    Ok(When::Expr(e))
}

fn binds(
    c: &Node,
    node_type: NodeType,
    t: &Template,
    out: &mut Vec<Bind>,
) -> Result<(), CompileError> {
    for (key, value) in &c.props {
        let text = text_of(value);
        let e = expr::parse(&text)
            .map_err(|x| err(c.at, format!("`bind {key}` at {}: {}", x.at, x.message)))?;
        // every identifier is a parameter, a state, `mode` or `platform`
        let mut names = Vec::new();
        e.idents(&mut names);
        for n in &names {
            let known = t.params.iter().any(|p| &p.name == n)
                || state_bit(n).is_some()
                || matches!(n.as_str(), "mode" | "platform");
            if !known {
                return Err(err(c.at, format!("`bind {key}`: unknown name `{n}`")));
            }
        }
        // a state name as the target sets that state of the node (`bind checked="checked"`)
        if let Some(bit) = state_bit(key) {
            out.push(Bind {
                prop: 0,
                state: Some(bit),
                expr: e,
            });
            continue;
        }
        // the label of an instance is its semantic name
        let target = if key == "label" {
            "label"
        } else {
            key.as_str()
        };
        let info = property(target, node_type, c.at)?;
        out.push(Bind {
            prop: info.id,
            state: None,
            expr: e,
        });
    }
    Ok(())
}

fn transition(c: &Node) -> Result<Transition, CompileError> {
    let name = arg_str(c)?;
    let info = PropertyInfo::by_name(&name)
        .filter(|i| i.anim)
        .ok_or_else(|| err(c.at, format!("`{name}` cannot be animated")))?;
    let num = |k: &str| c.prop(k).and_then(Value::as_f64).unwrap_or(0.0);
    #[expect(clippy::cast_possible_truncation, reason = "durations are small")]
    let (duration, delay) = (num("duration") as f32, num("delay") as f32);
    if !(0.0..=600_000.0).contains(&duration) || !(0.0..=600_000.0).contains(&delay) {
        return Err(err(c.at, "duration and delay lie in 0 to 600000 ms"));
    }
    let easing_name = c
        .prop("easing")
        .and_then(Value::as_str)
        .unwrap_or("standard");
    let easing = EnumInfo::by_name("Easing")
        .and_then(|e| e.value(easing_name))
        .ok_or_else(|| err(c.at, format!("unknown easing `{easing_name}`")))?;
    Ok(Transition {
        prop: info.id,
        duration,
        delay,
        easing,
    })
}

/// `token(name)` → `name`.
fn token_name(s: &str) -> Option<&str> {
    s.strip_prefix("token(")?.strip_suffix(')')
}

fn f32_of(v: f64) -> Result<f32, String> {
    #[expect(clippy::cast_possible_truncation, reason = "property values are f32")]
    let f = v as f32;
    if f.is_finite() {
        Ok(f)
    } else {
        Err("the number does not fit".into())
    }
}

/// A length from text: `8px`, `50%`, `1.5em`, `1fr`, `auto`, `none`, `min_content`,
/// `max_content`, or a bare number (px).
fn length(s: &str) -> Result<[u32; 4], String> {
    let named = |u: u32| Ok([0, u, 0, 0]);
    match s {
        "auto" => return named(unit::AUTO),
        "none" => return named(unit::NONE),
        "min_content" | "min-content" => return named(unit::MIN_CONTENT),
        "max_content" | "max-content" => return named(unit::MAX_CONTENT),
        _ => {}
    }
    let (num, u) = if let Some(n) = s.strip_suffix("px") {
        (n, unit::PX)
    } else if let Some(n) = s.strip_suffix('%') {
        (n, unit::PERCENT)
    } else if let Some(n) = s.strip_suffix("em") {
        (n, unit::EM)
    } else if let Some(n) = s.strip_suffix("fr") {
        (n, unit::FR)
    } else {
        (s, unit::PX)
    };
    let v: f64 = num
        .trim()
        .parse()
        .map_err(|_| format!("`{s}` is no length"))?;
    Ok([f32_of(v)?.to_bits(), u, 0, 0])
}

fn color(s: &str) -> Result<[u32; 4], String> {
    let hex = s
        .strip_prefix('#')
        .filter(|h| matches!(h.len(), 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(|| format!("`{s}` is no `#RRGGBB` or `#RRGGBBAA` color"))?;
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0);
    let a = if hex.len() == 8 { byte(6) } else { 255 };
    Ok([byte(0), byte(2), byte(4), a].map(|b| (f32::from(b) / 255.0).to_bits()))
}

/// `n` numbers (px may be written); for four, one value fills all four and two fill
/// vertical and horizontal, as in CSS.
fn floats(s: &str, n: usize) -> Result<[u32; 4], String> {
    let parts: Vec<&str> = s.split([' ', ',']).filter(|p| !p.is_empty()).collect();
    let mut nums = Vec::with_capacity(4);
    for p in &parts {
        let v: f64 = p
            .strip_suffix("px")
            .unwrap_or(p)
            .parse()
            .map_err(|_| format!("`{p}` is no number"))?;
        nums.push(f32_of(v)?.to_bits());
    }
    let full = match (n, nums.as_slice()) {
        (4, [a]) => vec![*a; 4],
        (4, [v, h]) => vec![*v, *h, *v, *h],
        (_, list) if list.len() == n => list.to_vec(),
        _ => return Err(format!("`{s}` needs {n} numbers")),
    };
    let mut out = [0u32; 4];
    out[..n].copy_from_slice(&full);
    Ok(out)
}

/// A KDL value as a value of property type `ty` (`param` gives the parameter type for
/// strings and data).
fn convert(ty: ValueType, v: &Value, param: ParamType) -> Result<Fixed, String> {
    if let Some(name) = v.as_str().and_then(token_name) {
        return Ok(Fixed::Token(name.to_owned()));
    }
    let text = v.as_str();
    let words = match ty {
        ValueType::String | ValueType::Data(_) => {
            return match (v, param) {
                (Value::String(s), _) => Ok(Fixed::Bytes(s.clone().into_bytes())),
                _ => Err("needs a string".into()),
            };
        }
        ValueType::Bool => match v {
            Value::Bool(b) => [u32::from(*b), 0, 0, 0],
            _ => return Err("needs `#true` or `#false`".into()),
        },
        ValueType::F32 => match (v.as_f64(), text) {
            (Some(n), _) => [f32_of(n)?.to_bits(), 0, 0, 0],
            // `2px` for an f32 in px, as in the spec's examples
            (None, Some(s)) => {
                let n: f64 = s
                    .strip_suffix("px")
                    .unwrap_or(s)
                    .trim()
                    .parse()
                    .map_err(|_| format!("`{s}` is no number"))?;
                [f32_of(n)?.to_bits(), 0, 0, 0]
            }
            _ => return Err("needs a number".into()),
        },
        ValueType::I32 | ValueType::U32 | ValueType::Resource | ValueType::Node => match v {
            Value::Int(i) if ty == ValueType::I32 => [
                u32::from_ne_bytes(
                    i32::try_from(*i)
                        .map_err(|_| "the number does not fit".to_string())?
                        .to_ne_bytes(),
                ),
                0,
                0,
                0,
            ],
            Value::Int(i) => [
                u32::try_from(*i).map_err(|_| "the number does not fit".to_string())?,
                0,
                0,
                0,
            ],
            // an enum parameter takes a value name
            Value::String(s) => match param {
                ParamType::Enum(e) => [
                    e.value(s)
                        .ok_or_else(|| format!("`{s}` is no {}", e.name))?,
                    0,
                    0,
                    0,
                ],
                _ => return Err("needs a whole number".into()),
            },
            _ => return Err("needs a whole number".into()),
        },
        ValueType::Enum(idx) | ValueType::Flags(idx) => {
            let e = idx.info().ok_or("unknown enum")?;
            let s = text.ok_or("needs a value name")?;
            let mut bits = 0u32;
            for part in s.split('|') {
                let v = e
                    .value(part.trim())
                    .ok_or_else(|| format!("`{part}` is no {}", e.name))?;
                bits = if e.flags { bits | v } else { v };
            }
            [bits, 0, 0, 0]
        }
        ValueType::Color => color(text.ok_or("needs a color")?)?,
        ValueType::Length => match (v.as_f64(), text) {
            (Some(n), _) => [f32_of(n)?.to_bits(), unit::PX, 0, 0],
            (None, Some(s)) => length(s)?,
            _ => return Err("needs a length".into()),
        },
        ValueType::Vec2 => floats(text.ok_or("needs two numbers")?, 2)?,
        ValueType::Vec4 | ValueType::Rect => match (v.as_f64(), text) {
            (Some(n), _) => [f32_of(n)?.to_bits(); 4],
            (None, Some(s)) => floats(s, 4)?,
            _ => return Err("needs four numbers".into()),
        },
        ValueType::Gridline => return Err("grid lines are not supported in templates yet".into()),
    };
    Ok(Fixed::Words(words))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHECKBOX: &str = r#"strata-template version=1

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
"#;

    #[test]
    fn the_spec_checkbox_compiles() {
        let file = match compile(CHECKBOX.as_bytes()) {
            Ok(f) => f,
            Err(e) => panic!("{}", e.0),
        };
        let t = &file.templates[0];
        assert_eq!(t.name, "Checkbox");
        assert_eq!(t.params.len(), 3);
        assert_eq!(t.params[0].id, 0x8101);
        assert_eq!(
            t.behaviors[1].settings,
            [("param".into(), "checked".into())]
        );
        let boxed = &t.root.children[0];
        assert_eq!(boxed.part.as_deref(), Some("box"));
        // `when="checked"` is a state variant
        let checked = state_bit("checked").unwrap();
        assert!(
            boxed
                .sets
                .iter()
                .any(|s| s.when == Some(When::States(checked)))
        );
        assert_eq!(boxed.children[0].kind, Kind::Node(NodeType::Path));
    }

    #[test]
    fn errors_name_the_place() {
        let cases = [
            ("", "empty"),
            ("strata-template version=2", "first node"),
            (
                "strata-template version=1\ntemplate \"A\" { root { set nope=1 } }",
                "unknown property",
            ),
            (
                "strata-template version=1\ntemplate \"A\" { root { node \"box\" { set width=\"8xx\" } } }",
                "no length",
            ),
            (
                "strata-template version=1\ntemplate \"A\" { root { bind opacity=\"ghost\" } }",
                "unknown name",
            ),
            (
                "strata-template version=1\ntemplate \"A\" { root { node \"template\" use=\"A\" } }",
                "uses itself",
            ),
            (
                "strata-template version=1\ntemplate \"A\" { behavior \"fly\"\n root {} }",
                "unknown behavior",
            ),
            (
                "strata-template version=1\ntemplate \"A\" { param \"x\" type=\"u32\" id=5\n root {} }",
                "0x8000",
            ),
        ];
        for (text, want) in cases {
            let e = compile(text.as_bytes()).unwrap_err();
            assert!(e.0.contains(want), "{text}: {}", e.0);
        }
    }
}
