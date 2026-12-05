//! Transitions and explicit animations (spec 15.3 to 15.6): the commands, the per-frame
//! tick that turns changes of an effective value into transitions and advances what runs,
//! and the displayed values that stand first in the effective value (spec 07.1 step 1).

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::Event;
use crate::nodes::{IdMap, IdSet, Slot};
use crate::parser::formats::Cursor;
use crate::parser::{Batch, Record};
use crate::schema::enums::{animation_flags, easing};
use crate::schema::{NodeId, PropertyInfo, ValueType, event_type, prop};
use crate::style::anim::{
    Animation, Curve, Keyframe, Spring, interpolate, project, spring_velocity,
};
use crate::style::{Resolved, Value, validate_fixed};

/// `ANIMATION_END` `b`.
const FINISHED: u32 = 0;
const CANCELLED: u32 = 1;

/// `STOP_ANIMATION` `a`: keep the current value instead of jumping to the end.
const KEEP_CURRENT: u32 = 1;

/// Longest opacity or color transition with reduced motion (spec 15.6).
const REDUCED_MS: f64 = 150.0;

fn key(id: u32, prop: u16) -> u64 {
    (u64::from(id) << 16) | u64::from(prop)
}

fn split(key: u64) -> (u32, u16) {
    (
        u32::try_from(key >> 16).unwrap_or(0),
        u16::try_from(key & 0xFFFF).unwrap_or(0),
    )
}

/// A `TransitionSpec` (spec 04.4).
#[derive(Clone, Copy, Debug, PartialEq)]
struct TransitionSpec {
    duration_ms: f64,
    delay_ms: f64,
    curve: Curve,
    flags: u32,
}

/// A transition on one property of one node.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Transition {
    spec: TransitionSpec,
    /// The effective value without animation at the last tick, to see changes.
    target: [u32; 4],
}

/// What runs on one property of one node.
#[derive(Clone, Debug, PartialEq)]
struct Running {
    animation: Animation,
    /// The value displayed in this frame.
    shown: Value,
    /// `AnimationFlags::essential`.
    essential: bool,
    /// `AnimationFlags::keep_final` of `ANIMATE_KEYFRAMES`: the last keyframe's value, which
    /// becomes the base value at the end (spec 15.4).
    keep_final: Option<[u32; 4]>,
}

/// Animation state of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct Animations {
    transitions: IdMap<u64, Transition>,
    running: IdMap<u64, Running>,
    /// Template transitions installed in this frame: the values their nodes get while the
    /// instance is built and first resolved are no change (spec 21.1).
    fresh: IdSet<u64>,
}

impl Animations {
    /// Whether anything runs, so frames must keep coming (spec 15).
    pub(super) fn active(&self) -> bool {
        !self.running.is_empty()
    }
}

