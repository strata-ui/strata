//! Template instances (spec 21.2): `TEMPLATE_INSTANTIATE` builds the template's internal
//! nodes (IDs from the kernel range, not addressable by the app), slots take the app's
//! children, parameters are dynamic properties of the instance, and `set ... when` and `bind`
//! are evaluated against parameters and the instance's states whenever those change.

use std::collections::HashMap;
use std::sync::Arc;

use super::{D, Diagnostic, Kernel, diag};
use crate::nodes::{IdMap, Slot};
use crate::parser::Record;
use crate::resource::expr::{self, Env, Val};
use crate::resource::style::{Style, Token, Typography};
use crate::resource::template::{
    Element, Fixed, Kind, MAX_EXPANDED, MAX_NESTING, Param, ParamType, Template, TemplateFile, When,
};
use crate::schema::enums::unit;
use crate::schema::{
    EnumInfo, NodeId, NodeType, PropertyId, PropertyInfo, StateMask, ValueType, prop,
};
use crate::style::Value;

/// The first node ID of the kernel range (spec 05.2).
const KERNEL_FIRST: u32 = 0x8000_0000;

/// The last node ID of the kernel range.
const KERNEL_LAST: u32 = 0xFFFF_FFFE;

/// Per element node: the values it wants and the states its bindings drive.
type Wanted = Vec<(usize, u32, HashMap<u16, Value>, Vec<(u32, bool)>)>;

/// One instance of a template.
#[derive(Clone, Debug)]
pub(super) struct Instance {
    /// The template resource; 0 for a nested instance whose template no registered
    /// resource defines yet.
    resource: u32,
    /// The template's name in its file (nested instances name theirs).
    name: Option<String>,
    /// How deep it is nested in an instance the app created (0 for those).
    depth: usize,
    /// The instance the app created that it is nested in (itself for those): its nodes count
    /// against that one's `MAX_EXPANDED`.
    root: u32,
    /// The nodes its own build created (nested instances count their own).
    charged: usize,
    /// A nested instance whose template comes from another resource than its outer one's:
    /// built again when that resource is reloaded.
    foreign: bool,
    /// The properties of the instance itself a template `transition` animates.
    transitions: Vec<u16>,
    /// The compiled file, once registered.
    file: Option<Arc<TemplateFile>>,
    /// The node of every element in pre-order (the root is the instance); 0 = not built
    /// (an overlay).
    nodes: Vec<u32>,
    /// The placeholder node of every slot.
    slots: Vec<u32>,
    /// Parameter values in the template's order.
    params: Vec<Fixed>,
    /// Properties the app set on the instance itself: they win over the template's.
    app_props: Vec<u16>,
    /// The properties the template applied per element, to take back what no longer holds.
    applied: Vec<Vec<u16>>,
    /// The instance's states at the last evaluation.
    last_state: u32,
    /// The style (by identity) and theme mode of the last evaluation (spec 22.2).
    resolved: Option<(usize, String)>,
    /// Parameters the app set before the template was registered, by ID (spec 06).
    pending: Vec<(u16, Value)>,
    /// The names of the parameters the app set: a hot reload keeps only these (spec 27.4).
    app_params: Vec<String>,
}

/// What the builds of an instance the app created add up to, nested instances of every
/// resource included.
#[derive(Clone, Copy, Debug, Default)]
struct RootSize {
    /// The nodes its builds created.
    nodes: usize,
    /// Running out of `MAX_EXPANDED` was reported (again once it shrinks below).
    full_reported: bool,
    /// A nested template no resource defines was reported (again after a rebuild).
    missing_reported: bool,
}

/// The instances of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct Instances {
    map: IdMap<u32, Instance>,
    /// The next internal node ID.
    next: u32,
    /// `drag_value` drags: pointer and instance.
    drags: Vec<(u32, u32)>,
    /// The overlays of templates (spec 21.1): overlay root to its instance.
    overlays: IdMap<u32, u32>,
    /// The template overlays of each instance.
    overlays_of: IdMap<u32, Vec<u32>>,
    /// `split` drags: pointer and the offset from the pointer to the handle's center.
    grabs: Vec<(u32, f32)>,
    /// Template overlays whose instance was destroyed, to destroy after it.
    doomed: Vec<u32>,
    /// The instances of the native component DataGrid (spec 21.5).
    pub(super) grids: IdMap<u32, super::datagrid::Grid>,
    /// Per instance the app created: what its builds add up to. A fan-out of builds reports
    /// each problem once, not once per build.
    sizes: IdMap<u32, RootSize>,
    /// The roots of the subtrees moved into, within or out of the tree since the last stage
    /// 3: the choices in them may belong to another group now (spec 21.3). Past
    /// [`MOVED_LIMIT`] roots, `moved_all` stands for them.
    moved: Vec<u32>,
    moved_all: bool,
}

/// Moved subtree roots kept per stage 3; more re-check every choice.
const MOVED_LIMIT: usize = 1024;

impl Instances {
    /// The subtree at `root` moved into, within or out of the tree (`APPEND`,
    /// `INSERT_BEFORE`, `DETACH`).
    pub(super) fn note_moved(&mut self, root: u32) {
        if self.moved_all || self.moved.last() == Some(&root) {
            return;
        }
        if self.moved.len() < MOVED_LIMIT {
            self.moved.push(root);
        } else {
            self.moved.clear();
            self.moved_all = true;
        }
    }

    /// Template overlay roots and their instances.
    pub(super) fn overlay_map(&self) -> &IdMap<u32, u32> {
        &self.overlays
    }
}

/// Parameters, states, `mode`, `platform` and the style's tokens for expressions.
struct InstanceEnv<'a> {
    template: &'a Template,
    params: &'a [Fixed],
    states: u32,
    platform: u32,
    style: &'a Style,
    mode: &'a str,
}

fn f32_word(w: u32) -> f64 {
    f64::from(f32::from_bits(w))
}

impl Env for InstanceEnv<'_> {
    fn get(&self, name: &str) -> Option<Val> {
        if let Some((p, v)) = self
            .template
            .params
            .iter()
            .zip(self.params)
            .find(|(p, _)| p.name == name)
        {
            return param_val(p, v);
        }
        match name {
            // spec 22.2: the theme mode of the instance's window
            "mode" => Some(Val::Str(self.mode.to_owned())),
            "platform" => EnumInfo::by_name("Platform")
                .and_then(|e| {
                    e.names
                        .get(usize::try_from(self.platform.checked_sub(e.start)?).ok()?)
                })
                .map(|n| Val::Str((*n).to_owned())),
            state => {
                let bit = EnumInfo::by_name("StateMask")?.value(state)?;
                Some(Val::Bool(self.states & bit != 0))
            }
        }
    }

    fn token(&self, name: &str) -> Option<Val> {
        self.style.val(name, self.mode)
    }
}

