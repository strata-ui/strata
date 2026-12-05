//! Drag and drop inside the app (spec 13.5, events in spec 08 "Drag and drop"): a
//! `draggable` node starts a drag past a distance, nodes with a matching `drop_target` take
//! it, the dragged node follows the pointer as a preview, and `scroll` nodes scroll at their
//! edges. Drags from other apps (spec 13.5 "With the system") come as platform reports and
//! reach the same drop targets.

use std::sync::Arc;

use super::Kernel;
use super::input::PointerInput;
use crate::context::events::{Event, Payload, PayloadWriter};
use crate::layout::Layout;
use crate::parser::formats;
use crate::platform::SystemDrag;
use crate::platform::clipboard::ClipItem;
use crate::schema::enums::{
    clipboard_format, cursor, drag_result, drop_effect, host_pointer_kind, mouse_button,
    pointer_type, state_mask,
};
use crate::schema::{NodeId, event_type, prop};

/// Distance a mouse or pen moves before a drag starts (spec 13.5).
const START_MOUSE: f32 = 4.0;
/// Distance a touch moves, after holding, before a drag starts.
const START_TOUCH: f32 = 10.0;
/// How long a touch holds before it may drag.
const HOLD_TOUCH_MS: f64 = 300.0;
/// The outer band of a `scroll` node that scrolls during a drag (spec 13.5).
const EDGE: f32 = 40.0;
/// Scroll speed at the very edge, logical px per second.
const EDGE_SPEED: f32 = 1200.0;
/// The longest step one frame of edge scrolling makes, so a stalled frame does not jump.
const EDGE_STEP_MS: f64 = 100.0;
/// Opacity of the preview (spec 13.5).
pub(super) const PREVIEW_OPACITY: f32 = 0.7;

/// A press on a draggable node, and the drag once it started.
#[derive(Clone, Debug)]
pub(super) struct Drag {
    pointer: u32,
    pointer_type: u32,
    window: u32,
    source: u32,
    start: [f32; 2],
    start_ms: f64,
    /// The pointer's last position in the window.
    at: [f32; 2],
    started: bool,
    /// Where the source's border box was at the start, so the preview stays under the
    /// pointer when the source scrolls.
    origin: [f32; 2],
    /// `drag_data` as read at the start: a self-contained `ClipboardData` and its formats.
    payload: Arc<[u8]>,
    formats: Vec<(u32, String)>,
    /// The drop target under the pointer.
    target: Option<u32>,
    /// When the edge scrolling last moved, and whether it may move on.
    tick_ms: f64,
    scrolling: bool,
    /// A drag from another app (spec 13.5 "With the system"): no source node, no preview,
    /// and the platform shows the cursor.
    system: bool,
    /// The effect last reported to the platform for a drag from another app.
    reported: u32,
}

