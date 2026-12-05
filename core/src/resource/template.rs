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

/// Templates nest at most this deep.
pub const MAX_NESTING: usize = 32;

/// An instance has at most this many nodes with all nested templates expanded.
pub const MAX_EXPANDED: usize = 65_536;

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
    /// A slot placeholder with its slot index and node type: a `box`, or a `scroll` with
    /// `type="scroll"` (a virtual list's rows, spec 21.1, 21.4 `VirtualList`).
    Slot(usize, NodeType),
    /// A nested instance of another template: of the same file, else of another registered
    /// template resource (spec 21.1).
    Use(String),
    /// An overlay of the template (spec 21.1, 16): its `OverlayKind` and anchor part.
    Overlay {
        /// `OverlayKind`.
        kind: u32,
        /// The part it is anchored to.
        anchor: Option<String>,
    },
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
    /// The templates it nests, with where they are named.
    pub uses: Vec<(String, (u32, u32))>,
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
    compile_with(bytes, false)
}

/// The name of the native component DataGrid (spec 21.5).
pub const DATA_GRID: &str = "strata:DataGrid";

/// The template resource path the core answers itself (spec 21.5): `strata:DataGrid`.
#[must_use]
pub fn is_native_path(path: &str) -> bool {
    path == DATA_GRID
}

/// The template of the native component DataGrid (spec 21.5).
///
/// # Panics
///
/// Never: the bundled file is checked by the test `the_data_grid_template_compiles`.
#[must_use]
pub fn data_grid() -> TemplateFile {
    compile_with(include_bytes!("datagrid.kdl"), true).unwrap_or(TemplateFile {
        templates: Vec::new(),
    })
}

/// Compiles a template file; only the core's own files (`native`) may use names starting
/// with `strata:`, which are reserved for native components (spec 21.5).
fn compile_with(bytes: &[u8], native: bool) -> Result<TemplateFile, CompileError> {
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
        if !native && t.name.starts_with("strata:") {
            return Err(err(
                node.at,
                format!("`{}`: names starting with `strata:` are the core's", t.name),
            ));
        }
        if templates.iter().any(|o| o.name == t.name) {
            return Err(err(node.at, format!("template `{}` twice", t.name)));
        }
        templates.push(t);
    }
    if templates.is_empty() {
        return Err(err(header.at, "the file has no template"));
    }
    check_uses(&templates)?;
    Ok(TemplateFile { templates })
}

/// Nested templates of the same file nest without cycles, at most `MAX_NESTING` deep and
/// with at most `MAX_EXPANDED` nodes per instance once expanded. Names the file does not
/// define come from other template resources when an instance is built (spec 21.1); the
/// kernel bounds those. One pass over the templates in dependency order: linear in the file.
fn check_uses(all: &[Template]) -> Result<(), CompileError> {
    let index = |name: &str| all.iter().position(|t| t.name == name);
    let mut edges = Vec::with_capacity(all.len());
    for t in all {
        let list: Vec<(usize, (u32, u32))> = t
            .uses
            .iter()
            .filter_map(|(name, at)| Some((index(name)?, *at)))
            .collect();
        edges.push(list);
    }
    // depth and expanded size per template, from the leaves up; 0 = not yet, usize::MAX =
    // on the current path (a cycle)
    let mut state = vec![0u8; all.len()];
    let mut depth = vec![0usize; all.len()];
    let mut size = vec![0usize; all.len()];
    for start in 0..all.len() {
        if state[start] == 2 {
            continue;
        }
        let mut stack = vec![(start, 0usize)];
        state[start] = 1;
        while let Some((t, next)) = stack.pop() {
            if let Some(&(u, at)) = edges[t].get(next) {
                stack.push((t, next + 1));
                match state[u] {
                    1 => return Err(err(at, format!("template `{}` uses itself", all[u].name))),
                    0 => {
                        state[u] = 1;
                        stack.push((u, 0));
                    }
                    _ => {}
                }
                continue;
            }
            // all uses of `t` are done
            state[t] = 2;
            let own = count(&all[t].root);
            let (mut d, mut n) = (1usize, own);
            for &(u, _) in &edges[t] {
                d = d.max(depth[u] + 1);
                n = n.saturating_add(size[u]);
            }
            let at = all[t].uses.first().map_or((1, 1), |u| u.1);
            if d > MAX_NESTING {
                return Err(err(
                    at,
                    format!("templates nest more than {MAX_NESTING} deep"),
                ));
            }
            if n > MAX_EXPANDED {
                return Err(err(
                    at,
                    format!("an instance would have more than {MAX_EXPANDED} nodes"),
                ));
            }
            depth[t] = d;
            size[t] = n;
        }
    }
    Ok(())
}

