//! Animation arithmetic (spec 15): easing curves, springs, interpolation of fixed-size values
//! and the progress of one running animation. Pure functions of time; the kernel decides what
//! runs and when.
//!
//! Only `+`, `-`, `*`, `/` and comparisons are used (no `libm`), so headless frames on the
//! manual clock are the same bits on every platform (spec 14.8, 27.1).

use std::sync::Arc;

use crate::schema::ValueType;
use crate::schema::enums::easing;

/// Easing of a transition or animation: an `Easing` value and its parameters (spec 15.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve {
    /// Enum `Easing`.
    pub easing: u32,
    /// `params[0..3]`.
    pub params: [f32; 4],
}

/// Spring parameters with the defaults of spec 15.1 for zero values.
fn spring_params(params: [f32; 4]) -> (f64, f64, f64, f64) {
    let or = |v: f32, default: f64| {
        let v = f64::from(v);
        if v.is_finite() && v != 0.0 {
            v.abs()
        } else {
            default
        }
    };
    let velocity = f64::from(params[3]);
    (
        or(params[0], 300.0),
        or(params[1], 30.0),
        or(params[2], 1.0),
        if velocity.is_finite() { velocity } else { 0.0 },
    )
}

/// One coordinate of a cubic Bézier curve from (0, 0) to (1, 1) at parameter `s`.
fn bezier(p1: f64, p2: f64, s: f64) -> f64 {
    let r = 1.0 - s;
    3.0 * r * r * s * p1 + 3.0 * r * s * s * p2 + s * s * s
}

/// `y` of a CSS cubic Bézier easing at `x`: the parameter is found by bisection, which needs
/// no derivative and the same number of steps for every input.
fn cubic(x1: f64, y1: f64, x2: f64, y2: f64, x: f64) -> f64 {
    let (x1, x2) = (x1.clamp(0.0, 1.0), x2.clamp(0.0, 1.0));
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    // 2^-40 of the parameter is far below what a color or a pixel can show
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if bezier(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bezier(y1, y2, 0.5 * (lo + hi))
}

impl Curve {
    /// `linear`.
    pub const LINEAR: Self = Self {
        easing: easing::LINEAR,
        params: [0.0; 4],
    };

    /// Eased progress for linear progress `t` in 0..=1. Springs are not a function of `t`
    /// ([`Spring`]); here they act like `linear`.
    pub fn ease(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        let p = self.params.map(f64::from);
        match self.easing {
            easing::EASE => cubic(0.25, 0.1, 0.25, 1.0, t),
            easing::EASE_IN => cubic(0.42, 0.0, 1.0, 1.0, t),
            easing::EASE_OUT => cubic(0.0, 0.0, 0.58, 1.0, t),
            easing::EASE_IN_OUT => cubic(0.42, 0.0, 0.58, 1.0, t),
            easing::STANDARD => cubic(0.2, 0.0, 0.0, 1.0, t),
            easing::EMPHASIZED => cubic(0.05, 0.7, 0.1, 1.0, t),
            easing::CUBIC_BEZIER if p.iter().all(|v| v.is_finite()) => {
                cubic(p[0], p[1], p[2], p[3], t)
            }
            easing::STEPS => {
                let count = if p[0].is_finite() && p[0] >= 1.0 {
                    p[0].min(1.0e6).floor()
                } else {
                    1.0
                };
                // CSS jump-start shows the first step already at t = 0
                let jump_at_start = p[1].is_finite() && p[1] >= 0.5;
                let step = if jump_at_start {
                    ((t * count).floor() + 1.0).min(count)
                } else {
                    (t * count).floor()
                };
                (step / count).min(1.0)
            }
            _ => t,
        }
    }

    /// Whether `easing` is a value of the enum `Easing`.
    pub fn known(self) -> bool {
        self.easing <= easing::STEPS
    }

    /// Whether this is a spring (duration ignored, spec 15.1).
    pub fn is_spring(self) -> bool {
        self.easing == easing::SPRING
    }
}

/// A damped spring from 0 towards 1, advanced in fixed 1 ms steps (semi-implicit Euler), so
/// its course does not depend on the frame rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    position: f64,
    /// In distances per second.
    velocity: f64,
    /// Milliseconds simulated so far.
    elapsed: f64,
}

/// A spring that has not settled after this long is stopped at its target.
const SPRING_LIMIT_MS: f64 = 10_000.0;

impl Spring {
    /// A spring at rest at 0 with `velocity` in distances per second.
    pub fn new(velocity: f64) -> Self {
        Self {
            position: 0.0,
            velocity: if velocity.is_finite() { velocity } else { 0.0 },
            elapsed: 0.0,
        }
    }