/// The drag of this context; one at a time (spec 13.5 speaks of the primary pointer).
#[derive(Clone, Debug, Default)]
pub(super) struct Dnd {
    drag: Option<Drag>,
    /// Edge scrolling moved content under the pointer: find the target after layout.
    retarget: bool,
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Whether a drag format and a target format are the same; MIME types of `custom` compare
/// without case.
fn same_format(a: &(u32, String), b: (u32, &str)) -> bool {
    a.0 == b.0 && (a.0 != clipboard_format::CUSTOM || a.1.eq_ignore_ascii_case(b.1))
}

/// spec 04.4 `FormatList` of the formats a target takes.
fn format_list(list: &[(u32, String)]) -> Payload {
    let mut w = PayloadWriter::default();
    w.u32(u32::try_from(list.len()).unwrap_or(0));
    for (format, mime) in list {
        w.u32(*format);
        w.data_ref(mime.as_bytes());
    }
    w.finish()
}

/// `items` as a self-contained `ClipboardData` (as `drag_data` is kept, spec 04.4) and its
/// formats; unknown formats are left out.
fn clip_payload(items: &[ClipItem]) -> (Arc<[u8]>, Vec<(u32, String)>) {
    let items: Vec<&ClipItem> = items
        .iter()
        .filter(|i| i.format <= clipboard_format::CUSTOM)
        .collect();
    let fixed = 4 + 20 * items.len();
    let mut list = Vec::with_capacity(fixed);
    let mut tail = Vec::new();
    let word = |v: usize| u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes();
    list.extend(word(items.len()));
    for item in &items {
        list.extend(item.format.to_le_bytes());
        for bytes in [item.mime.as_bytes(), &item.data] {
            // spec 04.4: empty data has offset 0; offsets count from the list's start
            let offset = if bytes.is_empty() {
                0
            } else {
                fixed + tail.len()
            };
            list.extend(word(offset));
            list.extend(word(bytes.len()));
            tail.extend_from_slice(bytes);
            tail.resize(tail.len().next_multiple_of(4), 0);
        }
    }
    list.extend(tail);
    let formats = items.iter().map(|i| (i.format, i.mime.clone())).collect();
    (Arc::from(list), formats)
}

/// The `DragResult` of a drop with `effect` (enum `DropEffect`).
fn result_of(effect: u32) -> u32 {
    match effect {
        drop_effect::COPY => drag_result::COPY,
        drop_effect::MOVE => drag_result::MOVE,
        drop_effect::LINK => drag_result::LINK,
        _ => drag_result::NONE,
    }
}

/// The cursor that shows `effect` (spec 13.5); `None` shows that no drop is possible.
fn effect_cursor(effect: Option<u32>) -> u32 {
    match effect {
        Some(drop_effect::COPY) => cursor::COPY,
        Some(drop_effect::MOVE) => cursor::MOVE,
        Some(drop_effect::LINK) => cursor::ALIAS,
        _ => cursor::NO_DROP,
    }
}

impl Kernel {
    /// Before anything else sees the pointer: a running drag takes every event of its
    /// pointer but the wheel, and a touch that held long enough starts its drag here, before
    /// a scroll node could take the movement as a pan (spec 13.5). True when consumed.
    pub(super) fn dnd_early(&mut self, input: &PointerInput, id: u32, path: &[u32]) -> bool {
        let running = self
            .dnd
            .drag
            .as_ref()
            .is_some_and(|d| d.started && !d.system && d.pointer == id);
        if !running {
            let now = self.now_ms();
            let held = self.dnd.drag.as_ref().is_some_and(|d| {
                d.pointer == id
                    && d.pointer_type == pointer_type::TOUCH
                    && now - d.start_ms >= HOLD_TOUCH_MS
            });
            if held && input.kind == host_pointer_kind::MOVE {
                return self.dnd_pointer(input, id, path);
            }
            return false;
        }
        match input.kind {
            host_pointer_kind::MOVE => self.dnd_move(input.position, path),
            host_pointer_kind::UP => {
                // the release decides where it lands, not the last move
                self.dnd_retarget(input.position, path);
                self.dnd_drop(input.position);
                if let Some(s) = self.pointers.get_mut(&id) {
                    s.capture = None;
                }
            }
            host_pointer_kind::CANCEL => self.dnd_end(drag_result::CANCELLED),
            // outside the window nothing is a target; the pointer may come back
            host_pointer_kind::LEAVE => self.dnd_retarget(input.position, &[]),
            // the wheel still scrolls
            host_pointer_kind::WHEEL => return false,
            _ => {}
        }
        true
    }

    /// After the scroll nodes: a mouse or pen that moved far enough starts its drag, a
    /// release or cancel before that forgets the press. True when a drag started.
    pub(super) fn dnd_pointer(&mut self, input: &PointerInput, id: u32, path: &[u32]) -> bool {
        match input.kind {
            host_pointer_kind::MOVE => {
                if !self.dnd_should_start(input, id) || !self.dnd_start(input, id) {
                    return false;
                }
                self.dnd_move(input.position, path);
                true
            }
            host_pointer_kind::UP | host_pointer_kind::CANCEL => {
                if self
                    .dnd
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.pointer == id && !d.started)
                {
                    self.dnd.drag = None;
                }
                false
            }
            _ => false,
        }
    }

