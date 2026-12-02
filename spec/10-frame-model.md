# 10 Frame model

## 10.1 Batches

- A batch (one call of `strata_submit`) is applied **atomically**: completely within one frame, never spread over two frames. Intermediate states of a batch are never visible.
- All batches that have arrived by the start of a frame are applied in that frame. Batches that arrive during a frame belong to the next one.
- **Ordering:** On arrival in `strata_submit` every batch receives a global, strictly increasing sequence number (atomic counter). Batches are applied in this order. Consequently: batches of one thread in call order; batches of different threads in the order in which their `strata_submit` calls received the sequence number.
- Error handling within a batch: see [03](03-buffer-format.md), flag `STRICT`.

## 10.2 Pipeline of a frame

| Stage | Content |
| --- | --- |
| 1 Input | Read operating system events, hit test, update states (hover, pressed, focus), produce input events |
| 2 Commands | Apply pending batches; answer queries without layout dependency |
| 3 Templates | Evaluate bindings of template parameters, run behaviors |
| 4 Style | Resolve state variants, inheritance and animations into effective values |
| 5 Text | Shape changed text nodes, use caches |
| 6 Layout | Lay out changed subtrees; produce `LAYOUT`, `SCROLL`, `VISIBLE_RANGE`; answer queries with layout dependency |
| 7 Semantics | Update the semantics tree for changed nodes and report it to the platform |
| 8 Scene | Build the draw list; reuse unchanged subtrees from the cache |
| 9 Render | Render and present every visible window with changes |
| 10 Events | Fill the app's event buffer |

Every stage MUST work incrementally: cost proportional to the changes, not to the tree size. Exception: stage 9 repaints whole windows when needed, but uses cached layers.

## 10.3 When a frame is rendered

- The core renders a window only when something visible changed, an animation is running, an animated shader is visible or `frame_events` is set.
- Without changes the core MUST NOT render frames (no continuous rendering while idle).
- Occluded or minimized windows (`WINDOW_OCCLUSION_CHANGED` with 0) are not rendered; animations keep running in time but are not drawn.
- Presentation is synchronized with the refresh of the display the window mostly sits on. Displays with variable refresh rates (120 Hz, ProMotion) MUST be supported.

## 10.4 Latency

- A state change caused by input (e.g. `hover`, `pressed`) MUST be visible in the next presented frame without involving the app.
- A batch that arrives before a frame starts MUST be visible in that frame.
- The app receives input events at the latest in the `strata_frame` call that follows the frame in which they occurred.

## 10.5 Timing for the app

For apps that compute every frame themselves (games, visualizations), the core delivers a `FRAME` event with a timestamp before rendering when `frame_events` is set. The app SHOULD then submit its changes immediately; the core still applies batches that arrive before the end of stage 1 of the next frame in that frame.

## 10.6 Internal threads (note)

The core MAY use threads internally (rendering, decoding, shaping). This is invisible to the app: all events come from `strata_frame` on the UI thread.

## 10.7 Performance budget

Targets for version 1 on an average laptop of the last three years. They are monitored with benchmarks in CI from milestone 1 on ([27](27-testing-tools.md)).

| Metric | Target |
| --- | --- |
| core share per frame at 60 Hz | below 4 ms |
| core share per frame at 120 Hz | below 2 ms |
| applying a command | below 20 ns on average |
| `strata_submit` with 10,000 `SET` | below 0.5 ms |
| `SET_BULK` with 10,000 entries | below 0.2 ms |
| cold start to first frame | below 150 ms |
| core memory without content | below 30 MB |
| memory per node without text and resources | below 256 bytes |
| library size on desktop | below 8 MB |
| reaction to hover/pressed | one frame |
| proof benchmark | Python animates 10,000 nodes (position and color) at 60 frames per second |