    /// Position after `ms` milliseconds, and whether the spring has settled: distance to the
    /// target and velocity below 0.1 % of the distance (spec 15.1).
    pub fn at(&mut self, params: [f32; 4], ms: f64) -> (f64, bool) {
        let (stiffness, damping, mass, _) = spring_params(params);
        let target = ms.clamp(0.0, SPRING_LIMIT_MS);
        while self.elapsed + 1.0 <= target {
            let accel = (-stiffness * (self.position - 1.0) - damping * self.velocity) / mass;
            self.velocity += accel * 0.001;
            self.position += self.velocity * 0.001;
            self.elapsed += 1.0;
        }
        let settled = ((1.0 - self.position).abs() < 0.001 && self.velocity.abs() < 0.001)
            || self.elapsed >= SPRING_LIMIT_MS;
        (if settled { 1.0 } else { self.position }, settled)
    }

    /// Velocity in distances per second.
    pub fn velocity(&self) -> f64 {
        self.velocity
    }
}

/// The initial velocity a spring curve asks for.
pub fn spring_velocity(params: [f32; 4]) -> f64 {
    spring_params(params).3
}

fn f(w: u32) -> f64 {
    f64::from(f32::from_bits(w))
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "interpolated values lie between two f32 values"
)]
fn bits(v: f64) -> u32 {
    (v as f32).to_bits()
}

fn lerp(a: f64, b: f64, k: f64) -> f64 {
    a + (b - a) * k
}

/// The value `k` of the way from `from` to `to` (spec 15.2); `k` may leave 0..1 (springs
/// overshoot). `None` when the type does not interpolate or the units differ: the value then
/// jumps.
pub fn interpolate(ty: ValueType, from: [u32; 4], to: [u32; 4], k: f64) -> Option<[u32; 4]> {
    match ty {
        ValueType::F32 | ValueType::Vec2 | ValueType::Vec4 | ValueType::Rect => {
            let mut out = [0; 4];
            for i in 0..4 {
                out[i] = bits(lerp(f(from[i]), f(to[i]), k));
            }
            Some(out)
        }
        ValueType::Length if from[1] == to[1] => {
            Some([bits(lerp(f(from[0]), f(to[0]), k)), from[1], 0, 0])
        }
        // premultiplied, gamma-encoded sRGB, like CSS
        ValueType::Color => {
            let (a0, a1) = (f(from[3]), f(to[3]));
            let alpha = lerp(a0, a1, k).clamp(0.0, 1.0);
            let mut out = [0, 0, 0, bits(alpha)];
            for i in 0..3 {
                let premul = lerp(f(from[i]) * a0, f(to[i]) * a1, k);
                let straight = if alpha > 0.0 { premul / alpha } else { 0.0 };
                out[i] = bits(straight.clamp(0.0, 1.0));
            }
            Some(out)
        }
        _ => None,
    }
}

/// The share of the move `from_old -> to_old` along `from_new -> to_new`: a spring's
/// velocity (distances of the old move per second) projected onto the new move, so a
/// reversal first slows down (spec 15.3: springs keep their velocity).
pub fn project(from_old: [u32; 4], to_old: [u32; 4], from_new: [u32; 4], to_new: [u32; 4]) -> f64 {
    let (mut dot, mut len) = (0.0, 0.0);
    for i in 0..4 {
        let a = f(to_old[i]) - f(from_old[i]);
        let b = f(to_new[i]) - f(from_new[i]);
        if a.is_finite() && b.is_finite() {
            dot += a * b;
            len += b * b;
        }
    }
    if len > 0.0 { dot / len } else { 0.0 }
}

/// One keyframe of an `ANIMATE_KEYFRAMES` animation (spec 15.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Keyframe {
    /// Position in the iteration, 0..=1, ascending.
    pub offset: f64,
    /// Easing towards the next keyframe; springs act like `linear` here.
    pub curve: Curve,
    /// The value.
    pub value: [u32; 4],
}

/// The value of keyframes at iteration progress `phase`.
fn keyframes_at(ty: ValueType, frames: &[Keyframe], phase: f64) -> [u32; 4] {
    let Some(first) = frames.first() else {
        return [0; 4];
    };
    if phase <= first.offset {
        return first.value;
    }
    for pair in frames.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if phase <= b.offset {
            let span = b.offset - a.offset;
            let local = if span > 0.0 {
                (phase - a.offset) / span
            } else {
                1.0
            };
            let k = a.curve.ease(local);
            return interpolate(ty, a.value, b.value, k).unwrap_or(if k >= 1.0 {
                b.value
            } else {
                a.value
            });
        }
    }
    frames.last().map_or(first.value, |f| f.value)
}

