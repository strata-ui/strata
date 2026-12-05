//! Behavior building blocks of templates (spec 21.3): what an instance does by itself when
//! it is activated, gets keys, is dragged or typed into. A behavior changes parameters in the
//! core and reports them with `VALUE_CHANGED` (spec 21.2); it never runs app code (N1).

use super::Kernel;
use super::focus::key;
use super::input::PointerInput;
use crate::resource::template::{Fixed, ParamType};
use crate::schema::enums::{
    focus_scope, focusable, host_pointer_kind, modifiers, mouse_button, pointer_type, role,
    state_mask,
};
use crate::schema::{EnumInfo, NodeId, PropertyId, StateMask, prop};
use crate::style::Value;

/// A behavior setting as text.
fn setting<'a>(settings: &'a [(String, String)], key: &str) -> Option<&'a str> {
    settings
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn number(settings: &[(String, String)], key: &str, default: f64) -> f64 {
    setting(settings, key)
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

/// `min` and `max`: a `drag_value` spans 0 to 1 by default, an `increment` is unbounded.
fn range(settings: &[(String, String)], dragged: bool) -> (f64, f64) {
    let (lo, hi) = if dragged {
        (0.0, 1.0)
    } else {
        (f64::MIN, f64::MAX)
    };
    (number(settings, "min", lo), number(settings, "max", hi))
}

/// `step`: given, else a hundredth of a `drag_value`'s range, else 1.
fn step(settings: &[(String, String)], min: f64, max: f64, dragged: bool) -> f64 {
    let given = number(settings, "step", 0.0).abs();
    if given > 0.0 {
        given
    } else if dragged {
        (max - min).abs() / 100.0
    } else {
        1.0
    }
}

/// The `mode` of an `overlay_trigger`: `click` (the default), `hover` or `press`.
fn trigger_mode(settings: &[(String, String)]) -> &str {
    setting(settings, "mode").unwrap_or("click")
}

/// A parameter's value as a number.
fn as_f64(ty: ParamType, v: &Fixed) -> Option<f64> {
    let Fixed::Words(w) = v else {
        return None;
    };
    Some(match ty {
        // through the shortest decimal form: an f32 step of 0.1 is 0.1, not 0.10000000149, so
        // steps on a grid far from 0 do not drift
        ParamType::F32 | ParamType::Length => {
            let f = f32::from_bits(w[0]);
            f.to_string()
                .parse::<f64>()
                .unwrap_or_else(|_| f64::from(f))
        }
        ParamType::I32 => f64::from(i32::from_ne_bytes(w[0].to_ne_bytes())),
        ParamType::U32 | ParamType::Enum(_) | ParamType::Bool => f64::from(w[0]),
        _ => return None,
    })
}

/// A number as a parameter's value.
fn from_f64(ty: ParamType, n: f64, unit: u32) -> Option<Fixed> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the type's range first"
    )]
    Some(Fixed::Words(match ty {
        ParamType::F32 => [(n as f32).to_bits(), 0, 0, 0],
        ParamType::Length => [(n as f32).to_bits(), unit, 0, 0],
        ParamType::I32 => [
            u32::from_ne_bytes(
                (n.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32).to_ne_bytes(),
            ),
            0,
            0,
            0,
        ],
        ParamType::U32 => [n.clamp(0.0, f64::from(u32::MAX)) as u32, 0, 0, 0],
        _ => return None,
    }))
}

