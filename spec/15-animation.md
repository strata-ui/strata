# 15 Animation

Animations are described once and run by the core. The app is not involved during an animation; it stays smooth even when the app is busy.

## 15.1 Easing

| Easing | Parameters `params[0..3]` | Definition |
| --- | --- | --- |
| `linear` | none | linear |
| `ease` | none | cubic Bézier curve (0.25, 0.1, 0.25, 1) |
| `ease_in` | none | (0.42, 0, 1, 1) |
| `ease_out` | none | (0, 0, 0.58, 1) |
| `ease_in_out` | none | (0.42, 0, 0.58, 1) |
| `standard` | none | (0.2, 0, 0, 1), default for UI transitions |
| `emphasized` | none | (0.05, 0.7, 0.1, 1), for emphasized enter and exit |
| `cubic_bezier` | x1, y1, x2, y2 | free; x values clamped to 0..1 |
| `spring` | stiffness (default 300), damping (30), mass (1), initial velocity (0) | damped spring; the duration is ignored, the animation ends when distance to the target and velocity are below 0.1 % of the distance |
| `steps` | count, position (0 = jump at the end, 1 = at the start) | steps |

A parameter value of 0 for `spring` means the respective default.

## 15.2 Interpolation

| Type | Interpolation |
| --- | --- |
| `f32`, `vec2`, `vec4`, `rect` | component-wise linear |
| `color` | component-wise in premultiplied, gamma-encoded sRGB (like CSS) |
| `length` | linear when start and target have the same unit. With different units the value jumps without animation (diagnostic with `VALIDATE`). |

Only properties marked "A" in the catalog are animatable.

## 15.3 Transitions

`SET_TRANSITION` specifies for a property of a node that every later change of its **effective value** is animated, whether caused by `SET`, `RESET`, a state change (hover, press, focus) or changed inheritance.

- The animation starts at the currently **displayed** value, even in the middle of a running animation (retargeting without a jump). Springs keep the current velocity.
- `delay_ms` delays the start.
- Empty data in `SET_TRANSITION` removes the transition; running transitions jump to the target.
- Transitions do not produce `ANIMATION_END`.

*Example:* A button with a transition on `background_color` (150 ms, `standard`) and state variants for `hover` and `pressed` animates every color change without the app handling a single event.

## 15.4 Explicit animations

**ANIMATE** sets the base value of the property to the target value immediately (like `SET`) and animates the displayed value from the current displayed value to it. After the end the target value remains. `iterations` is 1, or infinite together with the flag `alternate` (pulsing between start and target until `STOP_ANIMATION`).

**ANIMATE_KEYFRAMES** plays a keyframes resource. The value type of the resource MUST match the type of the property. Without the flag `keep_final`, the normal effective value applies again after the end; with `keep_final`, the last keyframe value is set as the base value. `iterations` may be infinite; `alternate` reverses every second iteration.

**Conflicts.** At most one animation runs per node and property. A new animation (explicit or transition) replaces the running one; the replaced one receives `ANIMATION_END` with "cancelled" if it was explicit.

**End.** Explicit animations report `ANIMATION_END`. If an animation ends while the window is occluded, the event is still produced at the scheduled time.

## 15.5 Time base

The core uses a monotonic clock. Animation values are computed for the expected presentation time of the frame. In headless mode, tests control the clock with `DEBUG_SET` ([27](27-testing-tools.md)).

## 15.6 Reduced motion

If "reduce motion" is active in the system settings and `follow_system_settings` is set on the app node, the following applies to all animations and transitions without the flag `essential`:

- Properties of the Layout and Transform groups jump without animation.
- Springs jump without animation.
- Opacity and color transitions are kept, but last at most 150 ms.
- Infinite animations (`iterations` infinite) are not started; the core immediately reports `ANIMATION_END` with "cancelled".

`essential` is meant for motion that carries information (e.g. a progress bar), not for decoration.

## 15.7 Cost (note)

Animations of properties in the Transform and Appearance groups do not trigger layout and are practically free. Animations of layout properties (`width`, `padding_*`, `gap_*`) trigger a layout of the affected subtree every frame. Bindings SHOULD point this out in their documentation.