/// A parameter's value for expressions.
fn param_val(param: &Param, value: &Fixed) -> Option<Val> {
    match (param.ty, value) {
        (ParamType::Bool, Fixed::Words(w)) => Some(Val::Bool(w[0] != 0)),
        (ParamType::F32, Fixed::Words(w)) => Some(Val::Num(f32_word(w[0]))),
        (ParamType::I32, Fixed::Words(w)) => {
            Some(Val::Num(f64::from(i32::from_ne_bytes(w[0].to_ne_bytes()))))
        }
        (ParamType::U32 | ParamType::Resource | ParamType::Node, Fixed::Words(w)) => {
            Some(Val::Num(f64::from(w[0])))
        }
        (ParamType::Enum(e), Fixed::Words(w)) => {
            let i = usize::try_from(w[0].checked_sub(e.start)?).ok()?;
            e.names.get(i).map(|n| Val::Str((*n).to_owned()))
        }
        (ParamType::Color, Fixed::Words(w)) => Some(Val::Color(w.map(f32::from_bits))),
        (ParamType::Length, Fixed::Words(w)) => Some(Val::Len(f32::from_bits(w[0]), w[1])),
        (ParamType::String | ParamType::Data, Fixed::Bytes(b)) => {
            Some(Val::Str(String::from_utf8_lossy(b).into_owned()))
        }
        _ => None,
    }
}

/// An expression's value as a value of property type `ty`.
fn to_value(info: &PropertyInfo, v: &Val) -> Option<Value> {
    #[expect(clippy::cast_possible_truncation, reason = "property values are f32")]
    let f = |n: f64| (n as f32).to_bits();
    let words = match (info.ty, v) {
        (ValueType::String | ValueType::Data(_), Val::Str(s)) => {
            return Some(Value::Data(Arc::from(s.as_bytes())));
        }
        (ValueType::Bool, v) => [u32::from(v.truthy()), 0, 0, 0],
        (ValueType::F32, Val::Num(n)) => [f(*n), 0, 0, 0],
        (ValueType::F32, Val::Len(n, u)) if *u == unit::PX => [n.to_bits(), 0, 0, 0],
        (ValueType::Length, Val::Num(n)) => [f(*n), unit::PX, 0, 0],
        (ValueType::Length, Val::Len(n, u)) => [n.to_bits(), *u, 0, 0],
        (ValueType::Vec4, Val::Len(n, u)) if *u == unit::PX => [n.to_bits(); 4],
        (ValueType::Vec4, Val::Num(n)) => [f(*n); 4],
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked to fit"
        )]
        (ValueType::U32 | ValueType::Resource | ValueType::Node, Val::Num(n))
            if (0.0..=f64::from(u32::MAX)).contains(n) =>
        {
            [*n as u32, 0, 0, 0]
        }
        #[expect(clippy::cast_possible_truncation, reason = "checked to fit")]
        (ValueType::I32, Val::Num(n))
            if (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(n) =>
        {
            [u32::from_ne_bytes((*n as i32).to_ne_bytes()), 0, 0, 0]
        }
        (ValueType::Enum(e) | ValueType::Flags(e), Val::Str(s)) => [e.info()?.value(s)?, 0, 0, 0],
        (ValueType::Color, Val::Color(c)) => c.map(f32::to_bits),
        _ => return None,
    };
    let (value, _) = crate::style::validate_fixed(info, words).ok()?;
    Some(Value::Fixed(value))
}

fn fixed_value(info: &PropertyInfo, v: &Fixed, style: &Style, mode: &str) -> Option<Value> {
    match v {
        Fixed::Words(w) if !info.ty.is_data() => Some(Value::Fixed(*w)),
        Fixed::Bytes(b) if info.ty.is_data() => Some(Value::Data(Arc::from(b.as_slice()))),
        // spec 22: a token's value in the mode, as the property's type
        Fixed::Token(name) => token_value(info, style, name, mode),
        _ => None,
    }
}

/// A token's value for a property, only where the kinds fit (spec 22.4): colors for colors,
/// lengths for lengths and px numbers (all four values of a `vec4`), durations for numbers,
/// easings for the `Easing` enum, shadows for `ShadowList`.
fn token_value(info: &PropertyInfo, style: &Style, name: &str, mode: &str) -> Option<Value> {
    let px = |w: &[u32; 4]| (w[1] == unit::PX).then_some(w[0]);
    let words = match (style.tokens.get(name)?, info.ty) {
        (Token::Color { .. }, ValueType::Color) => style.color(name, mode)?.map(f32::to_bits),
        (Token::Length(w), ValueType::Length) => *w,
        (Token::Length(w), ValueType::F32) => [px(w)?, 0, 0, 0],
        (Token::Length(w), ValueType::Vec2) => [px(w)?, px(w)?, 0, 0],
        (Token::Length(w), ValueType::Vec4) => [px(w)?; 4],
        (Token::Duration(ms), ValueType::F32) => [ms.to_bits(), 0, 0, 0],
        (Token::Easing(e), ValueType::Enum(en)) if en.info()?.name == "Easing" => {
            [en.info()?.value(e)?, 0, 0, 0]
        }
        (Token::Shadow(_), ValueType::Data(crate::schema::DataFormat::ShadowList)) => {
            return style
                .shadow_list(name, mode)
                .map(|b| Value::Data(Arc::from(b)));
        }
        _ => return None,
    };
    let (value, _) = crate::style::validate_fixed(info, words).ok()?;
    Some(Value::Fixed(value))
}

/// The font properties a typography token sets (spec 22.4).
pub(super) fn typography_values(t: &Typography) -> Vec<(u16, Value)> {
    let mut family = Vec::new();
    family.extend(u32::try_from(t.family.len()).unwrap_or(0).to_le_bytes());
    for f in &t.family {
        family.extend(u32::try_from(f.len()).unwrap_or(0).to_le_bytes());
        family.extend(f.as_bytes());
        family.resize(family.len().next_multiple_of(4), 0);
    }
    vec![
        (prop::FONT_FAMILY, Value::Data(Arc::from(family))),
        (prop::FONT_SIZE, Value::Fixed([t.size.to_bits(), 0, 0, 0])),
        (
            prop::FONT_WEIGHT,
            Value::Fixed([t.weight.to_bits(), 0, 0, 0]),
        ),
        (prop::LINE_HEIGHT, Value::Fixed(t.line_height)),
        (
            prop::LETTER_SPACING,
            Value::Fixed([t.letter_spacing.to_bits(), 0, 0, 0]),
        ),
    ]
}

/// The elements of a template in pre-order with the index of their parent (the root's is
/// its own).
fn preorder(t: &Template) -> Vec<(&Element, usize)> {
    let mut out = Vec::new();
    let mut stack = vec![(&t.root, 0usize)];
    while let Some((e, parent)) = stack.pop() {
        let me = out.len();
        out.push((e, parent));
        stack.extend(e.children.iter().rev().map(|c| (c, me)));
    }
    out
}

/// The template of `name` in `file` (the first without a name).
fn template_of<'a>(file: &'a TemplateFile, name: Option<&str>) -> Option<&'a Template> {
    match name {
        None => file.templates.first(),
        Some(n) => file.templates.iter().find(|t| t.name == n),
    }
}

impl Kernel {
    /// The template a nested instance names (spec 21.1): of its outer template's file, else
    /// of the registered template resource with the lowest ID that defines it.
    fn template_for_use(
        &self,
        name: &str,
        resource: u32,
        file: &Arc<TemplateFile>,
    ) -> Option<(u32, Arc<TemplateFile>)> {
        if template_of(file, Some(name)).is_some() {
            return Some((resource, Arc::clone(file)));
        }
        self.template_providing(name)
    }