/// One running animation of one property (spec 15.3, 15.4).
#[derive(Clone, Debug, PartialEq)]
pub struct Animation {
    /// Value type of the property.
    pub ty: ValueType,
    /// Displayed value at the start.
    pub from: [u32; 4],
    /// Target value.
    pub to: [u32; 4],
    /// Clock time of the start, after the delay.
    pub start_ms: f64,
    /// Duration of one iteration (ignored by springs).
    pub duration_ms: f64,
    /// Easing.
    pub curve: Curve,
    /// Endless (`iterations` infinite); only with `alternate` per spec 15.4.
    pub endless: bool,
    /// Every second iteration runs backwards.
    pub alternate: bool,
    /// From `ANIMATE` (reports `ANIMATION_END`), not from a transition.
    pub explicit: bool,
    /// The state of a spring curve.
    pub spring: Option<Spring>,
    /// Keyframes instead of `from` and `to` (`ANIMATE_KEYFRAMES`), with the iteration count
    /// (infinite allowed).
    pub keyframes: Option<(Arc<[Keyframe]>, f64)>,
}

impl Animation {
    /// The displayed value at clock time `now` and whether the animation has ended.
    pub fn sample(&mut self, now: f64) -> ([u32; 4], bool) {
        let elapsed = now - self.start_ms;
        if elapsed <= 0.0 || !elapsed.is_finite() {
            return (self.from, false);
        }
        let jump = |k: f64, done: bool, a: &Self| {
            let value =
                interpolate(a.ty, a.from, a.to, k).unwrap_or(if k >= 1.0 { a.to } else { a.from });
            (value, done)
        };
        if let Some(spring) = self.spring.as_mut() {
            let (k, settled) = spring.at(self.curve.params, elapsed);
            let done = settled && !self.endless;
            return jump(if settled { 1.0 } else { k }, done, self);
        }
        if let Some((frames, iterations)) = &self.keyframes {
            return keyframes_sample(self, frames, *iterations, elapsed);
        }
        if self.duration_ms <= 0.0 || !self.duration_ms.is_finite() {
            return (self.to, !self.endless);
        }
        let local = elapsed / self.duration_ms;
        if !self.endless && local >= 1.0 {
            return (self.to, true);
        }
        let iteration = local.floor();
        let mut phase = local - iteration;
        if self.alternate && (iteration * 0.5).fract() != 0.0 {
            phase = 1.0 - phase;
        }
        jump(self.curve.ease(phase), false, self)
    }
}

