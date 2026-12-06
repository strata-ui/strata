//! Behavior building blocks of templates (spec 21.3): what an instance does by itself when
//! it is activated, gets keys, is dragged or typed into. A behavior changes parameters in the
//! core and reports them with `VALUE_CHANGED` (spec 21.2); it never runs app code (N1).

use super::Kernel;
use super::focus::key;
use super::input::PointerInput;
use crate::resource::template::{Fixed, ParamType};
use crate::schema::enums::{
    focus_scope, focusable, host_pointer_kind, modifiers, mouse_button, role, state_mask,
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

/// A parameter's value as a number.
fn as_f64(ty: ParamType, v: &Fixed) -> Option<f64> {
    let Fixed::Words(w) = v else {
        return None;
    };
    Some(match ty {
        ParamType::F32 | ParamType::Length => f64::from(f32::from_bits(w[0])),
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
    /// sets `checked`, a `choice` is `checked` while its group holds its value.
    fn behavior_states(&mut self, id: u32) {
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

    fn set_state(&mut self, slot: crate::nodes::Slot, bit: u32, on: bool) {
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

    /// The group instance a `choice` belongs to: the nearest ancestor instance with
    /// `choice_group`.
    fn choice_group_of(&self, id: u32) -> Option<u32> {
        let groups = self.instances_with("choice_group");
        let mut cur = self
            .nodes
            .slot(NodeId(id))
            .and_then(|s| self.nodes.parent(s));
        while let Some(s) = cur {
            let n = self.nodes.id(s).0;
            if groups.contains(&n) {
                return Some(n);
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

    fn choice_selected(&self, id: u32, settings: &[(String, String)]) -> bool {
        let Some(group) = self.choice_group_of(id) else {
            return false;
        };
        let Some((_, ty, value)) = self.group_value(group) else {
            return false;
        };
        let mine = setting(settings, "value").unwrap_or("");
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
    /// sets its group's (spec 21.3).
    pub(super) fn behavior_activated(&mut self, id: u32) {
        let Some(facts) = self.instance_facts(id) else {
            return;
        };
        for b in &facts.behaviors {
            let s = &b.settings;
            match b.name.as_str() {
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
                    let mine = setting(s, "value").unwrap_or("");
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
        let cfg = &block.settings;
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

    /// The pointer on a `drag_value` track (spec 21.3): a press on the track starts a drag of
    /// that pointer, which sets the value in proportion until it is released, wherever it
    /// moves; the content still sees the pointer.
    pub(super) fn behavior_pointer(&mut self, input: &PointerInput, pointer: u32, path: &[u32]) {
        match input.kind {
            host_pointer_kind::DOWN if input.button == mouse_button::PRIMARY => {
                let Some(id) = self.instances_with("drag_value").into_iter().find(|id| {
                    self.drag_track(*id).is_some_and(|t| path.contains(&t))
                        && self
                            .nodes
                            .slot(NodeId(*id))
                            .is_some_and(|s| !self.disabled(s))
                }) else {
                    return;
                };
                self.drag_start(pointer, id);
                self.drag_to(id, input.position);
            }
            host_pointer_kind::MOVE => {
                if let Some(id) = self.drag_of(pointer) {
                    self.drag_to(id, input.position);
                }
            }
            host_pointer_kind::UP | host_pointer_kind::CANCEL => self.drag_end(pointer),
            _ => {}
        }
    }

    /// The track part of a `drag_value` instance.
    fn drag_track(&self, id: u32) -> Option<u32> {
        let facts = self.instance_facts(id)?;
        let b = facts.behaviors.iter().find(|b| b.name == "drag_value")?;
        self.part_node(id, setting(&b.settings, "track")?)
    }

    /// Sets a `drag_value` from a window position on its track (transforms included).
    fn drag_to(&mut self, id: u32, position: [f32; 2]) {
        let Some(facts) = self.instance_facts(id) else {
            return;
        };
        let Some(block) = facts.behaviors.iter().find(|b| b.name == "drag_value") else {
            return;
        };
        let cfg = &block.settings;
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
                self.behavior_set(id, name, Fixed::Bytes(text.as_bytes().to_vec()));
            }
        }
    }
}