    /// `TEMPLATE_INSTANTIATE` (spec 06, 21.2): a `template_instance` node; built now when the
    /// template is registered, else at its registration.
    pub(super) fn template_instantiate(&mut self, r: Record) -> Result<(), Diagnostic> {
        let id = NodeId(r.node);
        if !id.is_app_assignable() {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("node {}: id outside the app range (spec 05.2)", r.node),
            ));
        }
        if !self.resource_exists(r.a) {
            return Err(diag(
                D::UnknownResource,
                r.node,
                format!("node {}: resource {} does not exist", r.node, r.a),
            ));
        }
        if !self.resource_may_be_template(r.a) {
            return Err(diag(
                D::TemplateError,
                r.node,
                format!("node {}: resource {} is no template", r.node, r.a),
            ));
        }
        self.new_node(r.node, NodeType::TemplateInstance)?;
        self.instances.map.insert(
            r.node,
            Instance {
                resource: r.a,
                name: None,
                depth: 0,
                root: r.node,
                charged: 0,
                foreign: false,
                transitions: Vec::new(),
                file: None,
                nodes: Vec::new(),
                slots: Vec::new(),
                params: Vec::new(),
                app_props: Vec::new(),
                applied: Vec::new(),
                last_state: u32::MAX,
                resolved: None,
                pending: Vec::new(),
                app_params: Vec::new(),
            },
        );
        if let Some(file) = self.template_file(r.a) {
            self.build_instance(r.node, &file);
        }
        Ok(())
    }

    pub(super) fn new_node(&mut self, id: u32, node_type: NodeType) -> Result<Slot, Diagnostic> {
        let slot = self
            .nodes
            .create(NodeId(id), node_type)
            .map_err(|e| super::tree_diag(e, id))?;
        self.store.clear(slot);
        if let Some(s) = self.states.get_mut(slot.index()) {
            *s = StateMask::BASE;
        }
        Ok(slot)
    }

    /// A template resource loaded again (hot reload, spec 27.4): every instance the app
    /// created from it is built again with its parameters and the app's children.
    pub(super) fn instances_rebuild(&mut self, resource: u32) {
        let Some(file) = self.template_file(resource) else {
            return;
        };
        let mut ids: Vec<u32> = self
            .instances
            .map
            .iter()
            .filter(|(id, i)| {
                i.resource == resource && i.file.is_some() && (!is_internal(**id) || i.foreign)
            })
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        for id in ids {
            self.instance_unbuild(id, &file);
            self.build_instance(id, &file);
        }
        self.waiting_uses_build(resource, &file);
    }

    /// Nested instances waiting for a template no resource defined are built when `resource`
    /// defines it (spec 21.1).
    fn waiting_uses_build(&mut self, resource: u32, file: &Arc<TemplateFile>) {
        let mut waiting: Vec<u32> = self
            .instances
            .map
            .iter()
            .filter(|(_, i)| {
                i.resource == 0
                    && i.file.is_none()
                    && i.name
                        .as_deref()
                        .is_some_and(|n| template_of(file, Some(n)).is_some())
            })
            .map(|(id, _)| *id)
            .collect();
        waiting.sort_unstable();
        for id in waiting {
            if let Some(inst) = self.instances.map.get_mut(&id) {
                inst.resource = resource;
                inst.foreign = true;
            }
            self.build_instance(id, file);
        }
    }

    /// Takes an instance apart for a new build: the app's children go back to the instance
    /// (with their slot index), the template's nodes and what it set are removed, and the
    /// parameters wait for the build by ID.
    fn instance_unbuild(&mut self, id: u32, new_file: &TemplateFile) {
        let Some(inst) = self.instances.map.get(&id) else {
            return;
        };
        let (Some(file), Some(slot)) = (inst.file.clone(), self.nodes.slot(NodeId(id))) else {
            return;
        };
        let Some(t) = template_of(&file, inst.name.as_deref()) else {
            return;
        };
        let new = template_of(new_file, inst.name.as_deref());
        // only what the app set comes along, by name and only where the type stayed (the IDs
        // may shift; a default the file changes takes effect)
        let pending: Vec<(u16, Value)> = t
            .params
            .iter()
            .zip(&inst.params)
            .filter(|(p, _)| inst.app_params.contains(&p.name))
            .filter_map(|(p, v)| {
                let target = new?
                    .params
                    .iter()
                    .find(|n| n.name == p.name && n.ty == p.ty)?;
                match v {
                    Fixed::Words(w) => Some((target.id, Value::Fixed(*w))),
                    Fixed::Bytes(b) => Some((target.id, Value::Data(Arc::from(b.as_slice())))),
                    Fixed::Token(_) => None,
                }
            })
            .collect();
        let new_slots = new.map_or(0, |n| n.slots.len());
        let slots = inst.slots.clone();
        // what the template set on the instance, behaviors' defaults included
        let mut own: Vec<u16> = inst.applied.first().cloned().unwrap_or_default();
        own.extend([
            prop::FOCUSABLE,
            prop::TAB_INDEX,
            prop::ACTIVATABLE,
            prop::FOCUS_SCOPE,
            prop::WINDOW_ROLE,
            prop::VALUE_NOW,
            prop::VALUE_MIN,
            prop::VALUE_MAX,
        ]);
        let app_props = inst.app_props.clone();
        let (root, charged) = (inst.root, inst.charged);
        for p in inst.transitions.clone() {
            self.template_transition_removed(id, p);
        }
        self.uncharge(root, charged);
        if root == id
            && let Some(size) = self.instances.sizes.get_mut(&root)
        {
            size.missing_reported = false;
        }
        if slots.len() > new_slots {
            self.instance_diag(
                D::TemplateError,
                id,
                format!(
                    "node {id}: the reloaded template has {new_slots} slots; children of the \
                     others stay hidden"
                ),
            );
        }
        // the app's children come back to the instance, their slot index kept
        for (k, holder) in slots.iter().enumerate() {
            let Some(holder) = self.nodes.slot(NodeId(*holder)) else {
                continue;
            };
            let kids: Vec<Slot> = self.nodes.children(holder).collect();
            for child in kids {
                if self
                    .nodes
                    .append(slot, child, u32::try_from(k).unwrap_or(0))
                    .is_ok()
                {
                    self.layout_touch(child, None);
                }
            }
        }
        // the template's nodes go, overlays included
        let internal: Vec<Slot> = self
            .nodes
            .children(slot)
            .filter(|c| is_internal(self.nodes.id(*c).0))
            .collect();
        for c in internal {
            let gone = self.nodes.destroy(c);
            self.forget(&gone);
        }
        for o in self.instances.overlays_of.remove(&id).unwrap_or_default() {
            self.instances.overlays.remove(&o);
            if let Some(s) = self.nodes.slot(NodeId(o)) {
                self.overlay_destroying(o);
                let gone = self.nodes.destroy(s);
                self.forget(&gone);
            }
        }
        // what the old template set on the instance itself, unless the app set it
        for p in own.into_iter().filter(|p| !app_props.contains(p)) {
            self.store.reset(slot, Some(PropertyId(p)), None);
        }
        self.layout_rechild(Some(slot));
        self.layout_touch(slot, None);
        if let Some(inst) = self.instances.map.get_mut(&id) {
            inst.file = None;
            inst.nodes.clear();
            inst.slots.clear();
            inst.params.clear();
            inst.applied.clear();
            inst.last_state = u32::MAX;
            inst.resolved = None;
            inst.pending = pending;
            inst.app_params.clear();
            inst.transitions.clear();
            inst.charged = 0;
        }
    }

    /// A template resource was registered: its waiting instances are built.
    pub(super) fn template_registered(&mut self, resource: u32) {
        let Some(file) = self.template_file(resource) else {
            return;
        };
        let mut waiting: Vec<u32> = self
            .instances
            .map
            .iter()
            .filter(|(_, i)| i.resource == resource && i.file.is_none())
            .map(|(id, _)| *id)
            .collect();
        waiting.sort_unstable();
        for id in waiting {
            self.build_instance(id, &file);
        }
        self.waiting_uses_build(resource, &file);
    }

    pub(super) fn alloc_internal(&mut self) -> Option<u32> {
        // IDs are not reused while the kernel lives; the range holds 2^31 of them
        let id = KERNEL_FIRST.checked_add(self.instances.next)?;
        if id > KERNEL_LAST {
            return None;
        }
        self.instances.next += 1;
        Some(id)
    }

    /// Takes `n` nodes of an instance off the size of the instance the app created.
    fn uncharge(&mut self, root: u32, n: usize) {
        if let Some(size) = self.instances.sizes.get_mut(&root) {
            size.nodes = size.nodes.saturating_sub(n);
            size.full_reported &= size.nodes >= MAX_EXPANDED;
        }
    }

    /// Creates the internal nodes of an instance and evaluates it. All builds of an instance
    /// the app created, nested ones of other resources and later ones included, share its
    /// `MAX_EXPANDED` nodes, so templates of several resources that use each other stay
    /// bounded (spec 26.2).
    fn build_instance(&mut self, id: u32, file: &Arc<TemplateFile>) {
        let Some((name, root)) = self
            .instances
            .map
            .get(&id)
            .map(|i| (i.name.clone(), i.root))
        else {
            return;
        };
        let Some(t) = template_of(file, name.as_deref()) else {
            return;
        };
        // children the app attached before the build move into their slots afterwards
        let early: Vec<(Slot, u32)> = self
            .nodes
            .slot(NodeId(id))
            .map(|s| {
                self.nodes
                    .children(s)
                    .map(|c| (c, self.nodes.slot_of(c)))
                    .collect()
            })
            .unwrap_or_default();
        // one node per element in the pre-order `evaluate` walks; a skipped element
        // (overlay, limit) skips its whole subtree
        let order = preorder(t);
        let mut nodes = vec![0u32; order.len()];
        nodes[0] = id;
        let mut slots = vec![0u32; t.slots.len()];
        let mut nested = Vec::new();
        let mut overlays: Vec<(u32, u32, Option<String>)> = Vec::new();
        let mut exhausted = false;
        let mut full = false;
        let mut charged = 0;
        for (i, (e, parent)) in order.iter().enumerate().skip(1) {
            let parent_node = nodes[*parent];
            let node_type = match &e.kind {
                // a DataGrid's slot compiles as a `scroll` (spec 21.5)
                Kind::Node(nt) | Kind::Slot(_, nt) => Some(*nt),
                Kind::Use(_) => Some(NodeType::TemplateInstance),
                Kind::Overlay { .. } => Some(NodeType::Overlay),
                Kind::Root => None,
            };
            let (Some(node_type), true) = (node_type, parent_node != 0) else {
                continue;
            };
            if self.instances.sizes.entry(root).or_default().nodes >= MAX_EXPANDED {
                full = true;
                continue;
            }
            let Some(node) = self.alloc_internal() else {
                exhausted = true;
                continue;
            };
            if let Some(size) = self.instances.sizes.get_mut(&root) {
                size.nodes += 1;
            }
            charged += 1;
            // a template overlay is a root of its own, opened in the instance's window
            if let Kind::Overlay { kind, anchor } = &e.kind {
                if self.new_node(node, NodeType::Overlay).is_err() {
                    exhausted = true;
                    continue;
                }
                self.overlay_created(node);
                self.instances.overlays.insert(node, id);
                self.instances.overlays_of.entry(id).or_default().push(node);
                overlays.push((node, *kind, anchor.clone()));
                nodes[i] = node;
                continue;
            }
            let (Ok(child), Some(parent_slot)) = (
                self.new_node(node, node_type),
                self.nodes.slot(NodeId(parent_node)),
            ) else {
                exhausted = true;
                continue;
            };
            if self.nodes.append(parent_slot, child, 0).is_err() {
                exhausted = true;
                continue;
            }
            self.layout_rechild(Some(parent_slot));
            nodes[i] = node;
            match &e.kind {
                Kind::Slot(k, _) => {
                    if let Some(s) = slots.get_mut(*k) {
                        *s = node;
                    }
                }
                Kind::Use(name) => nested.push((node, name.clone())),
                _ => {}
            }
        }
        if let Some(inst) = self.instances.map.get_mut(&id) {
            inst.charged += charged;
        }
        if full && let Some(size) = self.instances.sizes.get_mut(&root) {
            let first = !size.full_reported;
            size.full_reported = true;
            if first {
                self.instance_diag(
                    D::LimitExceeded,
                    root,
                    format!(
                        "node {root}: the instance's nodes, nested templates included, exceed \
                         {MAX_EXPANDED}"
                    ),
                );
            }
        }
        if exhausted {
            self.instance_diag(
                D::LimitExceeded,
                id,
                format!("node {id}: the template's nodes exceed the node limits (spec 05.7)"),
            );
        }
        let defaults: Vec<Fixed> = t.params.iter().map(|p| p.default.clone()).collect();
        if let Some(inst) = self.instances.map.get_mut(&id) {
            inst.file = Some(Arc::clone(file));
            inst.applied = vec![Vec::new(); nodes.len()];
            inst.nodes = nodes;
            inst.slots = slots;
            // parameters the app set before the build keep their values
            let mut params = defaults;
            for (i, v) in std::mem::take(&mut inst.params).into_iter().enumerate() {
                if let Some(slot) = params.get_mut(i) {
                    *slot = v;
                }
            }
            inst.params = params;
            inst.last_state = u32::MAX;
        }
        // spec 16.5: kind and anchor of the template's overlays
        for (node, kind, anchor) in overlays {
            let Some(slot) = self.nodes.slot(NodeId(node)) else {
                continue;
            };
            let anchor = anchor.and_then(|a| self.part_node(id, &a)).unwrap_or(id);
            for (p, w) in [(prop::OVERLAY_KIND, kind), (prop::ANCHOR, anchor)] {
                self.store.set(
                    slot,
                    PropertyId(p),
                    StateMask::BASE,
                    Value::Fixed([w, 0, 0, 0]),
                );
            }
        }
        // parameters set while the template loaded
        let pending = self
            .instances
            .map
            .get_mut(&id)
            .map(|i| std::mem::take(&mut i.pending))
            .unwrap_or_default();
        for (prop_id, value) in pending {
            if let Err(d) = self.instance_set(id, prop_id, &value) {
                self.instance_diag(d.code, id, d.message);
            }
        }
        for (child, index) in early {
            if let Some(target) = self
                .slot_node(id, index)
                .and_then(|n| self.nodes.slot(NodeId(n)))
                && self.nodes.append(target, child, 0).is_ok()
            {
                self.layout_rechild(Some(target));
                self.layout_touch(child, None);
            }
        }
        if let Some(s) = self.nodes.slot(NodeId(id)) {
            self.layout_rechild(Some(s));
        }
        let (resource, depth) = self
            .instances
            .map
            .get(&id)
            .map_or((0, 0), |i| (i.resource, i.depth + 1));
        let mut missing: Vec<String> = Vec::new();
        for (node, name) in nested {
            // spec 21.1: the template comes from this file or another registered resource;
            // one no resource defines yet is built when one does
            let found = self.template_for_use(&name, resource, file);
            let deep = depth > MAX_NESTING;
            self.instances.map.insert(
                node,
                Instance {
                    resource: found.as_ref().filter(|_| !deep).map_or(0, |f| f.0),
                    foreign: found.as_ref().is_some_and(|f| f.0 != resource),
                    // too deep: never built
                    name: (!deep).then(|| name.clone()),
                    depth,
                    root,
                    charged: 0,
                    transitions: Vec::new(),
                    file: None,
                    nodes: Vec::new(),
                    slots: Vec::new(),
                    params: Vec::new(),
                    app_props: Vec::new(),
                    applied: Vec::new(),
                    last_state: u32::MAX,
                    resolved: None,
                    pending: Vec::new(),
                    app_params: Vec::new(),
                },
            );
            match found {
                _ if deep => self.instance_diag(
                    D::TemplateError,
                    node,
                    format!("node {node}: templates nest more than {MAX_NESTING} deep"),
                ),
                Some((_, nested_file)) => self.build_instance(node, &nested_file),
                None => missing.push(name),
            }
        }
        let report = !missing.is_empty()
            && self
                .instances
                .sizes
                .get_mut(&root)
                .is_some_and(|size| !std::mem::replace(&mut size.missing_reported, true));
        if let Some(first) = missing.first().filter(|_| report) {
            let more = match missing.len() - 1 {
                0 => String::new(),
                n => format!(" (and {n} more uses)"),
            };
            let mut d = diag(
                D::TemplateError,
                root,
                format!(
                    "node {root}: no registered template resource defines `{first}`{more}; it is \
                     built when one does"
                ),
            );
            d.warning = true;
            self.push_load_diag(&d);
        }
        self.evaluate(id);
        self.template_transitions(id, t);
        self.behaviors_built(id);
        if t.name == crate::resource::template::DATA_GRID {
            self.grid_built(id);
        }
    }

    /// The `transition` elements of a template act like `SET_TRANSITION` on the nodes of
    /// their elements (spec 21.1), from the values the build gave them on.
    fn template_transitions(&mut self, id: u32, t: &Template) {
        let nodes = self
            .instances
            .map
            .get(&id)
            .map(|i| i.nodes.clone())
            .unwrap_or_default();
        let mut own = Vec::new();
        for (i, (e, _)) in preorder(t).into_iter().enumerate() {
            let node = nodes.get(i).copied().unwrap_or(0);
            if node == 0 {
                continue;
            }
            for tr in &e.transitions {
                if node != id {
                    self.nested_transition_replaced(node, tr.prop);
                }
                if self.template_transition(node, tr) && node == id {
                    own.push(tr.prop);
                }
            }
        }
        if let Some(inst) = self.instances.map.get_mut(&id) {
            inst.transitions = own;
        }
    }

    /// An outer template's `transition` on a nested instance wins over the one the nested
    /// template installed there, like its `set` and `bind` do.
    fn nested_transition_replaced(&mut self, node: u32, prop: u16) {
        let Some(inst) = self.instances.map.get_mut(&node) else {
            return;
        };
        let before = inst.transitions.len();
        inst.transitions.retain(|p| *p != prop);
        if inst.transitions.len() != before {
            self.template_transition_removed(node, prop);
        }
    }

    /// A transition the app set or removed on an instance (`SET_TRANSITION`) wins over the
    /// template's, also when the instance is built again.
    pub(super) fn instance_transition_taken(&mut self, node: u32, prop: u16) {
        if let Some(inst) = self.instances.map.get_mut(&node) {
            inst.transitions.retain(|p| *p != prop);
        }
    }

    /// Applies `set` and `bind` of an instance for its current parameters and states.
    fn evaluate(&mut self, id: u32) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        let states = self.state(slot).0;
        let platform = self.info.platform;
        let style = self.active_style();
        let mode = self.mode_of(self.window_of_slot(slot));
        let Some(inst) = self.instances.map.get(&id) else {
            return;
        };
        let Some(file) = inst.file.clone() else {
            return;
        };
        let Some(t) = template_of(&file, inst.name.as_deref()) else {
            return;
        };
        let env = InstanceEnv {
            template: t,
            params: &inst.params,
            states,
            platform,
            style: &style,
            mode: &mode,
        };
        // the wanted values per element node, in the pre-order of `nodes`
        let elements: Vec<&Element> = preorder(t).into_iter().map(|(e, _)| e).collect();
        let mut wanted: Wanted = Vec::new();
        for (i, e) in elements.iter().enumerate() {
            let node = inst.nodes.get(i).copied().unwrap_or(0);
            if node == 0 {
                continue;
            }
            let mut values = HashMap::new();
            let mut bits = Vec::new();
            for s in &e.sets {
                let holds = match &s.when {
                    None => true,
                    Some(When::States(mask)) => states & mask == *mask,
                    Some(When::Expr(x)) => expr::eval(x, &env).is_some_and(|v| v.truthy()),
                };
                if !holds {
                    continue;
                }
                // `style="token(type/body)"` (property 0) sets all font properties
                if s.prop == 0 {
                    if let Fixed::Token(name) = &s.value
                        && let Some(t) = style.typography(name)
                    {
                        values.extend(typography_values(t));
                    }
                    continue;
                }
                if let Some(info) = PropertyInfo::get(s.prop)
                    && let Some(v) = fixed_value(info, &s.value, &style, &mode)
                {
                    values.insert(s.prop, v);
                }
            }
            for b in &e.binds {
                let Some(v) = expr::eval(&b.expr, &env) else {
                    continue;
                };
                if let Some(bit) = b.state {
                    bits.push((bit, v.truthy()));
                } else if let Some(info) = PropertyInfo::get(b.prop)
                    && let Some(value) = to_value(info, &v)
                {
                    values.insert(b.prop, value);
                }
            }
            wanted.push((i, node, values, bits));
        }
        let app_props = inst.app_props.clone();
        let applied_before = inst.applied.clone();
        let mut applied_now = vec![Vec::new(); applied_before.len()];
        for (i, node, values, bits) in wanted {
            let Some(nslot) = self.nodes.slot(NodeId(node)) else {
                continue;
            };
            // the outer template's values on a nested instance win over its own
            let nested = node != id && self.instances.map.contains_key(&node);
            for (bit, on) in bits {
                self.instance_state_bit(nslot, bit, on);
            }
            let mut props: Vec<(u16, Value)> = values.into_iter().collect();
            props.sort_unstable_by_key(|(p, _)| *p);
            for (p, v) in props {
                // the app's values on the instance itself win (spec 21.1 precedence)
                if node == id && app_props.contains(&p) {
                    continue;
                }
                if let Some(list) = applied_now.get_mut(i) {
                    list.push(p);
                }
                if nested
                    && let Some(inner) = self.instances.map.get_mut(&node)
                    && !inner.app_props.contains(&p)
                {
                    inner.app_props.push(p);
                }
                if self.store.own(nslot, PropertyId(p), StateMask::BASE) != Some(&v) {
                    // what setting the property does besides storing it
                    if let (Some(info), Value::Fixed(w)) = (PropertyInfo::get(p), &v) {
                        if p == prop::IMAGE {
                            self.resource_used(node, w[0]);
                        }
                        self.note_transform(node, info);
                    }
                    self.store.set(nslot, PropertyId(p), StateMask::BASE, v);
                    self.touch(nslot, p);
                    self.layout_touch(nslot, Some(p));
                    self.transitions_after_set(node, Some(p));
                }
            }
            // what the template set before and no longer wants goes back to the default
            for p in applied_before.get(i).map(Vec::as_slice).unwrap_or_default() {
                let still = applied_now.get(i).is_some_and(|l| l.contains(p));
                if !(still || (node == id && app_props.contains(p))) {
                    if nested && let Some(inner) = self.instances.map.get_mut(&node) {
                        inner.app_props.retain(|q| q != p);
                    }
                    self.store
                        .reset(nslot, Some(PropertyId(*p)), Some(StateMask::BASE));
                    self.layout_touch(nslot, Some(*p));
                    self.transitions_after_set(node, Some(*p));
                }
            }
        }
        if let Some(inst) = self.instances.map.get_mut(&id) {
            inst.applied = applied_now;
            inst.last_state = states;
            inst.resolved = Some((Arc::as_ptr(&style) as usize, mode));
        }
    }

    fn instance_state_bit(&mut self, slot: Slot, bit: u32, on: bool) {
        let index = slot.index();
        if self.states.len() <= index {
            self.states.resize(index + 1, StateMask::BASE);
        }
        let old = self.states[index].0;
        let new = if on { old | bit } else { old & !bit };
        if new != old {
            self.states[index] = StateMask(new);
            self.layout_touch(slot, None);
        }
    }

    /// Instances whose states changed are evaluated again (stage 3 of spec 10.2).
    pub(super) fn instances_after_states(&mut self) {
        if self.instances.map.is_empty() {
            return;
        }
        // spec 21.3: a choice inserted into its group after it was built (the usual mount
        // order) shows whether it holds the group's value from the first frame
        let roots = std::mem::take(&mut self.instances.moved);
        let choices = if std::mem::take(&mut self.instances.moved_all) {
            self.instances_with("choice")
        } else {
            self.choices_under(&roots)
        };
        for c in choices {
            self.behavior_states(c);
        }
        // spec 22.2: an instance whose style or mode differs from its last evaluation (a new
        // style or mode, or a move to another window) resolves its tokens again; checked when
        // the theme or the tree changed
        if self.theme_changed() || self.layout_pending() {
            let key = Arc::as_ptr(&self.active_style()) as usize;
            let mut modes: IdMap<u32, String> = IdMap::default();
            let mut stale: Vec<u32> = Vec::new();
            for (&id, inst) in &self.instances.map {
                if inst.file.is_none() {
                    continue;
                }
                let window = self
                    .nodes
                    .slot(NodeId(id))
                    .and_then(|s| self.window_of_slot(s));
                let mode = modes
                    .entry(window.unwrap_or(0))
                    .or_insert_with(|| self.mode_of(window));
                if inst.resolved.as_ref() != Some(&(key, mode.clone())) {
                    stale.push(id);
                }
            }
            stale.sort_unstable();
            for id in stale {
                self.evaluate(id);
            }
        }
        let mut changed: Vec<u32> = self
            .instances
            .map
            .iter()
            .filter(|(id, inst)| {
                inst.file.is_some()
                    && self
                        .nodes
                        .slot(NodeId(**id))
                        .is_some_and(|s| self.state(s).0 != inst.last_state)
            })
            .map(|(id, _)| *id)
            .collect();
        changed.sort_unstable();
        for id in changed {
            self.evaluate(id);
        }
    }

    /// A `SET` or `SET_DATA` on an instance: a parameter (dynamic ID) changes the instance;
    /// another property is the app's and wins over the template's. True when it was a
    /// parameter.
    pub(super) fn instance_set(
        &mut self,
        node: u32,
        prop_id: u16,
        value: &Value,
    ) -> Result<bool, Diagnostic> {
        let Some(inst) = self.instances.map.get_mut(&node) else {
            return Ok(false);
        };
        if prop_id < crate::resource::template::DYNAMIC_FIRST {
            if !inst.app_props.contains(&prop_id) {
                inst.app_props.push(prop_id);
            }
            return Ok(false);
        }
        let Some(file) = inst.file.clone() else {
            // not built yet: kept by ID and applied at the build (spec 06)
            inst.pending.retain(|(id, _)| *id != prop_id);
            inst.pending.push((prop_id, value.clone()));
            return Ok(true);
        };
        let Some(t) = template_of(&file, inst.name.as_deref()) else {
            return Ok(false);
        };
        let Some(i) = t.params.iter().position(|p| p.id == prop_id) else {
            return Err(diag(
                D::UnknownProperty,
                node,
                format!("node {node}: the template has no parameter 0x{prop_id:04x}"),
            ));
        };
        let p = &t.params[i];
        let fixed = match (p.ty.is_data(), value) {
            (true, Value::Data(d)) => Fixed::Bytes(d.to_vec()),
            (false, Value::Fixed(w)) => {
                if let ParamType::Enum(e) = p.ty
                    && !e.contains(w[0])
                {
                    return Err(diag(
                        D::InvalidValue,
                        node,
                        format!("node {node}: {} is no {}", w[0], e.name),
                    ));
                }
                Fixed::Words(*w)
            }
            _ => {
                return Err(diag(
                    D::InvalidValue,
                    node,
                    format!("node {node}: parameter `{}` takes another command", p.name),
                ));
            }
        };
        if let Some(slot) = inst.params.get_mut(i) {
            *slot = fixed;
        }
        if !inst.app_params.contains(&p.name) {
            inst.app_params.push(p.name.clone());
        }
        // spec 21.5: the app's own focus or selection is where the next Shift range starts
        if matches!(p.name.as_str(), "focused_row" | "selection")
            && let Some(g) = self.instances.grids.get_mut(&node)
        {
            g.anchor = None;
        }
        self.evaluate(node);
        self.behavior_param_changed(node);
        Ok(true)
    }

    /// `RESET` of an instance's parameter (`prop`) or of all (`None`): the defaults return.
    pub(super) fn instance_reset(&mut self, node: u32, prop_id: Option<u16>) {
        // the app's own value counts only while its BASE value exists
        let base_left = |k: &Self, p: u16| {
            k.nodes
                .slot(NodeId(node))
                .is_some_and(|s| k.store.own(s, PropertyId(p), StateMask::BASE).is_some())
        };
        let gone: Vec<u16> = self.instances.map.get(&node).map_or_else(Vec::new, |inst| {
            inst.app_props
                .iter()
                .copied()
                .filter(|p| !base_left(self, *p))
                .collect()
        });
        let Some(inst) = self.instances.map.get_mut(&node) else {
            return;
        };
        inst.app_props.retain(|p| !gone.contains(p));
        // before the build: forget what was set meanwhile
        inst.pending
            .retain(|(id, _)| prop_id.is_some_and(|p| p != *id));
        let Some(file) = inst.file.clone() else {
            return;
        };
        let Some(t) = template_of(&file, inst.name.as_deref()) else {
            return;
        };
        for (i, p) in t.params.iter().enumerate() {
            if prop_id.is_none_or(|id| id == p.id)
                && let Some(slot) = inst.params.get_mut(i)
            {
                *slot = p.default.clone();
            }
        }
        self.evaluate(node);
    }

    /// A diagnostic outside a batch (an instance built at its template's registration).
    pub(super) fn instance_diag(&mut self, code: D, node: u32, message: String) {
        self.push_load_diag(&diag(code, node, message));
    }

    /// A template resource failed: instances waiting for it stay empty and say so.
    pub(super) fn template_failed(&mut self, resource: u32) {
        let mut waiting: Vec<u32> = self
            .instances
            .map
            .iter()
            .filter(|(_, i)| i.resource == resource && i.file.is_none())
            .map(|(id, _)| *id)
            .collect();
        waiting.sort_unstable();
        for id in waiting {
            self.instance_diag(
                D::TemplateError,
                id,
                format!("node {id}: resource {resource} is no usable template"),
            );
        }
    }

    /// The slots of an instance that has them.
    pub(super) fn slot_nodes(&self, instance: u32) -> Option<Vec<u32>> {
        let inst = self.instances.map.get(&instance)?;
        inst.file.as_ref()?;
        Some(inst.slots.clone())
    }

    /// The node the app's children of slot `index` attach to (spec 21.2, `APPEND` b).
    pub(super) fn slot_node(&self, instance: u32, index: u32) -> Option<u32> {
        let inst = self.instances.map.get(&instance)?;
        inst.slots
            .get(usize::try_from(index).ok()?)
            .copied()
            .filter(|n| *n != 0)
    }

    /// Whether `id` is an instance whose template is built (before that, children wait with
    /// their slot index and move into the slots at the build).
    pub(super) fn instance_built(&self, id: u32) -> bool {
        self.instances
            .map
            .get(&id)
            .is_some_and(|i| i.file.is_some())
    }

    /// Whether the template, not the app, set property `p` on instance `id`.
    pub(super) fn instance_owns(&self, id: u32, p: u16) -> bool {
        self.instances
            .map
            .get(&id)
            .is_some_and(|i| !i.app_props.contains(&p))
    }

    /// Whether `id` names an instance's parameter (dynamic property range).
    pub(super) fn is_instance(&self, id: u32) -> bool {
        self.instances.map.contains_key(&id)
    }

    /// Forgets a destroyed node.
    pub(super) fn instance_removed(&mut self, id: u32) {
        if let Some(inst) = self.instances.map.remove(&id) {
            self.uncharge(inst.root, inst.charged);
        }
        self.instances.sizes.remove(&id);
        self.grid_removed(id);
        self.instances.drags.retain(|(_, i)| *i != id);
        // its overlays are roots of their own: they go after it
        for o in self.instances.overlays_of.remove(&id).unwrap_or_default() {
            self.instances.overlays.remove(&o);
            self.instances.doomed.push(o);
        }
        if let Some(owner) = self.instances.overlays.remove(&id)
            && let Some(list) = self.instances.overlays_of.get_mut(&owner)
        {
            list.retain(|o| *o != id);
        }
    }

    /// Template overlays whose instance is gone, to destroy now.
    pub(super) fn take_doomed_overlays(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.instances.doomed)
    }

    /// A template overlay was dismissed: a parameter its `open` is bound to (`bind
    /// open="open"`) becomes false, with `VALUE_CHANGED`, so that the binding does not open
    /// it again (spec 21.2).
    pub(super) fn template_overlay_dismissed(&mut self, overlay: u32) {
        let Some(id) = self.overlay_instance(overlay) else {
            return;
        };
        let param = {
            let Some(inst) = self.instances.map.get(&id) else {
                return;
            };
            let Some(t) = inst
                .file
                .as_ref()
                .and_then(|f| template_of(f, inst.name.as_deref()))
            else {
                return;
            };
            let Some(i) = inst.nodes.iter().position(|n| *n == overlay) else {
                return;
            };
            preorder(t).get(i).and_then(|(e, _)| {
                e.binds.iter().find_map(|b| match (&b.expr, b.state) {
                    (expr::Expr::Ident(name), None) if b.prop == prop::OPEN => Some(name.clone()),
                    _ => None,
                })
            })
        };
        if let Some(name) = param {
            self.behavior_set(id, &name, Fixed::Words([0; 4]));
        }
    }

    /// spec 16.5: every template overlay belongs to its instance's current window (0 while
    /// the instance is in none); a change moves an open overlay (`overlays_sync`).
    pub(super) fn template_overlay_owners(&mut self) {
        let pairs: Vec<(u32, u32)> = self
            .instances
            .overlays
            .iter()
            .map(|(o, i)| (*o, *i))
            .collect();
        for (o, i) in pairs {
            let window = self
                .nodes
                .slot(NodeId(i))
                .and_then(|s| self.window_of_slot(s))
                .unwrap_or(0);
            if let Some(os) = self.nodes.slot(NodeId(o))
                && self.words(os, prop::OWNER_WINDOW)[0] != window
            {
                self.store.set(
                    os,
                    PropertyId(prop::OWNER_WINDOW),
                    StateMask::BASE,
                    Value::Fixed([window, 0, 0, 0]),
                );
            }
        }
    }

    /// Whether `node` lies in the `overlay_trigger` instance of a template overlay: a press
    /// there toggles the overlay itself, it is no outside press.
    pub(super) fn in_overlay_trigger(&self, overlay: u32, node: u32) -> bool {
        let Some(id) = self.overlay_instance(overlay) else {
            return false;
        };
        let Some(facts) = self.instance_facts(id) else {
            return false;
        };
        let triggers = facts.behaviors.iter().any(|b| {
            b.name == "overlay_trigger"
                && b.settings
                    .iter()
                    .find(|(k, _)| k == "overlay")
                    .and_then(|(_, part)| self.part_node(id, part))
                    == Some(overlay)
        });
        if !triggers {
            return false;
        }
        let mut cur = self.nodes.slot(NodeId(node));
        while let Some(s) = cur {
            if self.nodes.id(s).0 == id {
                return true;
            }
            cur = self.nodes.parent(s);
        }
        false
    }

    /// A `split` drag of `pointer` starts with the offset to the handle's center.
    pub(super) fn grab_start(&mut self, pointer: u32, offset: f32) {
        self.instances.grabs.retain(|(p, _)| *p != pointer);
        self.instances.grabs.push((pointer, offset));
    }

    /// The offset of a `split` drag of `pointer`, if it is one.
    pub(super) fn grab_of(&self, pointer: u32) -> Option<f32> {
        self.instances
            .grabs
            .iter()
            .find(|(p, _)| *p == pointer)
            .map(|(_, o)| *o)
    }

    /// The instance a template overlay belongs to.
    pub(super) fn overlay_instance(&self, overlay: u32) -> Option<u32> {
        self.instances.overlays.get(&overlay).copied()
    }

    /// The instances, for a `STRICT` snapshot.
    pub(super) fn instances_snapshot(&self) -> Instances {
        self.instances.clone()
    }

    /// Restores a `STRICT` snapshot.
    pub(super) fn instances_restore(&mut self, saved: Instances) {
        self.instances = saved;
    }
}