fn finite_ms(v: f32) -> f64 {
    let v = f64::from(v);
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

/// Every defined `AnimationFlags` bit.
const KNOWN_FLAGS: u32 = animation_flags::KNOWN_BITS;

fn curve(c: &mut Cursor<'_>) -> Result<(u32, u32, [f32; 4]), crate::parser::DataError> {
    let easing = c.u32()?;
    let flags = c.u32()?;
    let params = [c.f32()?, c.f32()?, c.f32()?, c.f32()?];
    Ok((easing, flags, params))
}

/// `INVALID_VALUE` unless the easing and the flags are defined (spec 04.4, 15.1).
fn check_curve(node: u32, easing: u32, flags: u32) -> Result<(), Diagnostic> {
    if !(Curve {
        easing,
        params: [0.0; 4],
    })
    .known()
        || flags & !KNOWN_FLAGS != 0
    {
        return Err(diag(
            D::InvalidValue,
            node,
            format!("node {node}: unknown easing {easing} or animation flags 0x{flags:x}"),
        ));
    }
    Ok(())
}

impl Kernel {
    /// The property of `r` if it can be animated on node `r.node` (spec 15.2: "A" in the
    /// catalog).
    fn animatable(&self, r: Record) -> Result<(Slot, &'static PropertyInfo), Diagnostic> {
        let slot = self.slot(r.node)?;
        let info = self.property(r.node, slot, r.prop)?;
        if info.anim {
            Ok((slot, info))
        } else {
            Err(diag(
                D::InvalidValue,
                r.node,
                format!("node {}: property {} is not animatable", r.node, info.name),
            ))
        }
    }

    /// `SET_TRANSITION` (spec 06, 15.3).
    pub(super) fn set_transition(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let (slot, info) = self.animatable(r)?;
        let bytes = batch
            .data(r.data_ref())
            .map_err(|e| super::data_diag(e, r.node, "TransitionSpec"))?;
        let k = key(r.node, r.prop);
        if bytes.is_empty() {
            self.app_transition_set(k, r);
            // running transitions jump to their target
            self.animations.transitions.remove(&k);
            if self
                .animations
                .running
                .get(&k)
                .is_some_and(|run| !run.animation.explicit)
            {
                self.animations.running.remove(&k);
                self.layout_touch(slot, Some(r.prop));
            }
            return Ok(());
        }
        let malformed = || {
            diag(
                D::MalformedData,
                r.node,
                format!("node {}: TransitionSpec needs 32 bytes", r.node),
            )
        };
        if bytes.len() != 32 {
            return Err(malformed());
        }
        let mut c = Cursor::new(bytes);
        let duration = c.f32().map_err(|_| malformed())?;
        let delay = c.f32().map_err(|_| malformed())?;
        let (easing, flags, params) = curve(&mut c).map_err(|_| malformed())?;
        check_curve(r.node, easing, flags)?;
        let spec = TransitionSpec {
            duration_ms: finite_ms(duration),
            delay_ms: finite_ms(delay),
            curve: Curve { easing, params },
            flags,
        };
        let target = self.base_words(slot, info);
        self.app_transition_set(k, r);
        self.animations
            .transitions
            .insert(k, Transition { spec, target });
        Ok(())
    }

    /// The app's transition replaces one its instance's template installed, also when the
    /// instance is built again.
    fn app_transition_set(&mut self, k: u64, r: Record) {
        self.animations.fresh.remove(&k);
        self.instance_transition_taken(r.node, r.prop);
    }

    /// `ANIMATE` (spec 06, 15.4): the base value becomes the target at once, the displayed
    /// value moves there.
    pub(super) fn animate(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let (slot, info) = self.animatable(r)?;
        self.note_transform(r.node, info);
        let bytes = batch
            .data(r.data_ref())
            .map_err(|e| super::data_diag(e, r.node, "AnimationSpec"))?;
        let malformed = || {
            diag(
                D::MalformedData,
                r.node,
                format!("node {}: AnimationSpec needs 56 bytes", r.node),
            )
        };
        if bytes.len() != 56 {
            return Err(malformed());
        }
        let mut c = Cursor::new(bytes);
        let mut target = [0; 4];
        for w in &mut target {
            *w = c.u32().map_err(|_| malformed())?;
        }
        let duration = c.f32().map_err(|_| malformed())?;
        let delay = c.f32().map_err(|_| malformed())?;
        let (easing, flags, params) = curve(&mut c).map_err(|_| malformed())?;
        let iterations = c.f32().map_err(|_| malformed())?;
        let reserved = c.u32().map_err(|_| malformed())?;
        check_curve(r.node, easing, flags)?;
        if reserved != 0 {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("node {}: AnimationSpec reserved field is not 0", r.node),
            ));
        }
        let alternate = flags & animation_flags::ALTERNATE != 0;
        // spec 15.4: once, or endless together with `alternate`
        let endless = iterations.is_infinite() && iterations > 0.0;
        // an endless spring settles and never turns, an endless zero duration never moves
        let moves = easing != easing::SPRING && finite_ms(duration) > 0.0;
        if !(iterations.to_bits() == 1.0f32.to_bits() || endless && alternate && moves) {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!(
                    "node {}: iterations must be 1, or infinite with alternate and a duration",
                    r.node
                ),
            ));
        }
        let (target, _) =
            validate_fixed(info, target).map_err(|e| super::value_diag(e, r.node, info))?;
        let from = self.shown_words(slot, info);
        let k = key(r.node, r.prop);
        // spec 15.4: the new animation replaces the running one
        self.end_running(k, CANCELLED);
        // the base value is the target right away (like SET)
        self.touch(slot, r.prop);
        self.layout_touch(slot, Some(r.prop));
        self.store.set(
            slot,
            crate::schema::PropertyId(r.prop),
            crate::schema::StateMask::BASE,
            Value::Fixed(target),
        );
        let essential = flags & animation_flags::ESSENTIAL != 0;
        let now = self.now_ms();
        let mut animation = Animation {
            ty: info.ty,
            from,
            to: target,
            start_ms: now + finite_ms(delay),
            duration_ms: finite_ms(duration),
            curve: Curve { easing, params },
            endless,
            alternate,
            explicit: true,
            spring: (easing == easing::SPRING).then(|| Spring::new(spring_velocity(params))),
            keyframes: None,
        };
        // spec 15.2: values that do not interpolate (lengths in different units) jump
        if interpolate(info.ty, from, target, 0.5).is_none() {
            self.animation_end(r.node, r.prop, FINISHED);
            self.keep_transition_target(k, self.base_words(slot, info));
            return Ok(());
        }
        if self.reduced(essential) {
            if endless {
                // spec 15.6: endless animations do not start
                self.end_running(k, CANCELLED);
                self.animation_end(r.node, r.prop, CANCELLED);
                self.keep_transition_target(k, self.base_words(slot, info));
                return Ok(());
            }
            if !shorten(info, &mut animation) {
                self.end_running(k, CANCELLED);
                self.animation_end(r.node, r.prop, FINISHED);
                self.keep_transition_target(k, self.base_words(slot, info));
                return Ok(());
            }
        }
        self.start(k, animation, essential);
        self.keep_transition_target(k, self.base_words(slot, info));
        Ok(())
    }

    /// `ANIMATE_KEYFRAMES` (spec 06, 15.4): plays a keyframes resource; the base value stays
    /// unless `keep_final` makes the last value the base value at the end.
    pub(super) fn animate_keyframes(&mut self, r: Record) -> Result<(), Diagnostic> {
        let (slot, info) = self.animatable(r)?;
        self.note_transform(r.node, info);
        let Some(keyframes) = self.keyframes_of(r.a).cloned() else {
            return Err(diag(
                D::UnknownResource,
                r.node,
                format!("node {}: {} is no ready keyframes resource", r.node, r.a),
            ));
        };
        let fits = match keyframes.value_type {
            0 => info.ty == ValueType::F32,
            1 => info.ty == ValueType::Vec2,
            2 => matches!(info.ty, ValueType::Vec4 | ValueType::Rect),
            3 => info.ty == ValueType::Color,
            _ => info.ty == ValueType::Length,
        };
        check_curve(r.node, easing::LINEAR, r.b)?;
        let (iterations, duration, delay) = (r.v_f32(0), r.v_f32(1), r.v_f32(2));
        let endless = iterations.is_infinite() && iterations > 0.0;
        let invalid = |why: &str| {
            diag(
                D::InvalidValue,
                r.node,
                format!("node {}: ANIMATE_KEYFRAMES {why}", r.node),
            )
        };
        if !fits {
            return Err(invalid("needs keyframes of the property's type"));
        }
        if iterations.is_nan() || iterations <= 0.0 || endless && finite_ms(duration) <= 0.0 {
            return Err(invalid("needs iterations > 0, and a duration when endless"));
        }
        let mut frames = Vec::with_capacity(keyframes.frames.len());
        for f in keyframes.frames.iter() {
            let (value, _) =
                validate_fixed(info, f.value).map_err(|e| super::value_diag(e, r.node, info))?;
            if !(Curve {
                easing: f.easing,
                params: f.params,
            })
            .known()
            {
                return Err(invalid("has a keyframe with an unknown easing"));
            }
            frames.push(Keyframe {
                offset: f64::from(f.offset),
                curve: Curve {
                    easing: f.easing,
                    params: f.params,
                },
                value,
            });
        }
        let (Some(first), Some(last)) = (frames.first().copied(), frames.last().copied()) else {
            return Err(invalid("needs at least one keyframe"));
        };
        let k = key(r.node, r.prop);
        self.end_running(k, CANCELLED);
        let essential = r.b & animation_flags::ESSENTIAL != 0;
        let keep_final = r.b & animation_flags::KEEP_FINAL != 0;
        if self.reduced(essential) && (endless || !reduced_keeps(info, Curve::LINEAR)) {
            // spec 15.6: endless ones do not start, the others jump to their end
            if endless {
                self.animation_end(r.node, r.prop, CANCELLED);
            } else {
                if keep_final {
                    self.keep_final(slot, k, last.value);
                }
                self.animation_end(r.node, r.prop, FINISHED);
            }
            return Ok(());
        }
        let mut animation = Animation {
            ty: info.ty,
            from: first.value,
            to: last.value,
            start_ms: self.now_ms() + finite_ms(delay),
            duration_ms: finite_ms(duration),
            curve: Curve::LINEAR,
            endless,
            alternate: r.b & animation_flags::ALTERNATE != 0,
            explicit: true,
            spring: None,
            keyframes: Some((frames.into(), f64::from(iterations))),
        };
        if self.reduced(essential) {
            // spec 15.6: the whole animation lasts at most 150 ms
            let total = animation.duration_ms * f64::from(iterations);
            if total > REDUCED_MS {
                animation.duration_ms = REDUCED_MS / f64::from(iterations);
            }
        }
        self.start(k, animation, essential);
        if let Some(run) = self.animations.running.get_mut(&k) {
            run.keep_final = keep_final.then_some(last.value);
        }
        self.layout_touch(slot, Some(r.prop));
        Ok(())
    }

    /// `keep_final`: the last keyframe's value becomes the base value.
    fn keep_final(&mut self, slot: Slot, k: u64, value: [u32; 4]) {
        let (_, p) = split(k);
        self.touch(slot, p);
        self.layout_touch(slot, Some(p));
        self.store.set(
            slot,
            crate::schema::PropertyId(p),
            crate::schema::StateMask::BASE,
            Value::Fixed(value),
        );
        if let Some(info) = PropertyInfo::get(p) {
            let base = self.base_words(slot, info);
            self.keep_transition_target(k, base);
        }
    }

    /// `STOP_ANIMATION` (spec 06): property 0 stops all of the node.
    pub(super) fn stop_animation(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if r.prop != 0 {
            self.property(r.node, slot, r.prop)?;
        }
        if r.a > KEEP_CURRENT {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("node {}: STOP_ANIMATION a must be 0 or 1", r.node),
            ));
        }
        let keys: Vec<u64> = if r.prop == 0 {
            self.animations
                .running
                .keys()
                .copied()
                .filter(|k| split(*k).0 == r.node)
                .collect()
        } else {
            vec![key(r.node, r.prop)]
        };
        for k in keys {
            let Some(run) = self.animations.running.remove(&k) else {
                continue;
            };
            let (_, p) = split(k);
            // jumping to the end applies keep_final like a regular end
            if r.a != KEEP_CURRENT
                && let Some(last) = run.keep_final
            {
                self.keep_final(slot, k, last);
            }
            // keeping the current value makes it the base value of an explicit animation; a
            // transition follows the effective value, so it jumps to its target instead
            // (docs/implementation-status.md)
            if r.a == KEEP_CURRENT && run.animation.explicit {
                self.touch(slot, p);
                self.store.set(
                    slot,
                    crate::schema::PropertyId(p),
                    crate::schema::StateMask::BASE,
                    run.shown.clone(),
                );
                if let Some(info) = PropertyInfo::get(p) {
                    let base = self.base_words(slot, info);
                    self.keep_transition_target(k, base);
                }
            }
            self.layout_touch(slot, Some(p));
            if run.animation.explicit {
                self.animation_end(r.node, p, CANCELLED);
            }
        }
        Ok(())
    }

    /// Stage between apply and layout: starts transitions for changed effective values and
    /// advances what runs to the time of this frame (spec 15.5).
    pub fn tick_animations(&mut self) {
        if self.animations.transitions.is_empty() && self.animations.running.is_empty() {
            return;
        }
        let now = self.now_ms();
        // sorted, so events of one tick come in a stable order
        let mut keys: Vec<u64> = self.animations.transitions.keys().copied().collect();
        keys.sort_unstable();
        for k in keys {
            self.check_transition(k, now);
        }
        let mut keys: Vec<u64> = self.animations.running.keys().copied().collect();
        keys.sort_unstable();
        for k in keys {
            let (id, p) = split(k);
            let Some(slot) = self.nodes.slot(NodeId(id)) else {
                self.animations.running.remove(&k);
                continue;
            };
            let Some(run) = self.animations.running.get_mut(&k) else {
                continue;
            };
            let (value, done) = run.animation.sample(now);
            let changed = run.shown != Value::Fixed(value);
            run.shown = Value::Fixed(value);
            let explicit = run.animation.explicit;
            let keep_final = run.keep_final;
            if done {
                self.animations.running.remove(&k);
                if let Some(last) = keep_final {
                    self.keep_final(slot, k, last);
                }
                if explicit {
                    self.animation_end(id, p, FINISHED);
                }
            }
            if changed || done {
                self.layout_touch(slot, Some(p));
            }
        }
    }

    /// Starts the transition of `k` when the effective value without animation changed
    /// since it was last seen (spec 15.3).
    fn check_transition(&mut self, k: u64, now: f64) {
        let (id, p) = split(k);
        let (Some(slot), Some(info)) = (self.nodes.slot(NodeId(id)), PropertyInfo::get(p)) else {
            self.animations.transitions.remove(&k);
            return;
        };
        let target = self.base_words(slot, info);
        let Some(t) = self.animations.transitions.get(&k).copied() else {
            return;
        };
        if t.target == target {
            return;
        }
        if let Some(t) = self.animations.transitions.get_mut(&k) {
            t.target = target;
        }
        if self.animations.fresh.contains(&k) {
            return;
        }
        // the displayed value: what runs, or else the value seen before this change
        let from = if self.animations.running.contains_key(&k) {
            self.shown_words(slot, info)
        } else {
            t.target
        };
        let spec = t.spec;
        let essential = spec.flags & animation_flags::ESSENTIAL != 0;
        // springs keep the current velocity across retargeting (spec 15.3)
        let spring = (spec.curve.easing == easing::SPRING).then(|| {
            let carried = self.animations.running.get(&k).and_then(|run| {
                let spring = run.animation.spring?;
                let old = &run.animation;
                Some(spring.velocity() * project(old.from, old.to, from, target))
            });
            Spring::new(carried.unwrap_or_else(|| spring_velocity(spec.curve.params)))
        });
        let mut animation = Animation {
            ty: info.ty,
            from,
            to: target,
            start_ms: now + spec.delay_ms,
            duration_ms: spec.duration_ms,
            curve: spec.curve,
            endless: false,
            alternate: false,
            explicit: false,
            spring,
            keyframes: None,
        };
        self.end_running(k, CANCELLED);
        // nothing to show (SET and RESET in one batch), or values that jump (spec 15.2)
        let jumps = from == target || interpolate(info.ty, from, target, 0.5).is_none();
        if jumps || self.reduced(essential) && !shorten(info, &mut animation) {
            self.layout_touch(slot, Some(p));
            return;
        }
        self.start(k, animation, essential);
    }

    /// Checks the transitions of a node right after `SET` or `RESET` changed it, so a query
    /// in the same batch already sees the displayed value; `None` checks every property.
    pub(super) fn transitions_after_set(&mut self, node: u32, prop: Option<u16>) {
        if self.animations.transitions.is_empty() {
            return;
        }
        let now = self.now_ms();
        let keys: Vec<u64> = match prop {
            Some(p) => vec![key(node, p)],
            None => self
                .animations
                .transitions
                .keys()
                .copied()
                .filter(|k| split(*k).0 == node)
                .collect(),
        };
        for k in keys {
            if self.animations.transitions.contains_key(&k) {
                self.check_transition(k, now);
            }
        }
    }

    /// Whether frames must keep coming for running animations.
    pub fn animating(&self) -> bool {
        self.animations.active()
            || self.debug_animating()
            || self.focus.timed()
            || self.scroll.active()
            || self.scroll_input.active()
            || self.dnd_animating()
    }

    /// The displayed value of a running animation on `slot`, the first step of the effective
    /// value (spec 07.1).
    pub(super) fn shown(&self, slot: Slot, prop: u16) -> Option<&Value> {
        if self.animations.running.is_empty() {
            return None;
        }
        let id = self.nodes.id(slot).0;
        self.animations
            .running
            .get(&key(id, prop))
            .map(|run| &run.shown)
    }

    /// A template's `transition` element (spec 21.1): like `SET_TRANSITION` on the node of
    /// its element. A transition the app set on the instance itself wins. True when it was
    /// installed.
    pub(super) fn template_transition(
        &mut self,
        node: u32,
        t: &crate::resource::template::Transition,
    ) -> bool {
        let k = key(node, t.prop);
        let (Some(slot), Some(info)) = (self.nodes.slot(NodeId(node)), PropertyInfo::get(t.prop))
        else {
            return false;
        };
        if !info.anim || self.animations.transitions.contains_key(&k) {
            return false;
        }
        let spec = TransitionSpec {
            duration_ms: finite_ms(t.duration),
            delay_ms: finite_ms(t.delay),
            curve: Curve {
                easing: t.easing,
                params: [0.0; 4],
            },
            flags: 0,
        };
        let target = self.base_words(slot, info);
        self.animations
            .transitions
            .insert(k, Transition { spec, target });
        self.animations.fresh.insert(k);
        true
    }

    /// Removes a transition a template installed (its instance is built again).
    pub(super) fn template_transition_removed(&mut self, node: u32, prop: u16) {
        let k = key(node, prop);
        self.animations.transitions.remove(&k);
        self.animations.fresh.remove(&k);
        if self
            .animations
            .running
            .get(&k)
            .is_some_and(|run| !run.animation.explicit)
        {
            self.animations.running.remove(&k);
        }
    }

    /// The end of stage 3: template transitions installed in this frame animate the next
    /// changes.
    pub(super) fn template_transitions_settled(&mut self) {
        self.animations.fresh.clear();
    }

    /// Drops the animations and transitions of a destroyed node.
    pub(super) fn animations_removed(&mut self, id: u32) {
        if self.animations.running.is_empty() && self.animations.transitions.is_empty() {
            return;
        }
        self.animations.running.retain(|k, _| split(*k).0 != id);
        self.animations.transitions.retain(|k, _| split(*k).0 != id);
    }

    /// The animation state, for a `STRICT` snapshot.
    pub(super) fn animation_snapshot(&self) -> Animations {
        self.animations.clone()
    }

    /// Restores a `STRICT` snapshot.
    pub(super) fn animation_restore(&mut self, saved: Animations) {
        self.animations = saved;
    }

    fn start(&mut self, k: u64, animation: Animation, essential: bool) {
        let shown = Value::Fixed(animation.from);
        self.animations.running.insert(
            k,
            Running {
                animation,
                shown,
                essential,
                keep_final: None,
            },
        );
    }

    /// Ends what runs on `k`; an explicit animation reports it.
    fn end_running(&mut self, k: u64, why: u32) {
        if let Some(run) = self.animations.running.remove(&k)
            && run.animation.explicit
        {
            let (id, p) = split(k);
            self.animation_end(id, p, why);
        }
    }

    fn keep_transition_target(&mut self, k: u64, target: [u32; 4]) {
        if let Some(t) = self.animations.transitions.get_mut(&k) {
            t.target = target;
        }
    }

    fn animation_end(&mut self, node: u32, prop: u16, why: u32) {
        let mut e = Event::new(event_type::ANIMATION_END);
        e.node = node;
        e.node_bound = true;
        e.a = u32::from(prop);
        e.b = why;
        self.events.push(e);
    }

    /// Spec 15.6: reduced motion applies to this animation.
    fn reduced(&self, essential: bool) -> bool {
        !essential && self.reduce_motion && self.follows_system_settings()
    }

    fn follows_system_settings(&self) -> bool {
        self.nodes
            .slot(NodeId::APP)
            .is_some_and(|s| self.words(s, prop::FOLLOW_SYSTEM_SETTINGS)[0] != 0)
    }

    /// The effective value without a running animation, as words.
    fn base_words(&self, slot: Slot, info: &PropertyInfo) -> [u32; 4] {
        match self
            .store
            .resolve(slot, info, |s| self.state(s), |s| self.nodes.parent(s))
        {
            Resolved::Set(Value::Fixed(w)) => *w,
            Resolved::Default(crate::schema::DefaultValue::Fixed(w)) => w,
            _ => [0; 4],
        }
    }

    /// The displayed value, animation included, as words.
    fn shown_words(&self, slot: Slot, info: &PropertyInfo) -> [u32; 4] {
        match self.effective(slot, info) {
            Resolved::Set(Value::Fixed(w)) => *w,
            Resolved::Default(crate::schema::DefaultValue::Fixed(w)) => w,
            _ => [0; 4],
        }
    }
}

