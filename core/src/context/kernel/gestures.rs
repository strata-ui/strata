//! Two-finger gestures (spec 13.2, 08.6 `PINCH` and `ROTATE`): recognized from two fingers on
//! a touchscreen, or reported by a touchpad that recognizes them itself.
//!
//! Only native input gets here: `HOST_POINTER` carries no pointer ID, so a host cannot forward
//! a second finger (an open question for an RFC).

use super::Kernel;
use super::input::PointerInput;
use crate::context::events::Event;
use crate::platform::{GestureReport, TouchReport};
use crate::schema::enums::{
    event_mask, gesture_phase, host_pointer_kind, mouse_button, pointer_type, wheel_delta_mode,
};
use crate::schema::{NodeId, event_type};

/// Fingers beyond this many are ignored (bounded state for any platform input).
const MAX_FINGERS: usize = 10;

/// How far two fingers must spread, close or turn (arc length at the fingers, logical px)
/// before they are a gesture: the touch click distance of spec 13.2.
const GESTURE_SLOP: f32 = 10.0;

/// One finger on a touchscreen.
#[derive(Clone, Copy, Debug)]
struct Finger {
    id: u64,
    window: u32,
    at: [f32; 2],
}

/// Two fingers that may become a gesture, or are one.
#[derive(Clone, Copy, Debug)]
struct TwoFingers {
    fingers: [u64; 2],
    window: u32,
    /// Distance between the fingers at the last report (at the start while not recognized).
    span: f32,
    /// Direction from the first to the second finger in degrees, clockwise, at the last report.
    angle: f32,
    /// The target once the gesture is recognized.
    node: Option<u32>,
}

/// Touchscreen fingers and running gestures.
#[derive(Clone, Debug, Default)]
pub(super) struct Gestures {
    /// Fingers down, in the order they touched.
    fingers: Vec<Finger>,
    /// The finger that drives the touch pointer (pointer ID 2, spec 13.2).
    primary: Option<u64>,
    /// A gesture cancelled the primary finger's press: no finger drives the pointer until all
    /// have lifted.
    spent: bool,
    two: Option<TwoFingers>,
    /// Targets of the touchpad's `PINCH` and `ROTATE` between `began` and `ended`.
    pad: [Option<u32>; 2],
}

/// Distance and clockwise direction in degrees from `a` to `b` (y points down).
fn geometry(a: [f32; 2], b: [f32; 2]) -> (f32, f32) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    (dx.hypot(dy), dy.atan2(dx).to_degrees())
}

/// An angle difference in degrees wrapped into -180..=180.
fn wrap(degrees: f32) -> f32 {
    let d = degrees.rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

fn midpoint(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0].midpoint(b[0]), a[1].midpoint(b[1])]
}