/// Whether `id` lies in the kernel's node ID range: the app cannot address it (spec 05.2).
pub(super) fn is_internal(id: u32) -> bool {
    (KERNEL_FIRST..=KERNEL_LAST).contains(&id)
}

/// The node the app knows for `id`: an internal node is reported as its nearest ancestor
/// outside the kernel range, its template instance; a template overlay continues at its
/// instance; a node without such an ancestor (a menu the core shows) is reported as 0.
pub(super) fn public_node(
    nodes: &crate::nodes::NodeTable,
    overlays: &IdMap<u32, u32>,
    id: u32,
) -> u32 {
    if !is_internal(id) {
        return id;
    }
    let mut cur = nodes.slot(NodeId(id));
    // each overlay is passed once at most, so the walk ends
    let mut hops = 0;
    while let Some(slot) = cur {
        let n = nodes.id(slot).0;
        if !is_internal(n) {
            return n;
        }
        cur = match nodes.parent(slot) {
            Some(p) => Some(p),
            None if hops <= overlays.len() => {
                hops += 1;
                overlays.get(&n).and_then(|i| nodes.slot(NodeId(*i)))
            }
            None => None,
        };
    }
    // internal all the way up (a menu the core shows): nothing the app knows
    0
}

/// What behaviors read of an instance.
pub(super) struct Facts {
    /// The template's behaviors.
    pub(super) behaviors: Vec<crate::resource::template::Behavior>,
    /// Parameters with their current values.
    pub(super) params: Vec<(Param, Fixed)>,
}