/// Progress of a keyframes animation `elapsed` ms after its start.
fn keyframes_sample(
    a: &Animation,
    frames: &[Keyframe],
    iterations: f64,
    elapsed: f64,
) -> ([u32; 4], bool) {
    let iterations = if iterations.is_nan() || iterations <= 0.0 {
        1.0
    } else {
        iterations
    };
    let phase_of = |local: f64| {
        let iteration = local.floor();
        let mut phase = local - iteration;
        // the exact end of an iteration shows its last keyframe
        if phase == 0.0 && local > 0.0 {
            phase = 1.0;
        }
        let odd = ((if phase.to_bits() == 1.0f64.to_bits() {
            iteration - 1.0
        } else {
            iteration
        }) * 0.5)
            .fract()
            != 0.0;
        if a.alternate && odd {
            1.0 - phase
        } else {
            phase
        }
    };
    if a.duration_ms <= 0.0 || !a.duration_ms.is_finite() {
        let end = if iterations.is_finite() {
            iterations
        } else {
            1.0
        };
        return (
            keyframes_at(a.ty, frames, phase_of(end)),
            iterations.is_finite(),
        );
    }
    let local = elapsed / a.duration_ms;
    if iterations.is_finite() && local >= iterations {
        return (keyframes_at(a.ty, frames, phase_of(iterations)), true);
    }
    (keyframes_at(a.ty, frames, phase_of(local)), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn named_curves_match_their_bezier_points() {
        let curve = |e| Curve {
            easing: e,
            params: [0.0; 4],
        };
        for e in [
            easing::LINEAR,
            easing::EASE,
            easing::EASE_IN,
            easing::EASE_OUT,
            easing::EASE_IN_OUT,
            easing::STANDARD,
            easing::EMPHASIZED,
        ] {
            assert!(same(curve(e).ease(0.0), 0.0), "{e} at 0");
            assert!(same(curve(e).ease(1.0), 1.0), "{e} at 1");
        }
        assert!(same(curve(easing::LINEAR).ease(0.3), 0.3));
        // ease-in-out is symmetric: half time, half way
        assert!(same(curve(easing::EASE_IN_OUT).ease(0.5), 0.5));
        // ease-in starts slowly, ease-out fast
        assert!(curve(easing::EASE_IN).ease(0.25) < 0.25);
        assert!(curve(easing::EASE_OUT).ease(0.25) > 0.25);
        // CSS reference: ease at 0.5 is about 0.8024
        assert!((curve(easing::EASE).ease(0.5) - 0.8024).abs() < 1e-3);
    }

    #[test]
    fn steps_jump_at_the_end_or_the_start() {
        let steps = |count: f32, start: f32| Curve {
            easing: easing::STEPS,
            params: [count, start, 0.0, 0.0],
        };
        assert!(same(steps(4.0, 0.0).ease(0.3), 0.25));
        assert!(same(steps(4.0, 1.0).ease(0.3), 0.5));
        assert!(same(steps(4.0, 1.0).ease(0.0), 0.25));
        assert!(same(steps(4.0, 0.0).ease(1.0), 1.0));
    }

    #[test]
    fn a_spring_settles_on_its_target_with_defaults() {
        let mut spring = Spring::new(0.0);
        let (mid, settled) = spring.at([0.0; 4], 50.0);
        assert!(mid > 0.0 && mid < 1.0 && !settled);
        let (end, settled) = spring.at([0.0; 4], 2_000.0);
        assert!(settled && same(end, 1.0));
        // the same course whatever the frame steps were
        let mut once = Spring::new(0.0);
        let mut steps = Spring::new(0.0);
        for ms in [7.0, 16.0, 33.0, 120.0] {
            steps.at([0.0; 4], ms);
        }
        assert_eq!(once.at([0.0; 4], 120.0), steps.at([0.0; 4], 120.0));
    }

    #[test]
    fn values_interpolate_by_type() {
        let w = |v: [f32; 4]| v.map(f32::to_bits);
        let mid = interpolate(
            ValueType::Vec2,
            w([0.0, 10.0, 0.0, 0.0]),
            w([10.0, 30.0, 0.0, 0.0]),
            0.5,
        );
        assert_eq!(mid, Some(w([5.0, 20.0, 0.0, 0.0])));
        // colors mix premultiplied: half way from opaque red to transparent blue stays red
        let red = w([1.0, 0.0, 0.0, 1.0]);
        let clear_blue = w([0.0, 0.0, 1.0, 0.0]);
        assert_eq!(
            interpolate(ValueType::Color, red, clear_blue, 0.5),
            Some(w([1.0, 0.0, 0.0, 0.5]))
        );
        // lengths in different units jump
        let px = [10.0f32.to_bits(), 0, 0, 0];
        let percent = [50.0f32.to_bits(), 1, 0, 0];
        assert_eq!(interpolate(ValueType::Length, px, percent, 0.5), None);
        assert_eq!(
            interpolate(ValueType::Bool, [0; 4], [1, 0, 0, 0], 0.5),
            None
        );
    }

    #[test]
    fn an_animation_runs_once_or_alternates() {
        let w = |v: f32| [v.to_bits(), 0, 0, 0];
        let mut a = Animation {
            ty: ValueType::F32,
            from: w(0.0),
            to: w(1.0),
            start_ms: 100.0,
            duration_ms: 200.0,
            curve: Curve {
                easing: easing::LINEAR,
                params: [0.0; 4],
            },
            endless: false,
            alternate: false,
            explicit: true,
            spring: None,
            keyframes: None,
        };
        assert_eq!(a.sample(50.0), (w(0.0), false));
        assert_eq!(a.sample(200.0), (w(0.5), false));
        assert_eq!(a.sample(300.0), (w(1.0), true));
        a.endless = true;
        a.alternate = true;
        // the second iteration runs back
        assert_eq!(a.sample(350.0), (w(0.75), false));
        // a reversal projects the velocity backwards
        assert!(project(w(0.0), w(10.0), w(5.0), w(0.0)) + 2.0 < 1e-12);
    }

    #[test]
    fn keyframes_run_per_segment_and_alternate() {
        let w = |v: f32| [v.to_bits(), 0, 0, 0];
        let linear = Curve {
            easing: easing::LINEAR,
            params: [0.0; 4],
        };
        let frames: Arc<[Keyframe]> = Arc::from(vec![
            Keyframe {
                offset: 0.0,
                curve: linear,
                value: w(0.0),
            },
            Keyframe {
                offset: 0.5,
                curve: linear,
                value: w(10.0),
            },
            Keyframe {
                offset: 1.0,
                curve: linear,
                value: w(0.0),
            },
        ]);
        let mut a = Animation {
            ty: ValueType::F32,
            from: w(0.0),
            to: w(0.0),
            start_ms: 0.0,
            duration_ms: 100.0,
            curve: linear,
            endless: false,
            alternate: false,
            explicit: true,
            spring: None,
            keyframes: Some((frames, 2.0)),
        };
        assert_eq!(a.sample(25.0), (w(5.0), false));
        assert_eq!(a.sample(50.0), (w(10.0), false));
        assert_eq!(a.sample(175.0), (w(5.0), false));
        assert_eq!(a.sample(200.0), (w(0.0), true));
        a.alternate = true;
        // the second iteration runs back: at 130 ms the phase is 0.7
        assert_eq!(a.sample(130.0), (w(6.0), false));
    }
}