impl Kernel {
    /// One finger on a touchscreen (spec 13.2): the first finger is the touch pointer; a second
    /// one in the same window may start `PINCH` and `ROTATE`.
    pub(super) fn touch_input(&mut self, window: u32, t: TouchReport) {
        // fingers of a window that closed lift nowhere (winit reports no cancel on Windows)
        let closed: Vec<u32> = self
            .gestures
            .fingers
            .iter()
            .map(|f| f.window)
            .filter(|w| !self.windows.get(w).is_some_and(|m| m.open))
            .collect();
        for w in closed {
            self.forget_fingers(w, true);
        }
        if t.kind == host_pointer_kind::DOWN
            && let Some(stale) = self
                .gestures
                .fingers
                .iter()
                .find(|f| f.id == t.finger)
                .copied()
        {
            // the ID of a finger whose lift never came touches again: that touch is over
            let cancel = TouchReport {
                kind: host_pointer_kind::CANCEL,
                position: stale.at,
                ..t
            };
            self.touch_input(stale.window, cancel);
        }
        let g = &mut self.gestures;
        let known = g.fingers.iter().position(|f| f.id == t.finger);
        match (t.kind, known) {
            (host_pointer_kind::DOWN, None) if g.fingers.len() < MAX_FINGERS => {
                let finger = Finger {
                    id: t.finger,
                    window,
                    at: t.position,
                };
                let mut second = false;
                match g.fingers.as_slice() {
                    [] => {
                        g.spent = false;
                        g.primary = Some(t.finger);
                    }
                    [first] if g.two.is_none() && first.window == window => {
                        let (span, angle) = geometry(first.at, t.position);
                        g.two = Some(TwoFingers {
                            fingers: [first.id, t.finger],
                            window,
                            span,
                            angle,
                            node: None,
                        });
                        second = true;
                    }
                    _ => {}
                }
                g.fingers.push(finger);
                if g.primary == Some(t.finger) {
                    self.touch_pointer(window, t);
                }
                // two fingers resting are no long press, they may still become a gesture
                if second {
                    self.end_long_press(pointer_type::TOUCH + 1);
                }
            }
            (host_pointer_kind::MOVE, Some(i)) => {
                g.fingers[i].at = t.position;
                if g.two.is_some_and(|two| two.fingers.contains(&t.finger)) {
                    self.two_fingers_moved();
                }
                // a gesture recognized just now cancelled the press: no more moves for it
                if self.gestures.primary == Some(t.finger) && !self.gestures.spent {
                    self.touch_pointer(window, t);
                }
            }
            (host_pointer_kind::UP | host_pointer_kind::CANCEL, Some(i)) => {
                g.fingers[i].at = t.position;
                let lifted = |two: &TwoFingers| two.fingers.contains(&t.finger);
                // movement since the last report is a last `changed` before `ended`
                if t.kind == host_pointer_kind::UP
                    && g.two.is_some_and(|two| two.node.is_some() && lifted(&two))
                {
                    self.two_fingers_moved();
                }
                if let Some(two) = self.gestures.two.filter(lifted) {
                    let phase = if t.kind == host_pointer_kind::UP {
                        gesture_phase::ENDED
                    } else {
                        gesture_phase::CANCELLED
                    };
                    let center = self.center(two);
                    self.gestures.two = None;
                    if let Some(node) = two.node {
                        self.gesture_event(event_type::PINCH, node, phase, 1.0, center);
                        self.gesture_event(event_type::ROTATE, node, phase, 0.0, center);
                    }
                }
                let g = &mut self.gestures;
                g.fingers.remove(i);
                let drives = g.primary == Some(t.finger) && !g.spent;
                if g.primary == Some(t.finger) {
                    g.primary = None;
                }
                if g.fingers.is_empty() {
                    g.spent = false;
                }
                if drives {
                    self.touch_pointer(window, t);
                }
            }
            _ => {}
        }
    }

    /// The primary finger as touch pointer input.
    fn touch_pointer(&mut self, window: u32, t: TouchReport) {
        self.pointer(PointerInput {
            window,
            kind: t.kind,
            pointer_type: pointer_type::TOUCH,
            button: mouse_button::NONE,
            modifiers: t.modifiers,
            position: t.position,
            wheel: [0.0; 2],
            wheel_mode: wheel_delta_mode::PIXEL,
        });
    }

    /// The midpoint of two fingers, in window coordinates.
    fn center(&self, two: TwoFingers) -> [f32; 2] {
        let at = |id: u64| {
            self.gestures
                .fingers
                .iter()
                .find(|f| f.id == id)
                .map_or([0.0; 2], |f| f.at)
        };
        midpoint(at(two.fingers[0]), at(two.fingers[1]))
    }

    /// One of two fingers moved: recognize the gesture, or report how it changed.
    fn two_fingers_moved(&mut self) {
        let Some(two) = self.gestures.two else {
            return;
        };
        let at = |id: u64| self.gestures.fingers.iter().find(|f| f.id == id);
        let (Some(a), Some(b)) = (at(two.fingers[0]), at(two.fingers[1])) else {
            return;
        };
        let (span, angle) = geometry(a.at, b.at);
        let center = midpoint(a.at, b.at);
        let turn = wrap(angle - two.angle);
        let scale = if two.span > f32::EPSILON {
            span / two.span
        } else {
            1.0
        };
        let node = if let Some(node) = two.node {
            if (scale - 1.0).abs() > f32::EPSILON {
                self.gesture_event(
                    event_type::PINCH,
                    node,
                    gesture_phase::CHANGED,
                    scale,
                    center,
                );
            }
            if turn.abs() > f32::EPSILON {
                self.gesture_event(
                    event_type::ROTATE,
                    node,
                    gesture_phase::CHANGED,
                    turn,
                    center,
                );
            }
            node
        } else {
            let moved = (span - two.span)
                .abs()
                .max(turn.to_radians().abs() * span / 2.0);
            if moved <= GESTURE_SLOP {
                return;
            }
            // the target is fixed at the start (spec 08.4 `gestures`)
            let Some(node) = self.gesture_target(two.window, center) else {
                // nobody asks for gestures: the first finger stays a plain touch
                self.gestures.two = None;
                return;
            };
            self.cancel_primary();
            // the deltas of `began` count from where the second finger touched
            self.gesture_event(event_type::PINCH, node, gesture_phase::BEGAN, scale, center);
            self.gesture_event(event_type::ROTATE, node, gesture_phase::BEGAN, turn, center);
            node
        };
        self.gestures.two = Some(TwoFingers {
            span,
            angle,
            node: Some(node),
            ..two
        });
    }