impl Kernel {
    /// The behaviors and parameters of a built instance.
    pub(super) fn instance_facts(&self, id: u32) -> Option<Facts> {
        let inst = self.instances.map.get(&id)?;
        let file = inst.file.as_ref()?;
        let t = template_of(file, inst.name.as_deref())?;
        Some(Facts {
            behaviors: t.behaviors.clone(),
            params: t
                .params
                .iter()
                .cloned()
                .zip(inst.params.iter().cloned())
                .collect(),
        })
    }

    /// The node of part `part` of a built instance.
    pub(super) fn part_node(&self, id: u32, part: &str) -> Option<u32> {
        let inst = self.instances.map.get(&id)?;
        let file = inst.file.as_ref()?;
        let t = template_of(file, inst.name.as_deref())?;
        preorder(t)
            .iter()
            .position(|(e, _)| e.part.as_deref() == Some(part))
            .and_then(|i| inst.nodes.get(i).copied())
            .filter(|n| *n != 0)
    }

    /// A behavior changed parameter `name`: the instance follows and the app hears of it
    /// with `VALUE_CHANGED` (spec 21.2); no event when the value stays the same.
    pub(super) fn behavior_set(&mut self, id: u32, name: &str, value: Fixed) {
        self.behavior_set_with(id, name, value, None);
    }