    /// A press: the deepest enabled `draggable` node on the path may start a drag, unless a
    /// behavior took the press (a slider inside a draggable row moves the slider).
    pub(super) fn dnd_arm(&mut self, input: &PointerInput, id: u32, path: &[u32], blocked: bool) {
        // another pointer's press leaves a running drag alone
        if self
            .dnd
            .drag
            .as_ref()
            .is_some_and(|d| d.started && !d.system)
        {
            return;
        }
        // a drag from another app holds the pointer; a press means it is over
        if self.dnd.drag.as_ref().is_some_and(|d| d.system) {
            self.dnd_end(drag_result::NONE);
        }
        self.dnd.drag = None;
        if input.button != mouse_button::PRIMARY || blocked || self.drag_of(id).is_some() {
            return;
        }
        let source = path.iter().copied().find(|&n| {
            self.nodes
                .slot(NodeId(n))
                .is_some_and(|s| self.words(s, prop::DRAGGABLE)[0] != 0 && !self.disabled(s))
        });
        if let Some(source) = source {
            let now = self.now_ms();
            self.dnd.drag = Some(Drag {
                pointer: id,
                pointer_type: input.pointer_type,
                window: input.window,
                source,
                start: input.position,
                start_ms: now,
                at: input.position,
                started: false,
                origin: [0.0; 2],
                payload: Arc::from(Vec::new()),
                formats: Vec::new(),
                target: None,
                tick_ms: now,
                scrolling: false,
                system: false,
                reported: drop_effect::NONE,
            });
        }
    }