impl Kernel {
    /// Sets a property of the instance itself unless the app set it.
    fn behavior_default(&mut self, id: u32, p: u16, word: u32) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        if self
            .store
            .own(slot, PropertyId(p), StateMask::BASE)
            .is_none()
        {
            self.store.set(
                slot,
                PropertyId(p),
                StateMask::BASE,
                Value::Fixed([word, 0, 0, 0]),
            );
            self.touch(slot, p);
            self.layout_touch(slot, Some(p));
        }
    }

    /// An instance was built: what its behaviors make it (focusable, activatable, a focus
    /// group, a window role) and the states they derive from parameters.
    pub(super) fn behaviors_built(&mut self, id: u32) {
        let Some(facts) = self.instance_facts(id) else {
            return;
        };
        for b in &facts.behaviors {
            let s = &b.settings;
            match b.name.as_str() {
                "focusable" | "drag_value" | "increment" => {
                    self.behavior_default(id, prop::FOCUSABLE, focusable::TAB);
                    if let Some(order) = setting(s, "order").and_then(|o| o.parse::<i32>().ok()) {
                        self.behavior_default(
                            id,
                            prop::TAB_INDEX,
                            u32::from_ne_bytes(order.to_ne_bytes()),
                        );
                    }
                }
                "press" | "toggle" | "disclosure" | "choice" | "overlay_trigger" | "dismiss" => {
                    self.behavior_default(id, prop::ACTIVATABLE, 1);
                }
                "roving_focus" | "choice_group" => {
                    self.behavior_default(id, prop::FOCUS_SCOPE, focus_scope::GROUP);
                }
                "window_drag" => {
                    let role = setting(s, "role")
                        .and_then(|r| EnumInfo::by_name("WindowRole")?.value(r))
                        .unwrap_or(crate::schema::enums::window_role::DRAG);
                    self.behavior_default(id, prop::WINDOW_ROLE, role);
                }
                _ => {}
            }
        }
        self.behavior_states(id);
        self.text_field_push(id);
    }

    /// A parameter changed (by the app or a behavior): derived states, the `text_field`'s
    /// input and the choices of a group follow.
    pub(super) fn behavior_param_changed(&mut self, id: u32) {
        if self.is_grid(id) {
            self.grid_sync(id);
        }
        self.behavior_states(id);
        self.text_field_push(id);
        if self.instances_with("choice_group").contains(&id) {
            for c in self.instances_with("choice") {
                if self.choice_group_of(c) == Some(id) {
                    self.behavior_states(c);
                }
            }
        }
    }

    /// States behaviors derive from parameters: `disclosure` sets `expanded`, `toggle`
    /// sets `checked`, a `choice` is `checked` while its group holds its value,
    /// `overlay_trigger` is `expanded` while its overlay is open; `drag_value` sets the
    /// semantic values.
    pub(super) fn behavior_states(&mut self, id: u32) {
        let Some(facts) = self.instance_facts(id) else {
            return;
        };
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        for b in &facts.behaviors {
            let param = |name: &str| {
                facts
                    .params
                    .iter()
                    .find(|(p, _)| p.name == name)
                    .map(|(p, v)| (p.ty, v.clone()))
            };
            let truthy = |v: Option<(ParamType, Fixed)>| matches!(v, Some((_, Fixed::Words(w))) if w[0] != 0);
            match b.name.as_str() {
                "disclosure" => {
                    let on = truthy(setting(&b.settings, "param").and_then(param));
                    self.set_state(slot, state_mask::EXPANDED, on);
                }
                "toggle" => {
                    let on = truthy(setting(&b.settings, "param").and_then(param));
                    self.set_state(slot, state_mask::CHECKED, on);
                }
                "overlay_trigger" => {
                    let on = setting(&b.settings, "overlay")
                        .and_then(|part| self.part_node(id, part))
                        .is_some_and(|o| self.overlay_is_open(o));
                    self.set_state(slot, state_mask::EXPANDED, on);
                }
                "drag_value" => self.drag_value_semantics(id, &b.settings, &facts.params),
                "choice" => {
                    // tabs and options are selected, the other choices checked (spec 21.3)
                    let on = self.choice_selected(id, &b.settings);
                    let selects = self.instance_role(id).is_some_and(|r| {
                        matches!(
                            r,
                            role::TAB | role::OPTION | role::LIST_ITEM | role::TREE_ITEM
                        )
                    });
                    let bit = if selects {
                        state_mask::SELECTED
                    } else {
                        state_mask::CHECKED
                    };
                    self.set_state(slot, bit, on);
                }
                _ => {}
            }
        }
    }

    /// `drag_value` sets `value_now`, `value_min` and `value_max` of the instance (spec 21.3)
    /// unless the app or the template's own `set` or `bind` gives them.
    fn drag_value_semantics(
        &mut self,
        id: u32,
        settings: &[(String, String)],
        params: &[(crate::resource::template::Param, Fixed)],
    ) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        let cfg = self.settings_with_params(id, settings);
        let (min, max) = range(&cfg, true);
        let now = setting(&cfg, "param")
            .and_then(|name| params.iter().find(|(p, _)| p.name == name))
            .and_then(|(p, v)| as_f64(p.ty, v));
        #[expect(clippy::cast_possible_truncation, reason = "semantic values are f32")]
        let values = [
            (prop::VALUE_NOW, now.map(|n| n as f32)),
            (prop::VALUE_MIN, Some(min as f32)),
            (prop::VALUE_MAX, Some(max as f32)),
        ];
        for (p, v) in values {
            let Some(v) = v.filter(|v| v.is_finite()) else {
                continue;
            };
            if self.instance_sets(id, p) {
                continue;
            }
            let value = Value::Fixed([v.to_bits(), 0, 0, 0]);
            if self.store.own(slot, PropertyId(p), StateMask::BASE) != Some(&value) {
                self.store.set(slot, PropertyId(p), StateMask::BASE, value);
                self.touch(slot, p);
                self.layout_touch(slot, Some(p));
            }
        }
    }

    pub(super) fn set_state(&mut self, slot: crate::nodes::Slot, bit: u32, on: bool) {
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

    /// The group instance a `choice` belongs to (spec 21.3): the part its setting `group`
    /// names, of the choice itself or of the nearest instance around it that has such a
    /// part, else the nearest ancestor instance with `choice_group`.
    fn choice_group_of(&self, id: u32) -> Option<u32> {
        let groups = self.instances_with("choice_group");
        let named = self.instance_facts(id).and_then(|f| {
            let b = f.behaviors.iter().find(|b| b.name == "choice")?;
            setting(&b.settings, "group").map(str::to_owned)
        });
        let start = self.nodes.slot(NodeId(id));
        let mut cur = match named {
            Some(_) => start,
            None => start.and_then(|s| self.nodes.parent(s)),
        };
        while let Some(s) = cur {
            let n = self.nodes.id(s).0;
            match &named {
                Some(part) => {
                    if let Some(g) = self.part_node(n, part) {
                        return groups.contains(&g).then_some(g);
                    }
                }
                None if groups.contains(&n) => return Some(n),
                None => {}
            }
            cur = self.nodes.parent(s);
        }
        None
    }

    /// The value the group parameter holds and its type.
    fn group_value(&self, group: u32) -> Option<(String, ParamType, Fixed)> {
        let facts = self.instance_facts(group)?;
        let b = facts.behaviors.iter().find(|b| b.name == "choice_group")?;
        let name = setting(&b.settings, "param")?.to_owned();
        let (p, v) = facts.params.into_iter().find(|(p, _)| p.name == name)?;
        Some((name, p.ty, v))
    }

    /// A behavior's settings with `min`, `max` and `step` taken from the instance's
    /// parameters of the same name where the behavior does not fix them (the `Slider` and
    /// `NumberField` of spec 21.4 take them as parameters).
    fn settings_with_params(
        &self,
        id: u32,
        settings: &[(String, String)],
    ) -> Vec<(String, String)> {
        let mut out = settings.to_vec();
        let Some(facts) = self.instance_facts(id) else {
            return out;
        };
        // the `orientation` of a widget is the `axis` of its behavior
        if setting(settings, "axis").is_none()
            && let Some((_, Fixed::Bytes(b))) =
                facts.params.iter().find(|(p, _)| p.name == "orientation")
        {
            out.push(("axis".to_owned(), String::from_utf8_lossy(b).into_owned()));
        }
        for key in ["min", "max", "step"] {
            if setting(settings, key).is_some() {
                continue;
            }
            if let Some(n) = facts
                .params
                .iter()
                .find(|(p, _)| p.name == key)
                .and_then(|(p, v)| as_f64(p.ty, v))
            {
                out.push((key.to_owned(), n.to_string()));
            }
        }
        out
    }

    /// Whether a click on `path` may trigger instance `id`: true unless one of its
    /// `press`, `toggle` or `disclosure` behaviors names a `part` that `path` misses.
    pub(super) fn pointer_part_hit(&self, id: u32, path: &[u32]) -> bool {
        let Some(facts) = self.instance_facts(id) else {
            return true;
        };
        facts
            .behaviors
            .iter()
            .filter(|b| matches!(b.name.as_str(), "press" | "toggle" | "disclosure"))
            .filter_map(|b| setting(&b.settings, "part"))
            .all(|part| self.part_node(id, part).is_some_and(|n| path.contains(&n)))
    }

    /// A choice's value: its `value` setting, else the instance's parameter `value` (the
    /// `Radio` of spec 21.4 takes its value as a parameter).
    fn choice_value(&self, id: u32, settings: &[(String, String)]) -> String {
        if let Some(v) = setting(settings, "value") {
            return v.to_owned();
        }
        let Some(facts) = self.instance_facts(id) else {
            return String::new();
        };
        match facts.params.iter().find(|(p, _)| p.name == "value") {
            Some((_, Fixed::Bytes(b))) => String::from_utf8_lossy(b).into_owned(),
            Some((p, v @ Fixed::Words(_))) => {
                as_f64(p.ty, v).map_or_else(String::new, |n| n.to_string())
            }
            _ => String::new(),
        }
    }

    fn choice_selected(&self, id: u32, settings: &[(String, String)]) -> bool {
        let Some(group) = self.choice_group_of(id) else {
            return false;
        };
        let Some((_, ty, value)) = self.group_value(group) else {
            return false;
        };
        let mine = self.choice_value(id, settings);
        let mine = mine.as_str();
        if mine.is_empty() {
            return false;
        }
        match (&value, ty) {
            (Fixed::Bytes(b), _) => b.as_slice() == mine.as_bytes(),
            (Fixed::Words(w), ParamType::Enum(e)) => {
                e.value(mine).or_else(|| mine.parse::<u32>().ok()) == Some(w[0])
            }
            (Fixed::Words(w), ParamType::Bool) => {
                matches!((mine, w[0]), ("true" | "1", 1) | ("false" | "0", 0))
            }
            (Fixed::Words(_), ty) => as_f64(ty, &value)
                .zip(mine.parse::<f64>().ok())
                .is_some_and(|(a, b)| (a - b).abs() <= f64::EPSILON * a.abs().max(1.0)),
            _ => false,
        }
    }

    /// `ACTIVATE` on an instance: `toggle` and `disclosure` flip their parameter, a `choice`
    /// sets its group's (spec 21.3). `pointer`: the `PointerType` of the click that activated
    /// it.
    pub(super) fn behavior_activated(&mut self, id: u32, pointer: Option<u32>) {
        let Some(facts) = self.instance_facts(id) else {
            return;
        };
        for b in &facts.behaviors {
            let s = &b.settings;
            match b.name.as_str() {
                // spec 21.3: opens and closes the template's overlay part; with `mode` `hover`
                // or `press` the pointer does that by hovering or pressing, keys and assistive
                // technology still trigger it, and so does a touch tap with `hover` (touch
                // does not hover)
                "overlay_trigger" => {
                    let skip = match (trigger_mode(s), pointer) {
                        (_, None) | ("click", _) => false,
                        ("hover", Some(t)) => t != pointer_type::TOUCH,
                        _ => true,
                    };
                    if skip {
                        continue;
                    }
                    if let Some(o) = setting(s, "overlay").and_then(|part| self.part_node(id, part))
                    {
                        self.overlay_toggle(o);
                    }
                }
                // spec 21.3: closes the enclosing overlay
                "dismiss" => self.overlay_dismiss_enclosing(id),
                "toggle" | "disclosure" => {
                    let Some(name) = setting(s, "param") else {
                        continue;
                    };
                    let on = facts
                        .params
                        .iter()
                        .find(|(p, _)| p.name == name)
                        .is_some_and(|(_, v)| matches!(v, Fixed::Words(w) if w[0] != 0));
                    self.behavior_set(id, name, Fixed::Words([u32::from(!on), 0, 0, 0]));
                }
                "choice" => {
                    let Some(group) = self.choice_group_of(id) else {
                        continue;
                    };
                    let Some((name, ty, _)) = self.group_value(group) else {
                        continue;
                    };
                    let mine = self.choice_value(id, s);
                    let mine = mine.as_str();
                    let value = match ty {
                        _ if ty.is_data() => Some(Fixed::Bytes(mine.as_bytes().to_vec())),
                        // an enum takes a value name or number, a bool `true` or `false`
                        ParamType::Enum(e) => e
                            .value(mine)
                            .or_else(|| mine.parse::<u32>().ok())
                            .filter(|v| e.contains(*v))
                            .map(|v| Fixed::Words([v, 0, 0, 0])),
                        ParamType::Bool => match mine {
                            "true" | "1" => Some(Fixed::Words([1, 0, 0, 0])),
                            "false" | "0" => Some(Fixed::Words([0, 0, 0, 0])),
                            _ => None,
                        },
                        _ => mine.parse::<f64>().ok().and_then(|n| from_f64(ty, n, 0)),
                    };
                    if let Some(v) = value {
                        self.behavior_set(group, &name, v);
                    }
                    // every choice of the group shows whether it is the one
                    for c in self.instances_with("choice") {
                        if self.choice_group_of(c) == Some(group) {
                            self.behavior_states(c);
                        }
                    }
                }
                _ => {}
            }
        }
        self.behavior_states(id);
    }

    /// Keys of a focused instance with `drag_value` or `increment` (spec 21.3): arrows by
    /// `step`, Page keys by ten steps, Home and End to the ends. True when used.
    pub(super) fn behavior_key(&mut self, id: u32, logical: u32, mods: u32) -> bool {
        if self.is_grid(id) {
            return self.grid_key(id, logical, mods);
        }
        if mods & (modifiers::CTRL | modifiers::ALT | modifiers::META) != 0 {
            return false;
        }
        let Some(facts) = self.instance_facts(id) else {
            return false;
        };
        let Some(block) = facts
            .behaviors
            .iter()
            .find(|block| matches!(block.name.as_str(), "drag_value" | "increment"))
        else {
            return false;
        };
        let cfg = &self.settings_with_params(id, &block.settings);
        let Some(name) = setting(cfg, "param") else {
            return false;
        };
        let Some((param, current)) = facts.params.iter().find(|(param, _)| param.name == name)
        else {
            return false;
        };
        let Some(now) = as_f64(param.ty, current) else {
            return false;
        };
        let dragged = block.name == "drag_value";
        let (min, max) = range(cfg, dragged);
        let step = step(cfg, min, max, dragged);
        if step <= 0.0 {
            return false;
        }
        let next = match logical {
            key::UP | key::RIGHT => now + step,
            key::DOWN | key::LEFT => now - step,
            key::PAGE_UP => now + 10.0 * step,
            key::PAGE_DOWN => now - 10.0 * step,
            key::HOME if min > f64::MIN => min,
            key::END if max < f64::MAX => max,
            _ => return false,
        };
        // on the grid of `step` from `min`
        let next = if min > f64::MIN {
            min + ((next - min) / step).round() * step
        } else {
            next
        };
        let unit = match current {
            Fixed::Words(w) => w[1],
            _ => 0,
        };
        if let Some(value) = from_f64(param.ty, next.clamp(min.min(max), max.max(min)), unit) {
            self.behavior_set(id, name, value);
        }
        true
    }

    /// The pointer on a `drag_value` track or a `split` handle (spec 21.3): a press there
    /// starts a drag of that pointer, which sets the value in proportion until it is
    /// released, wherever it moves; the content still sees the pointer. A press on an
    /// `increment` part steps the value.
    pub(super) fn behavior_pointer(&mut self, input: &PointerInput, pointer: u32, path: &[u32]) {
        match input.kind {
            host_pointer_kind::DOWN if input.button == mouse_button::PRIMARY => {
                let enabled =
                    |k: &Self, id: u32| k.nodes.slot(NodeId(id)).is_some_and(|s| !k.disabled(s));
                // `overlay_trigger` with `mode="press"` opens and closes on the press itself
                if let Some((id, o)) = path.iter().find_map(|&n| {
                    let o = self.trigger_overlay(n, "press")?;
                    enabled(self, n).then_some((n, o))
                }) {
                    self.overlay_toggle(o);
                    self.behavior_states(id);
                }
                // `increment`: the `up` and `down` parts step like the arrow keys
                for id in self.instances_with("increment") {
                    if !enabled(self, id) {
                        continue;
                    }
                    for (part, key) in [("up", key::UP), ("down", key::DOWN)] {
                        if self
                            .behavior_part(id, "increment", part)
                            .is_some_and(|n| path.contains(&n))
                        {
                            self.behavior_key(id, key, 0);
                            return;
                        }
                    }
                }
                let dragged = |k: &Self, id: u32, behavior: &str, part: &str| {
                    enabled(k, id)
                        && k.behavior_part(id, behavior, part)
                            .is_some_and(|t| path.contains(&t))
                };
                if let Some(id) = self
                    .instances_with("drag_value")
                    .into_iter()
                    .find(|id| dragged(self, *id, "drag_value", "track"))
                {
                    self.drag_start(pointer, id);
                    self.drag_to(id, input.position);
                    return;
                }
                // a split keeps the pointer where it grabbed the handle: no jump
                let Some(id) = self
                    .instances_with("split")
                    .into_iter()
                    .find(|id| dragged(self, *id, "split", "handle"))
                else {
                    return;
                };
                let offset = self.split_grab_offset(id, input.position).unwrap_or(0.0);
                self.drag_start(pointer, id);
                self.grab_start(pointer, offset);
            }
            host_pointer_kind::MOVE => {
                if let Some(id) = self.drag_of(pointer) {
                    match self.grab_of(pointer) {
                        Some(offset) => self.split_to(id, input.position, offset),
                        None => self.drag_to(id, input.position),
                    }
                }
            }
            host_pointer_kind::UP | host_pointer_kind::CANCEL => self.drag_end(pointer),
            _ => {}
        }
    }

    /// The overlay part of an instance's `overlay_trigger` with `mode`.
    fn trigger_overlay(&self, id: u32, mode: &str) -> Option<u32> {
        let facts = self.instance_facts(id)?;
        let b = facts
            .behaviors
            .iter()
            .find(|b| b.name == "overlay_trigger" && trigger_mode(&b.settings) == mode)?;
        self.part_node(id, setting(&b.settings, "overlay")?)
    }

    /// `overlay_trigger` with `mode="hover"` (spec 21.3): its overlay is open while the
    /// pointer is over the trigger or over the open overlay. `changed`: nodes whose `hover`
    /// changed.
    pub(super) fn behavior_hover(&mut self, changed: &[u32]) {
        let mut triggers: Vec<u32> = Vec::new();
        for &n in changed {
            // a template overlay stands for its instance
            let id = self.instances.overlay_map().get(&n).copied().unwrap_or(n);
            if !triggers.contains(&id) {
                triggers.push(id);
            }
        }
        let hovered = |k: &Self, n: u32| {
            k.nodes
                .slot(NodeId(n))
                .is_some_and(|s| k.state(s).0 & state_mask::HOVER != 0)
        };
        for id in triggers {
            let Some(o) = self.trigger_overlay(id, "hover") else {
                continue;
            };
            let open = self.overlay_is_open(o);
            let wanted = hovered(self, id) || (open && hovered(self, o));
            if wanted != open {
                self.overlay_toggle(o);
                self.behavior_states(id);
            }
        }
    }

    /// The track part of a `drag_value` instance.
    fn drag_track(&self, id: u32) -> Option<u32> {
        let facts = self.instance_facts(id)?;
        let b = facts.behaviors.iter().find(|b| b.name == "drag_value")?;
        self.part_node(id, setting(&b.settings, "track")?)
    }

    /// The node of the part a behavior names in setting `part`.
    fn behavior_part(&self, id: u32, behavior: &str, part: &str) -> Option<u32> {
        let facts = self.instance_facts(id)?;
        let b = facts.behaviors.iter().find(|b| b.name == behavior)?;
        self.part_node(id, setting(&b.settings, part)?)
    }

    /// The distance along a split's axis from the pointer to its handle's center.
    fn split_grab_offset(&self, id: u32, position: [f32; 2]) -> Option<f32> {
        let facts = self.instance_facts(id)?;
        let block = facts.behaviors.iter().find(|b| b.name == "split")?;
        // the axis may come from the widget's `orientation`
        let settings = self.settings_with_params(id, &block.settings);
        let vertical = setting(&settings, "axis") == Some("vertical");
        let handle = self.behavior_part(id, "split", "handle")?;
        let layout = self.layout.get().and_then(Option::as_ref)?;
        let h = layout.rect(handle)?;
        let center = if vertical {
            h.y + h.height / 2.0
        } else {
            h.x + h.width / 2.0
        };
        let at = if vertical { position[1] } else { position[0] };
        Some(center - at)
    }

    /// `split`: the ratio of the handle's center (the pointer plus its grab offset) along
    /// `axis` of the instance, within `min` and `max` (default 0 and 1).
    fn split_to(&mut self, id: u32, position: [f32; 2], offset: f32) {
        let Some(facts) = self.instance_facts(id) else {
            return;
        };
        let Some(block) = facts.behaviors.iter().find(|b| b.name == "split") else {
            return;
        };
        let cfg = &self.settings_with_params(id, &block.settings);
        let Some(rect) = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.rect(id))
        else {
            return;
        };
        let vertical = setting(cfg, "axis") == Some("vertical");
        let moved = if vertical {
            [position[0], position[1] + offset]
        } else {
            [position[0] + offset, position[1]]
        };
        let local = self.local(id, moved);
        let (at, len) = if vertical {
            (local[1], rect.height)
        } else {
            (local[0], rect.width)
        };
        if len <= 0.0 || !at.is_finite() {
            return;
        }
        let num = |k: &str, d: f64| {
            setting(cfg, k)
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(d)
        };
        let (lo, hi) = (num("min", 0.0), num("max", 1.0));
        let ratio = f64::from(at / len).clamp(lo.min(hi), hi.max(lo));
        let Some(name) = setting(cfg, "param") else {
            return;
        };
        let Some((param, current)) = facts.params.iter().find(|(p, _)| p.name == name) else {
            return;
        };
        let unit = match current {
            Fixed::Words(w) => w[1],
            _ => 0,
        };
        if let Some(value) = from_f64(param.ty, ratio, unit) {
            self.behavior_set(id, name, value);
        }
    }

    /// Sets a `drag_value` from a window position on its track (transforms included).
    fn drag_to(&mut self, id: u32, position: [f32; 2]) {
        let Some(facts) = self.instance_facts(id) else {
            return;
        };
        let Some(block) = facts.behaviors.iter().find(|b| b.name == "drag_value") else {
            return;
        };
        let cfg = &self.settings_with_params(id, &block.settings);
        let Some(track) = self.drag_track(id) else {
            return;
        };
        let Some(rect) = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.rect(track))
        else {
            return;
        };
        let local = self.local(track, position);
        let vertical = setting(cfg, "axis") == Some("vertical");
        let (at, len) = if vertical {
            (rect.height - local[1], rect.height)
        } else {
            (local[0], rect.width)
        };
        if len <= 0.0 || !at.is_finite() {
            return;
        }
        let frac = f64::from((at / len).clamp(0.0, 1.0));
        let (min, max) = range(cfg, true);
        let mut value = min + (max - min) * frac;
        let step = step(cfg, min, max, true);
        if step > 0.0 {
            value = min + ((value - min) / step).round() * step;
        }
        let Some(name) = setting(cfg, "param") else {
            return;
        };
        let Some((param, current)) = facts.params.iter().find(|(p, _)| p.name == name) else {
            return;
        };
        let unit = match current {
            Fixed::Words(w) => w[1],
            _ => 0,
        };
        if let Some(fixed) = from_f64(param.ty, value.clamp(min.min(max), max.max(min)), unit) {
            self.behavior_set(id, name, fixed);
        }
    }

    /// `text_field`: the parameter goes into the `input` part (spec 21.3).
    pub(super) fn text_field_push(&mut self, id: u32) {
        let Some(facts) = self.instance_facts(id) else {
            return;
        };
        let Some(b) = facts.behaviors.iter().find(|b| b.name == "text_field") else {
            return;
        };
        let (Some(part), Some(name)) =
            (setting(&b.settings, "part"), setting(&b.settings, "param"))
        else {
            return;
        };
        let Some(input) = self.part_node(id, part) else {
            return;
        };
        let Some((_, Fixed::Bytes(text))) = facts.params.iter().find(|(p, _)| p.name == name)
        else {
            return;
        };
        let Some(slot) = self.nodes.slot(NodeId(input)) else {
            return;
        };
        let current = match self
            .store
            .own(slot, PropertyId(prop::VALUE), StateMask::BASE)
        {
            Some(Value::Data(d)) => d.to_vec(),
            _ => Vec::new(),
        };
        if current != *text {
            self.store.set(
                slot,
                PropertyId(prop::VALUE),
                StateMask::BASE,
                Value::Data(std::sync::Arc::from(text.as_slice())),
            );
            self.input_value_set(slot);
        }
    }

    /// The user typed into an `input` part of a `text_field`: the parameter follows, with
    /// `VALUE_CHANGED` (spec 21.3).
    pub(super) fn text_field_typed(&mut self, input: u32, text: &str) {
        for id in self.instances_with("text_field") {
            let Some(facts) = self.instance_facts(id) else {
                continue;
            };
            let Some(b) = facts.behaviors.iter().find(|b| b.name == "text_field") else {
                continue;
            };
            let (Some(part), Some(name)) =
                (setting(&b.settings, "part"), setting(&b.settings, "param"))
            else {
                continue;
            };
            if self.part_node(id, part) == Some(input) {
                // spec 27.4: the instance now carries password text too
                if self.rec.on && self.secret_node(input) {
                    self.rec.nodes.insert(id);
                }
                self.behavior_set(id, name, Fixed::Bytes(text.as_bytes().to_vec()));
            }
        }
    }
}