    /// [`Kernel::behavior_set`] with the event's data given (a value with `DataRef`s).
    pub(super) fn behavior_set_with(
        &mut self,
        id: u32,
        name: &str,
        value: Fixed,
        payload: Option<crate::context::events::Payload>,
    ) {
        let Some(inst) = self.instances.map.get_mut(&id) else {
            return;
        };
        let Some(file) = inst.file.clone() else {
            return;
        };
        let Some(t) = template_of(&file, inst.name.as_deref()) else {
            return;
        };
        let Some(i) = t.params.iter().position(|p| p.name == name) else {
            return;
        };
        if inst.params.get(i) == Some(&value) {
            return;
        }
        if let Some(slot) = inst.params.get_mut(i) {
            *slot = value.clone();
        }
        let prop_id = t.params[i].id;
        // a nested instance's parameters are none of the app's (the outer template binds them)
        if is_internal(id) {
            self.evaluate(id);
            self.behavior_param_changed(id);
            return;
        }
        let mut e = crate::context::events::Event::new(crate::schema::event_type::VALUE_CHANGED);
        e.node = id;
        e.node_bound = true;
        e.a = u32::from(prop_id);
        match (value, payload) {
            (_, Some(payload)) => e.data = Some(payload),
            (Fixed::Words(w), None) => e.v = w,
            (Fixed::Bytes(b), None) => {
                e.data = Some(crate::context::events::Payload::plain(&b));
            }
            (Fixed::Token(_), None) => {}
        }
        self.events.push(e);
        self.evaluate(id);
        self.behavior_param_changed(id);
    }