    /// A recognized gesture cancels the primary finger's press, like a pan (spec 13.2).
    fn cancel_primary(&mut self) {
        let g = &mut self.gestures;
        if g.spent {
            return;
        }
        g.spent = true;
        let Some(finger) = g.primary.and_then(|p| g.fingers.iter().find(|f| f.id == p)) else {
            return;
        };
        let (window, position) = (finger.window, finger.at);
        self.pointer(PointerInput {
            window,
            kind: host_pointer_kind::CANCEL,
            pointer_type: pointer_type::TOUCH,
            button: mouse_button::NONE,
            modifiers: 0,
            position,
            wheel: [0.0; 2],
            wheel_mode: wheel_delta_mode::PIXEL,
        });
    }

    /// The deepest enabled node under `p` with the event bit `gestures` (spec 08.4).
    fn gesture_target(&self, window: u32, p: [f32; 2]) -> Option<u32> {
        let hit = self.hit_test(window, p);
        // disabled nodes are hit but trigger nothing (spec 13.1)
        if hit
            .and_then(|h| self.nodes.slot(NodeId(h)))
            .is_some_and(|s| self.disabled(s))
        {
            return None;
        }
        let path = self.path(hit);
        self.target(&path, event_mask::GESTURES).map(|t| t.0)
    }

    /// A gesture a touchpad recognized itself: its target is fixed at `began`.
    pub(super) fn touchpad_gesture(&mut self, window: u32, g: GestureReport) {
        let i = match g.ty {
            event_type::PINCH => 0,
            event_type::ROTATE => 1,
            _ => return,
        };
        if g.phase == gesture_phase::BEGAN {
            self.gestures.pad[i] = self.gesture_target(window, g.position);
        }
        let Some(node) = self.gestures.pad[i] else {
            return;
        };
        if matches!(g.phase, gesture_phase::ENDED | gesture_phase::CANCELLED) {
            self.gestures.pad[i] = None;
        }
        self.gesture_event(g.ty, node, g.phase, g.value, g.position);
    }

    /// Queues `PINCH` or `ROTATE`: sub `GesturePhase`, the delta, the center local (spec 08.6).
    fn gesture_event(&mut self, ty: u16, node: u32, phase: u32, value: f32, center: [f32; 2]) {
        let [x, y] = self.local(node, center);
        let mut e = Event::new(ty);
        e.sub = u16::try_from(phase).unwrap_or(0);
        e.node = node;
        e.node_bound = true;
        e.v = [value.to_bits(), x.to_bits(), y.to_bits(), 0];
        self.events.push(e);
    }

    /// Forgets the fingers in `window`, which closed or went away: their lift never comes.
    /// `cancel` reports a running gesture there as cancelled.
    fn forget_fingers(&mut self, window: u32, cancel: bool) {
        if let Some(two) = self.gestures.two.filter(|two| two.window == window) {
            let center = self.center(two);
            self.gestures.two = None;
            if let Some(node) = two
                .node
                .filter(|&n| cancel && self.nodes.slot(NodeId(n)).is_some())
            {
                let phase = gesture_phase::CANCELLED;
                self.gesture_event(event_type::PINCH, node, phase, 1.0, center);
                self.gesture_event(event_type::ROTATE, node, phase, 0.0, center);
            }
        }
        let g = &mut self.gestures;
        g.fingers.retain(|f| f.window != window);
        if g.primary
            .is_some_and(|p| g.fingers.iter().all(|f| f.id != p))
        {
            g.primary = None;
        }
        if g.fingers.is_empty() {
            g.spent = false;
        }
    }