fn count(e: &Element) -> usize {
    1 + e.children.iter().map(count).sum::<usize>()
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
        uses: Vec::new(),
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
            "slot" => {
                let name = arg_str(c)?;
                if t.slots.contains(&name) {
                    return Err(err(c.at, format!("slot `{name}` twice")));
                }
                t.slots.push(name);
            }
            "behavior" => {
                let name = arg_str(c)?;
                if !BEHAVIORS.contains(&name.as_str()) {
                    return Err(err(c.at, format!("unknown behavior `{name}`")));
                }
                // spec 21.3: an overlay trigger reacts to a click, the hover or the press
                if name == "overlay_trigger"
                    && let Some(mode) = c.prop("mode")
                    && !matches!(mode.as_str(), Some("click" | "hover" | "press"))
                {
                    return Err(err(c.at, "`mode` is `click`, `hover` or `press`"));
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
    let mut uses = Vec::new();
    let mut parts = Vec::new();
    t.root = element(root, Kind::Root, &t, &mut count, &mut uses, &mut parts)?;
    t.uses = uses;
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

type Uses = Vec<(String, (u32, u32))>;

fn element(
    node: &Node,
    kind: Kind,
    t: &Template,
    count: &mut usize,
    uses: &mut Uses,
    parts: &mut Vec<String>,
) -> Result<Element, CompileError> {
    *count += 1;
    if *count > MAX_ELEMENTS {
        return Err(err(node.at, "too many nodes in the template"));
    }
    let node_type = match &kind {
        Kind::Node(nt) => *nt,
        Kind::Overlay { .. } => NodeType::Overlay,
        Kind::Slot(_, NodeType::Scroll) => NodeType::Scroll,
        Kind::Root | Kind::Slot(..) | Kind::Use(_) => NodeType::TemplateInstance,
    };
    // a node takes only the settings of its element (`part`, `name`, `use`, overlay's)
    let allowed: &[&str] = match &kind {
        Kind::Root => &[],
        Kind::Node(_) => &["part"],
        Kind::Slot(..) => &["part", "name", "type"],
        Kind::Use(_) => &["part", "use"],
        Kind::Overlay { .. } => &["part", "kind", "anchor"],
    };
    if let Some((k, _)) = node
        .props
        .iter()
        .find(|(k, _)| !allowed.contains(&k.as_str()))
    {
        return Err(err(
            node.at,
            format!("`{k}` is no setting of this element; use `set`"),
        ));
    }
    if let Some(p) = node.prop("part").and_then(Value::as_str) {
        if parts.iter().any(|q| q == p) {
            return Err(err(node.at, format!("part `{p}` twice")));
        }
        parts.push(p.to_owned());
    }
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
            "set" => sets(c, node_type, t, &mut e.sets)?,
            "bind" => binds(c, node_type, t, &mut e.binds)?,
            "transition" => e.transitions.push(transition(c, node_type)?),
            "node" => e.children.push(child(c, t, count, uses, parts)?),
            "overlay" => {
                let kind_name = c.prop("kind").and_then(Value::as_str).unwrap_or("popover");
                let kind = EnumInfo::by_name("OverlayKind")
                    .and_then(|o| o.value(kind_name))
                    .ok_or_else(|| err(c.at, format!("unknown overlay kind `{kind_name}`")))?;
                let anchor = c.prop("anchor").and_then(Value::as_str).map(str::to_owned);
                let overlay = Kind::Overlay { kind, anchor };
                e.children.push(element(c, overlay, t, count, uses, parts)?);
            }
            other => return Err(err(c.at, format!("unknown element `{other}`"))),
        }
    }
    Ok(e)
}

fn child(
    c: &Node,
    t: &Template,
    count: &mut usize,
    uses: &mut Uses,
    parts: &mut Vec<String>,
) -> Result<Element, CompileError> {
    let ty = arg_str(c)?;
    let kind = match ty.as_str() {
        "slot" => {
            let name = c.prop("name").and_then(Value::as_str).unwrap_or("default");
            let index = t
                .slots
                .iter()
                .position(|s| s == name)
                .ok_or_else(|| err(c.at, format!("unknown slot `{name}`")))?;
            let slot_type = c.prop("type");
            let nt = match slot_type.map(Value::as_str) {
                // spec 21.5: the DataGrid's rows always lie in a virtual scroll node
                _ if t.name == DATA_GRID && slot_type.is_some() => {
                    return Err(err(c.at, "a DataGrid slot takes no `type`"));
                }
                _ if t.name == DATA_GRID => NodeType::Scroll,
                None | Some(Some("box")) => NodeType::Box,
                Some(Some("scroll")) => NodeType::Scroll,
                Some(_) => return Err(err(c.at, "a slot's `type` is `box` or `scroll`")),
            };
            Kind::Slot(index, nt)
        }
        "template" => {
            let name = c
                .prop("use")
                .and_then(Value::as_str)
                .ok_or_else(|| err(c.at, "a nested template needs `use`"))?
                .to_owned();
            uses.push((name.clone(), c.at));
            Kind::Use(name)
        }
        name => {
            let nt = NodeType::from_name(name)
                .filter(|nt| nt.creatable() && *nt != NodeType::TemplateInstance)
                .filter(|nt| !matches!(nt, NodeType::Window | NodeType::App))
                .ok_or_else(|| err(c.at, format!("`{name}` cannot be a template node")))?;
            Kind::Node(nt)
        }
    };
    element(c, kind, t, count, uses, parts)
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

fn sets(
    c: &Node,
    node_type: NodeType,
    t: &Template,
    out: &mut Vec<Set>,
) -> Result<(), CompileError> {
    let when = match c.prop("when") {
        None => None,
        Some(v) => Some(when(&text_of(v), t).map_err(|m| err(c.at, m))?),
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

/// Every name an expression reads is a parameter, a state, `mode` or `platform`.
fn known_names(e: &Expr, t: &Template) -> Result<(), String> {
    let mut names = Vec::new();
    e.idents(&mut names);
    for n in &names {
        let known = t.params.iter().any(|p| &p.name == n)
            || state_bit(n).is_some()
            || matches!(n.as_str(), "mode" | "platform");
        if !known {
            return Err(format!("unknown name `{n}`"));
        }
    }
    Ok(())
}

fn when(text: &str, t: &Template) -> Result<When, String> {
    let e = expr::parse(text).map_err(|e| format!("`when` at {}: {}", e.at, e.message))?;
    known_names(&e, t).map_err(|m| format!("`when`: {m}"))?;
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
        known_names(&e, t).map_err(|m| err(c.at, format!("`bind {key}`: {m}")))?;
        // a state name as the target sets that state of the node (`bind checked="checked"`);
        // states the pointer and focus set are no target
        if let Some(bit) = state_bit(key) {
            if !matches!(
                key.as_str(),
                "checked" | "selected" | "expanded" | "invalid" | "disabled" | "read_only"
            ) {
                return Err(err(c.at, format!("`{key}` is set by input, not by `bind`")));
            }
            out.push(Bind {
                prop: 0,
                state: Some(bit),
                expr: e,
            });
            continue;
        }
        let info = property(key, node_type, c.at)?;
        out.push(Bind {
            prop: info.id,
            state: None,
            expr: e,
        });
    }
    Ok(())
}

fn transition(c: &Node, node_type: NodeType) -> Result<Transition, CompileError> {
    let name = arg_str(c)?;
    let info = PropertyInfo::by_name(&name)
        .filter(|i| i.anim && i.applies_to(node_type))
        .ok_or_else(|| err(c.at, format!("`{name}` cannot be animated on this node")))?;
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
pub(crate) fn length(s: &str) -> Result<[u32; 4], String> {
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

pub(crate) fn color(s: &str) -> Result<[u32; 4], String> {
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
    use std::fmt::Write as _;

    use super::*;

    #[test]
    fn the_data_grid_template_compiles() {
        let file = compile_with(include_bytes!("datagrid.kdl"), true);
        let Ok(file) = file else {
            panic!("{file:?}");
        };
        assert_eq!(data_grid(), file);
        let t = &file.templates[0];
        assert_eq!(t.name, DATA_GRID);
        assert_eq!(t.slots, ["rows"]);
        // spec 21.5 order, IDs from 0x8000 on
        let names: Vec<(&str, u16)> = t.params.iter().map(|p| (p.name.as_str(), p.id)).collect();
        assert_eq!(
            names,
            [
                ("columns", 0x8000),
                ("row_count", 0x8001),
                ("row_height", 0x8002),
                ("selection_mode", 0x8003),
                ("selection", 0x8004),
                ("focused_row", 0x8005),
                ("sort", 0x8006),
                ("tree", 0x8007),
                ("row_levels", 0x8008),
                ("row_expandable", 0x8009),
                ("row_expanded", 0x800A),
                ("first_index", 0x800B),
            ]
        );
        assert!(is_native_path("strata:DataGrid") && !is_native_path("strata:Other"));
        // the app's templates cannot take the core's names
        let own = br#"strata-template version=1
template "strata:DataGrid" {
    root {
    }
}
"#;
        assert!(compile(own).is_err());
        // the slot compiles as the `scroll` the kernel builds, and takes no other `type`
        let rows = &t.root.children[1];
        assert_eq!(rows.kind, Kind::Slot(0, NodeType::Scroll));
        let typed = std::str::from_utf8(include_bytes!("datagrid.kdl"))
            .unwrap()
            .replace(
                "node \"slot\" name=\"rows\"",
                "node \"slot\" name=\"rows\" type=\"box\"",
            );
        let e = compile_with(typed.as_bytes(), true).unwrap_err();
        assert!(e.0.contains("takes no `type`"), "{}", e.0);
    }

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
    fn uses_of_other_files_compile_and_cycles_in_the_file_do_not() {
        let file = compile(
            b"strata-template version=1\ntemplate \"A\" { root { node \"template\" use=\"Elsewhere\" } }",
        )
        .unwrap();
        assert_eq!(file.templates[0].uses[0].0, "Elsewhere");
        let e = compile(
            b"strata-template version=1\ntemplate \"A\" { root { node \"template\" use=\"B\" } }\ntemplate \"B\" { root { node \"template\" use=\"A\" } }",
        )
        .unwrap_err();
        assert!(e.0.contains("uses itself"), "{}", e.0);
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
                "strata-template version=1\ntemplate \"A\" { behavior \"overlay_trigger\" overlay=\"o\" mode=\"focus\"\n root {} }",
                "`mode`",
            ),
            (
                "strata-template version=1\ntemplate \"A\" { param \"x\" type=\"u32\" id=5\n root {} }",
                "0x8000",
            ),
            (
                "strata-template version=1\ntemplate \"A\" { slot \"s\"\n root { node \"slot\" name=\"s\" type=\"text\" } }",
                "`box` or `scroll`",
            ),
            (
                "strata-template version=1\ntemplate \"A\" { slot \"s\"\n root { node \"slot\" name=\"s\" { set virtual_count=3 } } }",
                "does not apply",
            ),
        ];
        for (text, want) in cases {
            let e = compile(text.as_bytes()).unwrap_err();
            assert!(e.0.contains(want), "{text}: {}", e.0);
        }
    }

    fn file(templates: &str) -> String {
        format!(
            "strata-template version=1
{templates}"
        )
    }

    #[test]
    fn nested_uses_are_checked_in_linear_time() {
        // every template uses the next twice: 2^40 instances if expanded naively
        let mut fan = String::new();
        for i in 0..40 {
            let _ = write!(
                fan,
                "template \"T{i}\" {{ root {{ node \"template\" use=\"T{n}\"
 node \"template\" use=\"T{n}\" }} }}
",
                n = i + 1
            );
        }
        fan.push_str(
            "template \"T40\" { root {} }
",
        );
        let start = std::time::Instant::now();
        let e = compile(file(&fan).as_bytes()).unwrap_err();
        assert!(
            e.0.contains("nest more than") || e.0.contains("more than 65536 nodes"),
            "{}",
            e.0
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        // a long chain: no deep recursion
        let mut chain = String::new();
        for i in 0..5000 {
            let _ = writeln!(
                chain,
                "template \"C{i}\" {{ root {{ node \"template\" use=\"C{}\" }} }}",
                i + 1
            );
        }
        chain.push_str(
            "template \"C5000\" { root {} }
",
        );
        assert!(compile(file(&chain).as_bytes()).is_err());
        // a wide but shallow fan-out stays within the expansion limit check
        let mut wide = String::from(
            "template \"Leaf\" { root { node \"box\"; node \"box\" } }
",
        );
        for i in 0..4 {
            let _ = write!(wide, "template \"W{i}\" {{ root {{");
            for _ in 0..60 {
                let _ = write!(
                    wide,
                    " node \"template\" use=\"{}\";",
                    if i == 0 {
                        "Leaf".to_owned()
                    } else {
                        format!("W{}", i - 1)
                    }
                );
            }
            wide.push_str(
                " } }
",
            );
        }
        let e = compile(file(&wide).as_bytes()).unwrap_err();
        assert!(e.0.contains("more than 65536 nodes"), "{}", e.0);
        // cycles and unknown names have a place
        let e = compile(
            file(
                "template \"A\" { root {
 node \"template\" use=\"B\" } }
template \"B\" { root { node \"template\" use=\"A\" } }",
            )
            .as_bytes(),
        )
        .unwrap_err();
        assert!(
            e.0.contains("uses itself") && e.0.starts_with(char::is_numeric),
            "{}",
            e.0
        );
    }

    #[test]
    fn expressions_read_known_names_only() {
        let ok = file(
            "template \"A\" { param \"n\" type=\"f32\"
 root { bind opacity=\"n-1 > 0 ? token(accent/default) : 1\" } }",
        );
        assert!(
            compile(ok.as_bytes()).is_ok(),
            "{:?}",
            compile(ok.as_bytes())
        );
        for (bad, want) in [
            ("root { set opacity=1 when=\"hoverr\" }", "unknown name"),
            ("root { bind hover=\"true\" }", "by input"),
            ("root { node \"box\" width=5 }", "no setting"),
            (
                "slot \"a\"
 slot \"a\"
 root {}",
                "twice",
            ),
            (
                "root { node \"box\" part=\"p\"; node \"box\" part=\"p\" }",
                "twice",
            ),
            (
                "root { overlay kind=\"menu\" anchor=\"x\" { node \"box\" } }",
                "",
            ),
        ] {
            let r = compile(file(&format!("template \"A\" {{ {bad} }}")).as_bytes());
            match r {
                Err(e) => assert!(e.0.contains(want) && !want.is_empty(), "{bad}: {}", e.0),
                Ok(_) => assert!(want.is_empty(), "{bad} compiled"),
            }
        }
    }
}