    /// A `drag_value` drag of `pointer` starts on instance `id`.
    pub(super) fn drag_start(&mut self, pointer: u32, id: u32) {
        self.drag_end(pointer);
        self.instances.drags.push((pointer, id));
    }

    /// The instance `pointer` drags, if any.
    pub(super) fn drag_of(&self, pointer: u32) -> Option<u32> {
        self.instances
            .drags
            .iter()
            .find(|(p, _)| *p == pointer)
            .map(|(_, i)| *i)
    }

    /// The drag of `pointer` ends.
    pub(super) fn drag_end(&mut self, pointer: u32) {
        self.instances.drags.retain(|(p, _)| *p != pointer);
        self.instances.grabs.retain(|(p, _)| *p != pointer);
    }

    /// The nearest instance at or above `node` (the instance a focused part belongs to).
    pub(super) fn owning_instance(&self, node: u32) -> Option<u32> {
        let mut cur = self.nodes.slot(NodeId(node));
        while let Some(s) = cur {
            let n = self.nodes.id(s).0;
            if self.instances.map.contains_key(&n) {
                return Some(n);
            }
            // a template overlay belongs to its instance
            cur = self.nodes.parent(s).or_else(|| {
                self.overlay_instance(n)
                    .and_then(|i| self.nodes.slot(NodeId(i)))
            });
        }
        None
    }