    /// A destroyed node reports no more gestures; a destroyed window keeps no fingers.
    pub(super) fn gestures_removed(&mut self, node: u32) {
        self.forget_fingers(node, false);
        let g = &mut self.gestures;
        if let Some(two) = g.two.as_mut()
            && two.node == Some(node)
        {
            g.two = None;
        }
        for target in &mut g.pad {
            if *target == Some(node) {
                *target = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{kernel, run};
    use super::{Kernel, geometry, wrap};
    use crate::parser::{Batch, flags};
    use crate::platform::{GestureReport, PlatformEvent, TouchReport};
    use crate::schema::enums::{
        align_items, event_mask, gesture_phase, host_pointer_kind, node_type as nt, window_action,
    };
    use crate::schema::{event_type, opcode, prop};
    use crate::testing::{Buf, Ev};

    /// Window 1 (200 x 200) with box 2 (100 x 100) at its origin asking for `events`.
    fn scene(events: u32) -> Kernel {
        let mut k = kernel();
        let mut b = Buf::new(1);
        b.flags = flags::QUIET;
        b.create(1, nt::WINDOW).create(2, nt::BOX).append(1, 2);
        b.set(
            1,
            prop::WINDOW_SIZE,
            0,
            [200f32.to_bits(), 200f32.to_bits(), 0, 0],
        );
        b.set(1, prop::ALIGN_ITEMS, 0, [align_items::START, 0, 0, 0]);
        b.set_f32(2, prop::WIDTH, 100.0)
            .set_f32(2, prop::HEIGHT, 100.0);
        b.set(2, prop::EVENTS, 0, [events, 0, 0, 0]);
        b.rec(opcode::WINDOW_ACTION, 0, 1, window_action::SHOW, 0, [0; 4]);
        k.apply(&Batch::new(&b.bytes()).unwrap());
        k.layout();
        let _ = run(&mut k, &Buf::new(2));
        k
    }

    fn touch(k: &mut Kernel, finger: u64, kind: u32, at: [f32; 2]) {
        k.platform_event(PlatformEvent::Touch(
            1,
            TouchReport {
                finger,
                kind,
                modifiers: 0,
                position: at,
            },
        ));
    }

    fn frame(k: &mut Kernel) -> Vec<Ev> {
        k.layout();
        run(k, &Buf::new(3))
    }

    /// (type, phase, delta, center x, center y) of the gesture events.
    fn gestures(events: &[Ev]) -> Vec<(u16, u32, f32, f32, f32)> {
        events
            .iter()
            .filter(|e| matches!(e.ty, event_type::PINCH | event_type::ROTATE))
            .map(|e| {
                let f = |i: usize| f32::from_bits(e.v[i]);
                (e.ty, u32::from(e.sub), f(0), f(1), f(2))
            })
            .collect()
    }

    /// The pointer and gesture event types.
    fn types(events: &[Ev]) -> Vec<u16> {
        events
            .iter()
            .map(|e| e.ty)
            .filter(|&ty| (event_type::POINTER_DOWN..=event_type::ROTATE).contains(&ty))
            .collect()
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    const ALL: u32 = event_mask::GESTURES | event_mask::POINTER_BUTTONS | event_mask::CLICK;

    #[test]
    fn two_fingers_pinch_and_rotate_with_phases_and_no_click() {
        let mut k = scene(ALL);
        touch(&mut k, 10, host_pointer_kind::DOWN, [40.0, 50.0]);
        touch(&mut k, 11, host_pointer_kind::DOWN, [60.0, 50.0]);
        // the first finger is the touch pointer; two fingers that hold still are no gesture
        let events = frame(&mut k);
        assert_eq!(types(&events), [event_type::POINTER_DOWN]);
        // spreading from 20 to 40 px: recognized, the press is cancelled (spec 13.2), `began`
        // carries the scale since the second finger touched
        touch(&mut k, 11, host_pointer_kind::MOVE, [80.0, 50.0]);
        let events = frame(&mut k);
        assert_eq!(
            types(&events),
            [
                event_type::POINTER_CANCEL,
                event_type::PINCH,
                event_type::ROTATE
            ]
        );
        let (pinch, rotate) = (event_type::PINCH, event_type::ROTATE);
        assert_eq!(
            gestures(&events),
            [
                (pinch, gesture_phase::BEGAN, 2.0, 60.0, 50.0),
                (rotate, gesture_phase::BEGAN, 0.0, 60.0, 50.0)
            ]
        );
        // turning the second finger a quarter clockwise around the first, same span
        touch(&mut k, 11, host_pointer_kind::MOVE, [40.0, 90.0]);
        let g = gestures(&frame(&mut k));
        assert_eq!(g.len(), 1, "only ROTATE changed: {g:?}");
        let (ty, phase, turn, cx, cy) = g[0];
        assert_eq!((ty, phase), (rotate, gesture_phase::CHANGED));
        assert!(
            close(turn, 90.0) && close(cx, 40.0) && close(cy, 70.0),
            "{g:?}"
        );
        // the first finger moving drives the gesture, not the cancelled pointer
        touch(&mut k, 10, host_pointer_kind::MOVE, [40.0, 70.0]);
        let events = frame(&mut k);
        assert!(events.iter().all(|e| e.ty != event_type::POINTER_MOVE));
        let g = gestures(&events);
        assert_eq!(g.len(), 1, "{g:?}");
        assert!(g[0].0 == pinch && close(g[0].2, 0.5), "{g:?}");
        // a lifted finger ends both; the last finger up is no click
        touch(&mut k, 11, host_pointer_kind::UP, [40.0, 90.0]);
        let events = frame(&mut k);
        assert_eq!(
            gestures(&events),
            [
                (pinch, gesture_phase::ENDED, 1.0, 40.0, 80.0),
                (rotate, gesture_phase::ENDED, 0.0, 40.0, 80.0)
            ]
        );
        touch(&mut k, 10, host_pointer_kind::UP, [40.0, 70.0]);
        let events = frame(&mut k);
        assert!(types(&events).is_empty(), "{:?}", types(&events));
        // afterwards a single tap is a click again
        touch(&mut k, 12, host_pointer_kind::DOWN, [20.0, 20.0]);
        touch(&mut k, 12, host_pointer_kind::UP, [20.0, 20.0]);
        let events = frame(&mut k);
        assert!(types(&events).contains(&event_type::CLICK));
    }

    #[test]
    fn deltas_of_one_frame_multiply_and_add() {
        let mut k = scene(ALL);
        touch(&mut k, 1, host_pointer_kind::DOWN, [50.0, 50.0]);
        touch(&mut k, 2, host_pointer_kind::DOWN, [60.0, 50.0]);
        touch(&mut k, 2, host_pointer_kind::MOVE, [80.0, 50.0]);
        assert_eq!(gestures(&frame(&mut k)).len(), 2, "began");
        // 30 -> 45 -> 90 px and 0 -> 30 -> 90 degrees within one frame (spec 08.3)
        let at = |span: f32, deg: f32| {
            let r = deg.to_radians();
            [50.0 + span * r.cos(), 50.0 + span * r.sin()]
        };
        touch(&mut k, 2, host_pointer_kind::MOVE, at(45.0, 30.0));
        touch(&mut k, 2, host_pointer_kind::MOVE, at(90.0, 90.0));
        let g = gestures(&frame(&mut k));
        assert_eq!(g.len(), 2, "{g:?}");
        assert_eq!(
            (g[0].0, g[0].1, g[1].0, g[1].1),
            (
                event_type::PINCH,
                gesture_phase::CHANGED,
                event_type::ROTATE,
                gesture_phase::CHANGED
            )
        );
        assert!(close(g[0].2, 3.0) && close(g[1].2, 90.0), "{g:?}");
        // the center is the latest one
        assert!(close(g[0].3, 50.0) && close(g[0].4, 95.0), "{g:?}");
        // a cancelled finger cancels the gesture
        touch(&mut k, 1, host_pointer_kind::CANCEL, [50.0, 50.0]);
        let g = gestures(&frame(&mut k));
        assert!(
            g.iter().all(|e| e.1 == gesture_phase::CANCELLED) && g.len() == 2,
            "{g:?}"
        );
    }

    #[test]
    fn without_a_gestures_target_the_first_finger_stays_a_tap() {
        let mut k = scene(event_mask::POINTER_BUTTONS | event_mask::CLICK);
        touch(&mut k, 1, host_pointer_kind::DOWN, [40.0, 50.0]);
        touch(&mut k, 2, host_pointer_kind::DOWN, [60.0, 50.0]);
        touch(&mut k, 2, host_pointer_kind::MOVE, [90.0, 50.0]);
        touch(&mut k, 2, host_pointer_kind::UP, [90.0, 50.0]);
        touch(&mut k, 1, host_pointer_kind::UP, [40.0, 50.0]);
        let events = frame(&mut k);
        assert!(gestures(&events).is_empty());
        assert_eq!(
            types(&events),
            [
                event_type::POINTER_DOWN,
                event_type::POINTER_UP,
                event_type::CLICK
            ]
        );
    }

    #[test]
    fn touchpad_gestures_keep_their_target_from_began() {
        let mut k = scene(ALL);
        let pad = |k: &mut Kernel, ty: u16, phase: u32, value: f32, at: [f32; 2]| {
            k.platform_event(PlatformEvent::Gesture(
                1,
                GestureReport {
                    ty,
                    phase,
                    value,
                    position: at,
                },
            ));
        };
        let p = event_type::PINCH;
        // `changed` without `began` has no target
        pad(&mut k, p, gesture_phase::CHANGED, 1.5, [10.0, 10.0]);
        assert!(gestures(&frame(&mut k)).is_empty());
        pad(&mut k, p, gesture_phase::BEGAN, 1.0, [10.0, 10.0]);
        // outside the box later: still the box's gesture
        pad(&mut k, p, gesture_phase::CHANGED, 1.5, [150.0, 10.0]);
        pad(&mut k, p, gesture_phase::ENDED, 1.0, [150.0, 10.0]);
        let g = gestures(&frame(&mut k));
        assert_eq!(
            g,
            [
                (p, gesture_phase::BEGAN, 1.0, 10.0, 10.0),
                (p, gesture_phase::CHANGED, 1.5, 150.0, 10.0),
                (p, gesture_phase::ENDED, 1.0, 150.0, 10.0)
            ]
        );
        pad(&mut k, p, gesture_phase::CHANGED, 1.5, [10.0, 10.0]);
        assert!(gestures(&frame(&mut k)).is_empty());
    }

    #[test]
    fn movement_before_the_lift_is_a_last_change() {
        let mut k = scene(ALL);
        touch(&mut k, 1, host_pointer_kind::DOWN, [40.0, 50.0]);
        touch(&mut k, 2, host_pointer_kind::DOWN, [60.0, 50.0]);
        touch(&mut k, 2, host_pointer_kind::MOVE, [80.0, 50.0]);
        assert_eq!(gestures(&frame(&mut k)).len(), 2, "began");
        // lifted 20 px further out than the last move: 40 -> 60 px
        touch(&mut k, 2, host_pointer_kind::UP, [100.0, 50.0]);
        let (pinch, rotate) = (event_type::PINCH, event_type::ROTATE);
        assert_eq!(
            gestures(&frame(&mut k)),
            [
                (pinch, gesture_phase::CHANGED, 1.5, 70.0, 50.0),
                (pinch, gesture_phase::ENDED, 1.0, 70.0, 50.0),
                (rotate, gesture_phase::ENDED, 0.0, 70.0, 50.0)
            ]
        );
    }

    #[test]
    fn two_fingers_resting_are_no_long_press() {
        let mut k = scene(ALL | event_mask::CONTEXT_MENU);
        let mut b = Buf::new(4);
        b.flags = flags::QUIET;
        b.rec(
            opcode::DEBUG_SET,
            0,
            0,
            super::super::MANUAL_CLOCK,
            0,
            [0; 4],
        );
        let _ = run(&mut k, &b);
        let hold = |k: &mut Kernel| {
            let mut b = Buf::new(5);
            b.flags = flags::QUIET;
            let ms = 600f32.to_bits();
            b.rec(opcode::DEBUG_ADVANCE_TIME, 0, 0, 0, 0, [ms, 0, 0, 0]);
            let _ = run(k, &b);
            k.tick_input();
            frame(k).iter().any(|e| e.ty == event_type::CONTEXT_MENU)
        };
        // one finger held still is a long press
        touch(&mut k, 1, host_pointer_kind::DOWN, [40.0, 50.0]);
        assert!(hold(&mut k));
        touch(&mut k, 1, host_pointer_kind::UP, [40.0, 50.0]);
        let _ = frame(&mut k);
        // two fingers held still may still become a gesture
        touch(&mut k, 1, host_pointer_kind::DOWN, [40.0, 50.0]);
        touch(&mut k, 2, host_pointer_kind::DOWN, [60.0, 50.0]);
        assert!(!hold(&mut k));
        touch(&mut k, 2, host_pointer_kind::MOVE, [80.0, 50.0]);
        assert_eq!(gestures(&frame(&mut k)).len(), 2, "began");
    }

    #[test]
    fn fingers_of_a_destroyed_window_do_not_block_touch() {
        let mut k = scene(ALL);
        // window 3 with box 4 at its origin
        let mut b = Buf::new(4);
        b.flags = flags::QUIET;
        b.create(3, nt::WINDOW).create(4, nt::BOX).append(3, 4);
        let side = 200f32.to_bits();
        b.set(3, prop::WINDOW_SIZE, 0, [side, side, 0, 0]);
        b.set(3, prop::ALIGN_ITEMS, 0, [align_items::START, 0, 0, 0]);
        b.set_f32(4, prop::WIDTH, 100.0)
            .set_f32(4, prop::HEIGHT, 100.0);
        b.set(4, prop::EVENTS, 0, [ALL, 0, 0, 0]);
        b.rec(opcode::WINDOW_ACTION, 0, 3, window_action::SHOW, 0, [0; 4]);
        let _ = run(&mut k, &b);
        // a finger down in window 1, which goes away before the finger lifts
        touch(&mut k, 1, host_pointer_kind::DOWN, [40.0, 50.0]);
        let mut b = Buf::new(5);
        b.flags = flags::QUIET;
        b.rec(opcode::DESTROY, 0, 1, 0, 0, [0; 4]);
        let _ = run(&mut k, &b);
        let _ = frame(&mut k);
        let tap = |k: &mut Kernel, finger: u64| {
            for kind in [host_pointer_kind::DOWN, host_pointer_kind::UP] {
                k.platform_event(PlatformEvent::Touch(
                    3,
                    TouchReport {
                        finger,
                        kind,
                        modifiers: 0,
                        position: [20.0, 20.0],
                    },
                ));
            }
            types(&frame(k))
        };
        // a new finger in window 3 is the touch pointer again
        let click = [
            event_type::POINTER_DOWN,
            event_type::POINTER_UP,
            event_type::CLICK,
        ];
        assert_eq!(tap(&mut k, 2), click);
        // and so is a finger that reuses the stale ID
        assert_eq!(tap(&mut k, 1), click);
    }

    #[test]
    fn a_reused_finger_id_starts_a_new_touch() {
        let mut k = scene(ALL);
        // the lift of finger 1 never came
        touch(&mut k, 1, host_pointer_kind::DOWN, [80.0, 80.0]);
        let _ = frame(&mut k);
        touch(&mut k, 1, host_pointer_kind::DOWN, [20.0, 20.0]);
        touch(&mut k, 1, host_pointer_kind::UP, [20.0, 20.0]);
        assert_eq!(
            types(&frame(&mut k)),
            [
                event_type::POINTER_CANCEL,
                event_type::POINTER_DOWN,
                event_type::POINTER_UP,
                event_type::CLICK
            ]
        );
    }

    #[test]
    fn angles_are_clockwise_and_wrap() {
        // y points down: straight down from `a` is 90 degrees clockwise
        let (span, angle) = geometry([0.0, 0.0], [0.0, 2.0]);
        assert!((span - 2.0).abs() < 1e-6 && (angle - 90.0).abs() < 1e-4);
        assert!((wrap(350.0) + 10.0).abs() < 1e-4);
        assert!((wrap(-190.0) - 170.0).abs() < 1e-4);
        assert!((wrap(180.0) - 180.0).abs() < 1e-4);
    }
}