    /// spec 13.5 "With the system": a drag from another app over `window` reaches the drop
    /// targets like an own drag, without `DRAG_START`, `DRAG_END` and preview; what a drop
    /// would do goes back to the platform for the other app.
    pub(super) fn system_drag(&mut self, window: u32, report: SystemDrag) {
        let ours = self
            .dnd
            .drag
            .as_ref()
            .is_some_and(|d| d.system && d.window == window);
        match report {
            SystemDrag::Enter(at, items) => {
                // an own drag goes on; nothing here takes the other one
                if self
                    .dnd
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.started && !d.system)
                {
                    self.report_effect(window, drop_effect::NONE);
                    return;
                }
                // one that left another window without a word
                if self.dnd.drag.as_ref().is_some_and(|d| d.system) {
                    self.dnd_end(drag_result::NONE);
                }
                let (payload, formats) = clip_payload(&items);
                let now = self.now_ms();
                self.dnd.drag = Some(Drag {
                    pointer: u32::MAX,
                    pointer_type: pointer_type::MOUSE,
                    window,
                    source: 0,
                    start: at,
                    start_ms: now,
                    at,
                    started: true,
                    origin: [0.0; 2],
                    payload,
                    formats,
                    target: None,
                    tick_ms: now,
                    scrolling: false,
                    system: true,
                    // the platform starts a drag with `none`
                    reported: drop_effect::NONE,
                });
                let path = self.path(self.hit_test(window, at));
                self.dnd_move(at, &path);
            }
            SystemDrag::Over(at) if ours => {
                let path = self.path(self.hit_test(window, at));
                self.dnd_move(at, &path);
            }
            SystemDrag::Leave if ours => self.dnd_end(drag_result::NONE),
            SystemDrag::Drop(at, items) if ours => {
                // the other app may give the data only now
                if !items.is_empty() {
                    let (payload, formats) = clip_payload(&items);
                    if let Some(d) = self.dnd.drag.as_mut() {
                        d.payload = payload;
                        d.formats = formats;
                    }
                }
                let path = self.path(self.hit_test(window, at));
                self.dnd_retarget(at, &path);
                self.dnd_drop(at);
            }
            SystemDrag::Over(_) | SystemDrag::Leave | SystemDrag::Drop(..) => {}
        }
    }

    /// Tells the platform what a drop of the drag from another app does now.
    fn report_effect(&mut self, window: u32, effect: u32) {
        self.ops.push(crate::platform::WindowOp::Request(
            window,
            crate::platform::WindowRequest::DropEffect(effect),
        ));
    }

    /// Whether a pressed pointer moved far enough to drag (spec 13.5); a touch that moves
    /// before it held long enough pans instead and gives up the drag.
    fn dnd_should_start(&mut self, input: &PointerInput, id: u32) -> bool {
        let now = self.now_ms();
        let Some(d) = self
            .dnd
            .drag
            .as_ref()
            .filter(|d| d.pointer == id && !d.started)
        else {
            return false;
        };
        let moved = distance(d.start, input.position);
        if d.pointer_type != pointer_type::TOUCH {
            return moved > START_MOUSE;
        }
        if now - d.start_ms < HOLD_TOUCH_MS {
            if moved > START_TOUCH {
                self.dnd.drag = None;
            }
            return false;
        }
        moved > START_TOUCH
    }

    /// Starts the drag: the press ends without a click, behaviors, the DataGrid and a touch
    /// pan let go of the pointer, `DRAG_START` goes to the source.
    fn dnd_start(&mut self, input: &PointerInput, id: u32) -> bool {
        let Some(source) = self.dnd.drag.as_ref().map(|d| d.source) else {
            return false;
        };
        let Some(slot) = self.nodes.slot(NodeId(source)) else {
            self.dnd.drag = None;
            return false;
        };
        // spec 13.5: `drag_data` is read at the start; it is stored self-contained
        let payload: Arc<[u8]> = Arc::from(self.data(slot, prop::DRAG_DATA).unwrap_or_default());
        let formats: Vec<(u32, String)> = formats::list_part(&payload, 20)
            .and_then(|list| formats::clipboard_data(list, &payload))
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|(f, mime, _)| (f, mime.to_owned()))
                    .collect()
            })
            .unwrap_or_default();
        let origin = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.rect(source))
            .map_or([0.0; 2], |r| [r.x, r.y]);
        // the press becomes the drag: no click, no selection drag in an input, no slider
        // or column resize and no pan following it
        self.cancel_press(id, input.window, input.position);
        let mut cancel = *input;
        cancel.kind = host_pointer_kind::CANCEL;
        self.behavior_pointer(&cancel, id, &[]);
        self.grid_pointer(&cancel, id, &[]);
        self.scroll_pan_forget(id);
        if let Some(d) = self.dnd.drag.as_mut() {
            d.started = true;
            d.origin = origin;
            d.payload = payload;
            d.formats = formats;
        }
        let mut e = Event::new(event_type::DRAG_START);
        e.node = source;
        e.node_bound = true;
        self.events.push(e);
        true
    }

    /// The formats of the drag that `node` takes, if it is a drop target for them.
    fn dnd_accepts(&self, node: u32) -> Option<Vec<(u32, String)>> {
        let d = self.dnd.drag.as_ref()?;
        let slot = self.nodes.slot(NodeId(node))?;
        if self.disabled(slot) {
            return None;
        }
        let stored = self.data(slot, prop::DROP_TARGET)?;
        let list = formats::list_part(stored, 12).ok()?;
        let wanted = formats::format_list(list, stored).ok()?;
        let matching: Vec<(u32, String)> = d
            .formats
            .iter()
            .filter(|f| wanted.iter().any(|w| same_format(f, *w)))
            .cloned()
            .collect();
        (!matching.is_empty()).then_some(matching)
    }

    /// The target under the pointer at `at` on `path`: leave and enter, the state
    /// `drag_over` and the cursor.
    fn dnd_retarget(&mut self, at: [f32; 2], path: &[u32]) {
        let Some((window, mouse)) = self
            .dnd
            .drag
            .as_ref()
            .map(|d| (d.window, d.pointer_type != pointer_type::TOUCH))
        else {
            return;
        };
        let found = path
            .iter()
            .find_map(|&n| self.dnd_accepts(n).map(|formats| (n, formats)));
        let (old, system) = self
            .dnd
            .drag
            .as_ref()
            .map_or((None, false), |d| (d.target, d.system));
        let new = found.as_ref().map(|(n, _)| *n);
        if old != new {
            if let Some(o) = old {
                self.dnd_leave(o);
            }
            if let Some((n, list)) = &found {
                self.set_drag_over(*n, true);
                let mut e = Event::new(event_type::DRAG_ENTER);
                e.node = *n;
                e.node_bound = true;
                e.data = Some(format_list(list));
                self.events.push(e);
            }
        }
        if let Some(d) = self.dnd.drag.as_mut() {
            d.at = at;
            d.target = new;
        }
        let effect = new
            .and_then(|n| self.nodes.slot(NodeId(n)))
            .map(|s| self.words(s, prop::DROP_EFFECT)[0]);
        if system {
            // the other app shows the cursor from the effect it hears
            let effect = effect.unwrap_or(drop_effect::NONE);
            if let Some(d) = self.dnd.drag.as_mut().filter(|d| d.reported != effect) {
                d.reported = effect;
                self.report_effect(window, effect);
            }
        } else if mouse {
            // a touch shows no cursor
            self.send_cursor(window, effect_cursor(effect));
        }
    }

    /// The pointer moved during a drag: the target, `DRAG_OVER` and the preview.
    fn dnd_move(&mut self, at: [f32; 2], path: &[u32]) {
        self.dnd_retarget(at, path);
        let Some((window, target)) = self.dnd.drag.as_mut().map(|d| {
            // the edge scrolling looks at the new place in the next frame
            d.scrolling = true;
            (d.window, d.target)
        }) else {
            return;
        };
        if let Some(n) = target {
            let [x, y] = self.local(n, at);
            let mut e = Event::new(event_type::DRAG_OVER);
            e.node = n;
            e.node_bound = true;
            e.v = [x.to_bits(), y.to_bits(), 0, 0];
            self.events.push(e);
        }
        // the preview follows the pointer
        self.repaint.insert(window);
    }

    fn dnd_leave(&mut self, node: u32) {
        self.set_drag_over(node, false);
        if self.nodes.slot(NodeId(node)).is_some() {
            let mut e = Event::new(event_type::DRAG_LEAVE);
            e.node = node;
            e.node_bound = true;
            self.events.push(e);
        }
    }

    /// The state `drag_over` of a drop target (spec 07.2).
    fn set_drag_over(&mut self, node: u32, on: bool) {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return;
        };
        let index = slot.index();
        if self.states.len() <= index {
            self.states
                .resize(index + 1, crate::schema::StateMask::BASE);
        }
        let old = self.states[index].0;
        let new = if on {
            old | state_mask::DRAG_OVER
        } else {
            old & !state_mask::DRAG_OVER
        };
        if new != old {
            self.states[index] = crate::schema::StateMask(new);
            self.layout_touch(slot, None);
        }
    }

    /// The release: `DROP` on a target that still takes the drag, `DRAG_END` to the source.
    fn dnd_drop(&mut self, at: [f32; 2]) {
        let Some(drag) = self.dnd.drag.as_ref() else {
            return;
        };
        let (target, payload) = (drag.target, Arc::clone(&drag.payload));
        // the app may have changed `drop_target` or disabled the node meanwhile
        let Some(node) = target.filter(|t| self.dnd_accepts(*t).is_some()) else {
            self.dnd_end(drag_result::NONE);
            return;
        };
        let effect = self
            .nodes
            .slot(NodeId(node))
            .map_or(drop_effect::NONE, |s| self.words(s, prop::DROP_EFFECT)[0]);
        let local = self.local(node, at);
        let mut event = Event::new(event_type::DROP);
        event.node = node;
        event.node_bound = true;
        event.a = effect;
        event.v = [local[0].to_bits(), local[1].to_bits(), 0, 0];
        // the payload is self-contained; its offsets move with it into the event buffer
        event.data = formats::self_contained(
            formats::list_part(&payload, 20).unwrap_or_default(),
            &payload,
            20,
        )
        .ok()
        .map(|(bytes, relocs)| Payload {
            bytes: bytes.into(),
            relocs: relocs.into(),
        });
        self.events.push(event);
        self.set_drag_over(node, false);
        if let Some(d) = self.dnd.drag.as_mut() {
            d.target = None;
        }
        self.dnd_end(result_of(effect));
    }

    /// Ends the drag with `result`: the target is left, the source hears `DRAG_END` (a
    /// destroyed one hears nothing, spec 08.1), and the cursor of what lies under the pointer
    /// comes back.
    fn dnd_end(&mut self, result: u32) {
        let Some(d) = self.dnd.drag.take() else {
            return;
        };
        if let Some(t) = d.target {
            self.dnd_leave(t);
        }
        // a drag from another app has no source here, and its app shows the cursor; until it
        // reports again nothing here takes it
        if d.system {
            if d.reported != drop_effect::NONE {
                self.report_effect(d.window, drop_effect::NONE);
            }
            return;
        }
        if self.nodes.slot(NodeId(d.source)).is_some() {
            let mut e = Event::new(event_type::DRAG_END);
            e.node = d.source;
            e.node_bound = true;
            e.a = result;
            self.events.push(e);
        }
        if d.pointer_type != pointer_type::TOUCH {
            let path = self.path(self.hit_test(d.window, d.at));
            self.update_cursor(d.window, &path);
        }
        self.repaint.insert(d.window);
    }

    /// Whether an own drag runs in `window`: it shows its own cursor.
    pub(super) fn dnd_window(&self) -> Option<u32> {
        self.dnd
            .drag
            .as_ref()
            .filter(|d| d.started && !d.system)
            .map(|d| d.window)
    }

    /// Escape cancels a running drag (spec 13.5); true when it did.
    pub(super) fn dnd_escape(&mut self) -> bool {
        if self.dnd_window().is_some() {
            self.dnd_end(drag_result::CANCELLED);
            return true;
        }
        false
    }

    /// A destroyed node: a source ends the drag (`cancelled`; the source itself hears no
    /// more, spec 08.1), a target is left.
    pub(super) fn dnd_removed(&mut self, node: u32) {
        let Some(d) = self.dnd.drag.as_mut() else {
            return;
        };
        if d.target == Some(node) {
            d.target = None;
            // the other app must not hear that a drop here would still do something
            if d.system && d.reported != drop_effect::NONE {
                d.reported = drop_effect::NONE;
                let window = d.window;
                self.report_effect(window, drop_effect::NONE);
                return;
            }
        }
        if d.source == node {
            if d.started {
                self.dnd_end(drag_result::CANCELLED);
            } else {
                self.dnd.drag = None;
            }
        }
    }

    /// The dragged node of a running drag in `window` and how far its preview moves: with
    /// the pointer, less what the source moved itself (a list that scrolls under it).
    pub(super) fn drag_preview(&self, window: u32, layout: &Layout) -> Option<(u32, [f32; 2])> {
        let d = self
            .dnd
            .drag
            .as_ref()
            .filter(|d| d.started && !d.system && d.window == window)?;
        let now = layout.rect(d.source).map_or(d.origin, |r| [r.x, r.y]);
        Some((
            d.source,
            [0, 1].map(|i| d.at[i] - d.start[i] - (now[i] - d.origin[i])),
        ))
    }

    /// Whether frames must keep coming: the pointer rests in a `scroll` node's edge band.
    pub(super) fn dnd_animating(&self) -> bool {
        self.dnd
            .drag
            .as_ref()
            .is_some_and(|d| d.started && d.scrolling)
    }

    /// spec 13.5: during a drag the innermost `scroll` node whose edge band holds the pointer
    /// scrolls that way, faster the closer the pointer is to the edge; what lies under the
    /// pointer then may be another target.
    pub(super) fn tick_drag(&mut self) {
        let now = self.now_ms();
        let Some((window, at, last)) = self
            .dnd
            .drag
            .as_ref()
            .filter(|d| d.started && d.scrolling)
            .map(|d| (d.window, d.at, d.tick_ms))
        else {
            if let Some(d) = self.dnd.drag.as_mut() {
                d.tick_ms = now;
            }
            return;
        };
        #[expect(clippy::cast_possible_truncation, reason = "a frame lasts a few ms")]
        let dt = ((now - last).clamp(0.0, EDGE_STEP_MS) / 1000.0) as f32;
        let path = self.path(self.hit_test(window, at));
        let mut moving = false;
        let mut moved = false;
        for &id in &path {
            let Some(slot) = self.nodes.slot(NodeId(id)) else {
                continue;
            };
            if !self.is_scroll(slot) || self.disabled(slot) {
                continue;
            }
            let Some(rect) = self
                .layout
                .get()
                .and_then(Option::as_ref)
                .and_then(|l| l.rect(id))
            else {
                continue;
            };
            let Some((pos, max)) = self.scroll_now(id) else {
                continue;
            };
            let p = self.local(id, at);
            let size = [rect.width, rect.height];
            let axes = self.scroll_axes(slot);
            let mut speed = [0.0f32; 2];
            for i in 0..2 {
                if !axes[i] || !(0.0..=size[i]).contains(&p[i]) {
                    continue;
                }
                let band = EDGE.min(size[i] / 2.0);
                if p[i] < band {
                    speed[i] = -EDGE_SPEED * (1.0 - p[i] / band);
                } else if p[i] > size[i] - band {
                    speed[i] = EDGE_SPEED * (1.0 - (size[i] - p[i]) / band);
                }
            }
            // with right to left the horizontal position counts leftwards (spec 11)
            if self.scroll_rtl(slot) {
                speed[0] = -speed[0];
            }
            // at its end a scroll node lets an outer one move on
            let can = (0..2)
                .any(|i| (speed[i] > 0.0 && pos[i] < max[i]) || (speed[i] < 0.0 && pos[i] > 0.0));
            if can {
                let next = [0, 1].map(|i| (pos[i] + speed[i] * dt).clamp(0.0, max[i]));
                if next.map(f32::to_bits) != pos.map(f32::to_bits) {
                    self.scroll_to_now(slot, id, next);
                    moved = true;
                }
                moving = true;
                break;
            }
        }
        if let Some(d) = self.dnd.drag.as_mut() {
            d.tick_ms = now;
            d.scrolling = moving;
        }
        if moved {
            // the content moved under the pointer; the layout of this frame places it, the
            // hit test after it finds the target
            self.dnd.retarget = true;
        }
    }

    /// After a batch: the app may have disabled the target or changed its `drop_target` or
    /// `drop_effect`, or put another target under the pointer; a drag from another app looks
    /// for its target again after layout, so the other app hears what a drop does now.
    pub(super) fn dnd_after_batch(&mut self) {
        if self.dnd.drag.as_ref().is_some_and(|d| d.system) {
            self.dnd.retarget = true;
        }
    }

    /// After layout: the target under a pointer that rested while the content scrolled or
    /// the app changed the tree under a drag from another app.
    pub(super) fn dnd_after_layout(&mut self) {
        if !std::mem::take(&mut self.dnd.retarget) {
            return;
        }
        let Some((window, at)) = self
            .dnd
            .drag
            .as_ref()
            .filter(|d| d.started)
            .map(|d| (d.window, d.at))
        else {
            return;
        };
        let path = self.path(self.hit_test(window, at));
        self.dnd_retarget(at, &path);
        self.repaint.insert(window);
    }
}