    /// The instances with the behavior `choice` in the subtrees at `roots`, each once.
    fn choices_under(&self, roots: &[u32]) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack: Vec<Slot> = roots
            .iter()
            .filter_map(|r| self.nodes.slot(NodeId(*r)))
            .collect();
        while let Some(slot) = stack.pop() {
            let id = self.nodes.id(slot).0;
            if self.instances.map.get(&id).is_some_and(|i| {
                i.file
                    .as_ref()
                    .and_then(|f| template_of(f, i.name.as_deref()))
                    .is_some_and(|t| t.behaviors.iter().any(|b| b.name == "choice"))
            }) {
                out.push(id);
            }
            stack.extend(self.nodes.children(slot));
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The instances whose template has a behavior named `name`.
    pub(super) fn instances_with(&self, name: &str) -> Vec<u32> {
        let mut out: Vec<u32> = self
            .instances
            .map
            .iter()
            .filter(|(_, i)| {
                i.file
                    .as_ref()
                    .and_then(|f| template_of(f, i.name.as_deref()))
                    .is_some_and(|t| t.behaviors.iter().any(|b| b.name == name))
            })
            .map(|(id, _)| *id)
            .collect();
        out.sort_unstable();
        out
    }
}

impl Kernel {
    /// Whether the app or the template's own `set` or `bind` gives property `p` of the
    /// instance itself its value: behaviors then leave it alone.
    pub(super) fn instance_sets(&self, id: u32, p: u16) -> bool {
        self.instances.map.get(&id).is_some_and(|i| {
            i.app_props.contains(&p) || i.applied.first().is_some_and(|a| a.contains(&p))
        })
    }

    /// The role an instance has from its template (spec 18.1).
    pub(super) fn instance_role(&self, id: u32) -> Option<u32> {
        let inst = self.instances.map.get(&id)?;
        let file = inst.file.as_ref()?;
        let t = template_of(file, inst.name.as_deref())?;
        (t.role != 0).then_some(t.role)
    }
}