/// Spec 15.6 for one animation under reduced motion: false when it jumps, else it is kept
/// and lasts at most 150 ms.
fn shorten(info: &PropertyInfo, animation: &mut Animation) -> bool {
    let keeps = reduced_keeps(info, animation.curve);
    if keeps {
        animation.duration_ms = animation.duration_ms.min(REDUCED_MS);
    }
    keeps
}

/// Spec 15.6: with reduced motion only opacity and color animations without a spring are
/// kept; layout and transform properties and springs jump.
fn reduced_keeps(info: &PropertyInfo, curve: Curve) -> bool {
    !curve.is_spring() && (info.id == prop::OPACITY || info.ty == ValueType::Color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduced_motion_keeps_only_opacity_and_color() {
        let linear = Curve {
            easing: easing::LINEAR,
            params: [0.0; 4],
        };
        let spring = Curve {
            easing: easing::SPRING,
            params: [0.0; 4],
        };
        let info = |p| PropertyInfo::get(p).unwrap_or_else(|| unreachable!());
        assert!(reduced_keeps(info(prop::OPACITY), linear));
        assert!(reduced_keeps(info(prop::BACKGROUND_COLOR), linear));
        assert!(!reduced_keeps(info(prop::BACKGROUND_COLOR), spring));
        assert!(!reduced_keeps(info(prop::WIDTH), linear));
        assert!(!reduced_keeps(info(prop::TRANSLATE), linear));
    }

    #[test]
    fn keys_split_back() {
        assert_eq!(split(key(0xFFFF_FFFF, 0x0201)), (0xFFFF_FFFF, 0x0201));
    }
}
