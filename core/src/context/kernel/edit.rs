//! The editing behavior of `input` nodes (spec 12.7, 08.5 stage 2): keys, text, mouse,
//! undo and redo, the clipboard, input kinds, `value` and the input events. The text itself
//! (caret, selection, shaping) is the text module's editor.

use std::cell::Cell;

use super::focus::key;
use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::{Event, Payload};
use crate::nodes::{IdMap, Slot};
use crate::parser::{Batch, DataRef, Record, utf8};
use crate::scene::InputDraw;
use crate::schema::enums::{
    composition_phase, event_mask, host_pointer_kind, input_kind, modifiers, platform, state_mask,
};
use crate::schema::{
    DefaultValue, NodeId, NodeType, PropertyId, PropertyInfo, StateMask, event_type, prop,
};
use crate::style::{Resolved, Value};
use crate::text::{Edit, Editors, Motion, Style};

/// Undo steps kept per input (spec 12.7: at least 100).
const UNDO_STEPS: usize = 100;

/// Typing pauses longer than this end an undo step (spec 12.7).
const TYPING_MS: f64 = 1000.0;

/// Clicks this close in time and place count as double and triple clicks.
const MULTI_CLICK_MS: f64 = 500.0;
const MULTI_CLICK_PX: f32 = 4.0;

/// The password mask (spec 12.7).
const BULLET: char = '\u{2022}';

/// The selection color of `selection_color system`: the one `SYSTEM_SETTINGS` reports.
pub(super) const SYSTEM_SELECTION: [f32; 4] = crate::context::platform_info::SELECTION;

/// How long the caret shows and hides (spec 17.1 system settings).
const CARET_BLINK_MS: f64 = crate::context::platform_info::CARET_BLINK_MS as f64;

/// Logical keys below this are characters; above are named keys (spec 04.5).
const NAMED_KEYS: u32 = 0x0011_0000;

/// One undo step: the content and selection before an edit.
#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    /// Shared, so a `STRICT` snapshot of the history copies no text.
    text: std::sync::Arc<str>,
    selection: (u32, u32),
}

/// What kind of edit happened, for merging undo steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Typing: merged with typing right before it.
    Typing,
    /// Anything else: always its own step.
    Discrete,
}

/// The state of one input beyond its text.
#[derive(Clone, Debug, Default)]
struct Input {
    /// The real content of a password input; the editor shows bullets.
    secret: Option<String>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// When typing last extended the current undo step, and where the caret was then.
    typing: Option<(f64, u32)>,
    /// The content changed by the user since the last report.
    changed: bool,
    /// The selection reported last.
    reported: Option<(u32, u32)>,
    /// Horizontal scroll of a single-line input, so the caret stays visible; the scene keeps
    /// it current while it draws.
    scroll_x: Cell<f32>,
    /// A primary press selects while the pointer moves.
    dragging: bool,
    /// The last press: time, position and click count.
    last_press: Option<(f64, [f32; 2], u32)>,
}

/// Input state of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct Inputs {
    map: IdMap<u32, Input>,
    /// When the caret last moved or the focus came: it shows for a blink interval from then.
    caret_since: f64,
    /// Inputs whose preedit the IME cleared in this frame; without a commit it was a cancel.
    cleared: Vec<u32>,
    /// Whether the caret was drawn shown in the last frame.
    caret_shown: bool,
    /// `SUBMIT` waiting for the frame's events.
    submits: Vec<u32>,
    /// Selections of selectable `text` nodes (spec 12.5).
    pub(super) texts: IdMap<u32, super::select::Selected>,
}

/// The click count of a press at `at` and `now` after the press `last`: double and triple
/// clicks need the same place and a short time; a fourth click starts over.
pub(super) fn click_count(last: &mut Option<(f64, [f32; 2], u32)>, now: f64, at: [f32; 2]) -> u32 {
    let count = match *last {
        Some((t, p, n))
            if now - t <= MULTI_CLICK_MS
                && (p[0] - at[0]).abs() <= MULTI_CLICK_PX
                && (p[1] - at[1]).abs() <= MULTI_CLICK_PX =>
        {
            n % 3 + 1
        }
        _ => 1,
    };
    *last = Some((now, at, count));
    count
}

/// Code points of `s`.
fn cps(s: &str) -> u32 {
    u32::try_from(s.chars().count()).unwrap_or(u32::MAX)
}

/// The byte index of code point `cp`.
fn byte_of(s: &str, cp: u32) -> usize {
    s.char_indices()
        .nth(cp as usize)
        .map_or(s.len(), |(i, _)| i)
}

impl Kernel {
    fn is_input(&self, slot: Slot) -> bool {
        self.nodes.node_type(slot) == Some(NodeType::Input)
    }

    /// The focused node of `window`, if that window is active.
    pub(super) fn focused_in(&self, window: u32) -> Option<u32> {
        self.focused_now()
            .filter(|(w, _, _)| *w == window)
            .map(|(_, n, _)| n)
    }

    /// Style, line mode and width the editor of an input works with.
    fn input_params(&self, slot: Slot) -> (Style, bool, f32) {
        let id = self.nodes.id(slot).0;
        let width = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.content(id))
            .map_or(f32::INFINITY, |c| c.width);
        self.input_params_at(slot, width)
    }

    fn input_params_at(&self, slot: Slot, width: f32) -> (Style, bool, f32) {
        let style = self.text_style(slot);
        let multiline = self.words(slot, prop::INPUT_KIND)[0] == input_kind::MULTILINE;
        (style, multiline, width)
    }

    /// The window of an input draws again (caret, selection or text moved).
    fn input_paint(&mut self, slot: Slot) {
        // the caret shows again after every change
        self.inputs.caret_since = self.now_ms();
        self.inputs.caret_shown = true;
        self.layout_paint(slot);
    }

    /// Whether the blinking caret is in its shown half at `now`.
    fn caret_visible(&self, now: f64) -> bool {
        if CARET_BLINK_MS <= 0.0 {
            return true;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a count of blink intervals, non-negative"
        )]
        let half = ((now - self.inputs.caret_since).max(0.0) / CARET_BLINK_MS) as u64;
        half.is_multiple_of(2)
    }

    /// The focused input of the active window, if any.
    fn focused_input(&self) -> Option<u32> {
        let (_, node, _) = self.focused_now()?;
        let slot = self.nodes.slot(NodeId(node))?;
        self.is_input(slot).then_some(node)
    }

    /// Whether a focused input's caret blinks.
    pub fn caret_blinking(&self) -> bool {
        CARET_BLINK_MS > 0.0 && self.focused_input().is_some()
    }

    /// How many ms until the kernel needs a frame for a timer of its own: the caret's next
    /// toggle or a tooltip's delay (spec 16.5).
    pub fn wake_in(&self) -> Option<f64> {
        [
            self.caret_wake_in(),
            self.tooltip_wake_in(),
            // spec 27.4: the Inspector's throttled refresh
            self.inspector_wake_in(),
        ]
        .into_iter()
        .flatten()
        .reduce(f64::min)
    }

    /// How many ms until the blinking caret shows or hides next.
    pub fn caret_wake_in(&self) -> Option<f64> {
        if !self.caret_blinking() {
            return None;
        }
        let since = (self.now_ms() - self.inputs.caret_since).max(0.0);
        Some(CARET_BLINK_MS - since % CARET_BLINK_MS)
    }

    /// The caret of an input that just got focus shows at once.
    fn caret_restart(&mut self) {
        self.inputs.caret_since = self.now_ms();
        self.inputs.caret_shown = true;
    }

    /// The caret blinks: the focused input draws again when it shows or hides.
    pub(super) fn tick_caret(&mut self) {
        let Some(node) = self.focused_input() else {
            return;
        };
        let shown = self.caret_visible(self.now_ms());
        if shown != self.inputs.caret_shown {
            self.inputs.caret_shown = shown;
            if let Some(slot) = self.nodes.slot(NodeId(node)) {
                self.layout_paint(slot);
            }
        }
    }

    /// Whether an input shows IME preedit text.
    pub(super) fn input_composing(&self, node: u32) -> bool {
        self.text
            .get()
            .is_some_and(|t| t.borrow().edit_composing(node))
    }

    /// IME preedit text for the focused input `node` (spec 12.7, 08.5 stage 1): shown at the
    /// caret, underlined, with `COMPOSITION` start or update; empty text cancels.
    pub(super) fn ime_preedit(
        &mut self,
        node: Option<u32>,
        text: &str,
        cursor: Option<(u32, u32)>,
    ) {
        let Some(slot) = node.and_then(|n| self.nodes.slot(NodeId(n))) else {
            return;
        };
        if !self.is_input(slot) || self.words(slot, prop::READ_ONLY)[0] != 0 {
            return;
        }
        let id = self.nodes.id(slot).0;
        if text.is_empty() {
            self.ime_cancel(id);
            return;
        }
        self.input_ready(slot);
        let started = !self.input_composing(id);
        // the selection a composition starts on goes as an edit of its own (undo, value)
        if started && self.content(id).is_some_and(|(_, (a, f))| a != f) {
            self.input_apply(slot, Edit::DeleteSelection, Kind::Typing, "");
        }
        let shown = if self.password(slot) {
            BULLET.to_string().repeat(text.chars().count())
        } else {
            text.to_owned()
        };
        let (style, multiline, width) = self.input_params(slot);
        if let Some(t) = self.text.get() {
            t.borrow_mut()
                .edit(id, &style, multiline, width, Edit::Compose(&shown, cursor));
        }
        self.input_paint(slot);
        // a full input takes no preedit
        if !self.input_composing(id) {
            return;
        }
        let phase = if started {
            composition_phase::START
        } else {
            composition_phase::UPDATE
        };
        self.composition_event(id, phase, text);
    }

    /// The IME took its preedit text away; a commit may follow in this frame, otherwise the
    /// composition was cancelled (reported at the end of the frame).
    pub(super) fn ime_cleared(&mut self, node: Option<u32>) {
        let Some(slot) = node.and_then(|n| self.nodes.slot(NodeId(n))) else {
            return;
        };
        let id = self.nodes.id(slot).0;
        if self.input_composing(id) {
            self.clear_compose(slot);
            self.inputs.cleared.push(id);
        }
    }

    /// The IME committed `text`: the preedit goes, the text is typed (spec 12.7).
    pub(super) fn ime_commit(&mut self, node: Option<u32>, text: &str) {
        let Some(slot) = node.and_then(|n| self.nodes.slot(NodeId(n))) else {
            return;
        };
        if !self.is_input(slot) {
            return;
        }
        let id = self.nodes.id(slot).0;
        let cleared = self.inputs.cleared.iter().position(|&n| n == id);
        if let Some(i) = cleared {
            self.inputs.cleared.remove(i);
        }
        let was = self.input_composing(id) || cleared.is_some();
        self.clear_compose(slot);
        self.input_insert(slot, text, Kind::Typing, false);
        if was {
            self.composition_event(id, composition_phase::COMMIT, text);
        }
    }

    /// The composition ends without text (blur, the IME closed, the app changed the input).
    pub(super) fn ime_cancel(&mut self, id: u32) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        if !self.input_composing(id) {
            return;
        }
        self.clear_compose(slot);
        self.composition_event(id, composition_phase::CANCEL, "");
    }

    fn clear_compose(&mut self, slot: Slot) {
        let id = self.nodes.id(slot).0;
        if !self.input_composing(id) {
            return;
        }
        let (style, multiline, width) = self.input_params(slot);
        if let Some(t) = self.text.get() {
            t.borrow_mut()
                .edit(id, &style, multiline, width, Edit::ClearCompose);
        }
        self.input_paint(slot);
    }

    fn composition_event(&mut self, node: u32, phase: u32, text: &str) {
        let mut e = Event::new(event_type::COMPOSITION);
        e.sub = u16::try_from(phase).unwrap_or(0);
        e.node = node;
        e.node_bound = true;
        e.data = Some(Payload::plain(text.as_bytes()));
        self.events.push(e);
    }

    /// `HOST_IME` (spec 06.11, 19.2): the host forwards the IME state of its window.
    pub(super) fn host_ime(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if self.nodes.node_type(slot) != Some(NodeType::Window) {
            return Err(diag(
                D::WrongNodeType,
                r.node,
                format!("node {}: HOST_IME needs a window", r.node),
            ));
        }
        // spec 04.4 ImeState: DataRef preedit, cursor start and end in code points
        let state = batch
            .data(r.data_ref())
            .map_err(|e| super::data_diag(e, r.node, "HOST_IME state"))?;
        let word = |at: usize| {
            state
                .get(at..at + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let (Some(offset), Some(length), Some(start), Some(end)) =
            (word(0), word(4), word(8), word(12))
        else {
            return Err(diag(
                D::DataOutOfRange,
                r.node,
                format!("node {}: HOST_IME needs 16 bytes of ImeState", r.node),
            ));
        };
        let bytes = batch
            .data(DataRef { offset, length })
            .map_err(|e| super::data_diag(e, r.node, "HOST_IME preedit"))?;
        let text = utf8(bytes).map_err(|e| super::data_diag(e, r.node, "HOST_IME preedit"))?;
        // text and IME input come to the active window
        self.activated_by_input(r.node);
        let focused = self.focused_in(r.node);
        match r.a {
            composition_phase::START | composition_phase::UPDATE => {
                self.ime_preedit(focused, text, Some((start, end)));
            }
            composition_phase::COMMIT => self.ime_commit(focused, text),
            composition_phase::CANCEL => {
                if let Some(node) = focused {
                    self.ime_cancel(node);
                }
            }
            other => {
                return Err(diag(
                    D::InvalidValue,
                    r.node,
                    format!("node {}: unknown CompositionPhase {other}", r.node),
                ));
            }
        }
        Ok(())
    }

    /// Whether node `id` is a password input.
    pub(super) fn is_password(&self, id: u32) -> bool {
        self.nodes
            .slot(NodeId(id))
            .is_some_and(|s| self.is_input(s) && self.password(s))
    }

    fn password(&self, slot: Slot) -> bool {
        self.words(slot, prop::INPUT_KIND)[0] == input_kind::PASSWORD
    }

    /// The content the app sees: the real text of a password input.
    pub(super) fn input_text(&self, id: u32) -> String {
        if let Some(secret) = self.inputs.map.get(&id).and_then(|i| i.secret.clone()) {
            return secret;
        }
        self.text
            .get()
            .and_then(|t| t.borrow().edit_content(id))
            .map(|(t, _)| t)
            .unwrap_or_default()
    }

    /// The editor of an input, filled from `value` the first time.
    fn input_ready(&mut self, slot: Slot) {
        let id = self.nodes.id(slot).0;
        // from now on its selection is reported (spec 12.7)
        self.inputs.map.entry(id).or_default();
        // a password input drawn before its first edit has bullets but no real text yet
        let known = self.content(id).is_some()
            && (!self.password(slot)
                || self.inputs.map.get(&id).is_some_and(|i| i.secret.is_some()));
        if known {
            return;
        }
        let value = self.value_text(slot);
        self.input_show(slot, &value);
    }

    fn value_text(&self, slot: Slot) -> String {
        match self
            .store
            .own(slot, PropertyId(prop::VALUE), StateMask::BASE)
        {
            Some(Value::Data(d)) => utf8(d).unwrap_or_default().to_owned(),
            _ => String::new(),
        }
    }

    /// Puts `text` into the editor (bullets for a password) without an undo step.
    fn input_show(&mut self, slot: Slot, text: &str) {
        let id = self.nodes.id(slot).0;
        let (style, multiline, width) = self.input_params(slot);
        let shown = if self.password(slot) {
            self.inputs.map.entry(id).or_default().secret = Some(text.to_owned());
            BULLET.to_string().repeat(text.chars().count())
        } else {
            text.to_owned()
        };
        if let Some(t) = self.text.get() {
            t.borrow_mut()
                .edit_set_text(id, &style, multiline, width, &shown);
        }
    }

    pub(super) fn content(&self, id: u32) -> Option<(String, (u32, u32))> {
        self.text.get().and_then(|t| t.borrow().edit_content(id))
    }

    /// Applies an edit and records it: undo step, password mirror, `TEXT_CHANGED`. `real` is
    /// the real text of an insertion into a password input, whose editor gets bullets.
    fn input_apply(&mut self, slot: Slot, op: Edit<'_>, kind: Kind, real: &str) {
        self.input_ready(slot);
        let id = self.nodes.id(slot).0;
        let Some((before, sel_before)) = self.content(id) else {
            return;
        };
        let secret_before = self.input_text(id);
        let (style, multiline, width) = self.input_params(slot);
        if let Some(t) = self.text.get() {
            t.borrow_mut().edit(id, &style, multiline, width, op);
        }
        self.input_paint(slot);
        let Some((after, sel_after)) = self.content(id) else {
            return;
        };
        let changed = if self.password(slot) {
            // bullets look alike: what changed follows from the edit itself, and the real
            // text follows the editor (one bullet per code point)
            let (lo, hi) = (
                sel_before.0.min(sel_before.1),
                sel_before.0.max(sel_before.1),
            );
            let (len_before, len_after) = (cps(&before), cps(&after));
            let (start, removed, inserted) = if let Edit::Insert(_) = op {
                // the selection was replaced by what the editor took of the insertion
                let kept = len_before.saturating_sub(hi - lo);
                (lo, hi - lo, len_after.saturating_sub(kept))
            } else {
                // a deletion leaves the caret where the removed range started
                (sel_after.1, len_before.saturating_sub(len_after), 0)
            };
            if removed == 0 && inserted == 0 {
                false
            } else {
                let mut next = secret_before.clone();
                let (x, y) = (byte_of(&next, start), byte_of(&next, start + removed));
                let add: String = real.chars().take(inserted as usize).collect();
                next.replace_range(x..y, &add);
                self.inputs.map.entry(id).or_default().secret = Some(next);
                true
            }
        } else {
            after != before
        };
        if !changed {
            return;
        }
        let now = self.now_ms();
        let state = self.inputs.map.entry(id).or_default();
        let merge = kind == Kind::Typing
            && state
                .typing
                .is_some_and(|(at, caret)| now - at <= TYPING_MS && caret == sel_before.1);
        if !merge {
            state.undo.push(Snapshot {
                text: secret_before.into(),
                selection: sel_before,
            });
            if state.undo.len() > UNDO_STEPS {
                state.undo.remove(0);
            }
        }
        state.redo.clear();
        state.typing = (kind == Kind::Typing).then_some((now, sel_after.1));
        state.changed = true;
        self.input_stored(slot);
    }

    /// Keeps the `value` property equal to the content, so the app setting the same value
    /// again changes nothing (spec 12.7).
    fn input_stored(&mut self, slot: Slot) {
        let id = self.nodes.id(slot).0;
        let text = self.input_text(id);
        self.store.set(
            slot,
            PropertyId(prop::VALUE),
            StateMask::BASE,
            Value::Data(text.as_bytes().into()),
        );
        self.layout_touch(slot, Some(prop::VALUE));
    }

    /// Text the user typed or pasted, filtered by kind and `max_length`; text of the app
    /// (`INPUT_REPLACE`) keeps everything but line breaks in single-line inputs.
    fn input_insert(&mut self, slot: Slot, text: &str, kind: Kind, from_app: bool) {
        if !from_app && self.words(slot, prop::READ_ONLY)[0] != 0 {
            return;
        }
        let input_kind = self.words(slot, prop::INPUT_KIND)[0];
        let filtered: String = match input_kind {
            input_kind::MULTILINE => text.to_owned(),
            // digits, sign, decimal separator and exponent
            input_kind::NUMBER if !from_app => text
                .chars()
                .filter(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | ',' | 'e' | 'E'))
                .collect(),
            // spec 12.7: line breaks become spaces in single-line inputs
            _ => text
                .chars()
                .map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c })
                .collect(),
        };
        let id = self.nodes.id(slot).0;
        self.input_ready(slot);
        let max = self.words(slot, prop::MAX_LENGTH)[0];
        let filtered = if max > 0 && !from_app {
            let (len, (a, f)) = self.content(id).map_or((0, (0, 0)), |(t, s)| (cps(&t), s));
            let selected = a.max(f) - a.min(f);
            let room = max.saturating_sub(len.saturating_sub(selected));
            filtered.chars().take(room as usize).collect()
        } else {
            filtered
        };
        if filtered.is_empty() {
            return;
        }
        if self.password(slot) {
            let shown = BULLET.to_string().repeat(filtered.chars().count());
            self.input_apply(slot, Edit::Insert(&shown), kind, &filtered);
        } else {
            self.input_apply(slot, Edit::Insert(&filtered), kind, "");
        }
    }

    /// Stage 2 of spec 08.5: editing keys of the focused input; true when consumed.
    pub(super) fn input_key(&mut self, node: u32, logical: u32, mods: u32) -> bool {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return false;
        };
        if !self.is_input(slot) {
            return false;
        }
        self.input_ready(slot);
        let apple = matches!(self.info.platform, platform::MACOS | platform::IOS);
        let primary = if apple {
            modifiers::META
        } else {
            modifiers::CTRL
        };
        let word = if apple {
            modifiers::ALT
        } else {
            modifiers::CTRL
        };
        let shift = mods & modifiers::SHIFT != 0;
        let has = |m: u32| mods & m != 0;
        let read_only = self.words(slot, prop::READ_ONLY)[0] != 0;
        let op = self.key_motion(logical, mods).map(|m| Edit::Move(m, shift));
        if let Some(op) = op {
            self.input_apply(slot, op, Kind::Discrete, "");
            self.input_moved(node);
            return true;
        }
        let letter = |c: char| logical == u32::from(c);
        match logical {
            key::BACKSPACE | key::DELETE if read_only => true,
            key::BACKSPACE => {
                // a password input hides its word boundaries: the whole line start goes
                let op = match (has(word), self.password(slot)) {
                    (true, true) => Edit::DeleteToLineStart,
                    (true, false) => Edit::BackspaceWord,
                    _ => Edit::Backspace,
                };
                self.input_apply(slot, op, Kind::Discrete, "");
                true
            }
            key::DELETE => {
                let op = match (has(word), self.password(slot)) {
                    (true, true) => Edit::DeleteToLineEnd,
                    (true, false) => Edit::DeleteWord,
                    _ => Edit::Delete,
                };
                self.input_apply(slot, op, Kind::Discrete, "");
                true
            }
            key::ENTER => self.input_enter(slot, node, has(primary)),
            _ if has(primary) && letter('a') => {
                self.input_apply(slot, Edit::SelectAll, Kind::Discrete, "");
                true
            }
            _ if has(primary) && (letter('c') || letter('x')) => {
                // spec 12.7: a password input does not give its content away
                if !self.password(slot) {
                    let selected = self.input_selected(node);
                    if !selected.is_empty() {
                        self.clipboard_put_text(&selected);
                        if letter('x') && !read_only {
                            self.input_apply(slot, Edit::Backspace, Kind::Discrete, "");
                        }
                    }
                }
                true
            }
            _ if has(primary) && letter('v') => {
                if let Some(text) = self.clipboard_text() {
                    self.input_insert(slot, &text, Kind::Discrete, false);
                }
                true
            }
            _ if has(primary) && letter('z') && !shift => {
                if !read_only {
                    self.input_undo(slot, true);
                }
                true
            }
            _ if has(primary) && (letter('y') || (letter('z') && shift)) => {
                if !read_only {
                    self.input_undo(slot, false);
                }
                true
            }
            // a character key types: its text arrives as committed text (`HOST_TEXT`, the
            // platform's text input), so the key itself goes no further; AltGr is Ctrl+Alt
            // outside Apple platforms
            // the named Space types a space as well
            k if (k < NAMED_KEYS || k == key::SPACE_NAMED)
                && ((!has(modifiers::CTRL) && !has(modifiers::META))
                    || (!apple && has(modifiers::CTRL) && has(modifiers::ALT))) =>
            {
                true
            }
            _ => false,
        }
    }

    /// The caret motion of a key with the usual platform modifiers (spec 12.7), if any.
    pub(super) fn key_motion(&self, logical: u32, mods: u32) -> Option<Motion> {
        let apple = matches!(self.info.platform, platform::MACOS | platform::IOS);
        let word = if apple {
            modifiers::ALT
        } else {
            modifiers::CTRL
        };
        let has = |m: u32| mods & m != 0;
        Some(match logical {
            key::LEFT if apple && has(modifiers::META) => Motion::LineStart,
            key::RIGHT if apple && has(modifiers::META) => Motion::LineEnd,
            key::UP if apple && has(modifiers::META) => Motion::TextStart,
            key::DOWN if apple && has(modifiers::META) => Motion::TextEnd,
            key::LEFT if has(word) => Motion::WordLeft,
            key::RIGHT if has(word) => Motion::WordRight,
            key::LEFT => Motion::Left,
            key::RIGHT => Motion::Right,
            key::UP => Motion::Up,
            key::DOWN => Motion::Down,
            key::HOME if has(modifiers::CTRL) => Motion::TextStart,
            key::END if has(modifiers::CTRL) => Motion::TextEnd,
            key::HOME => Motion::LineStart,
            key::END => Motion::LineEnd,
            _ => return None,
        })
    }

    fn input_enter(&mut self, slot: Slot, node: u32, primary: bool) -> bool {
        let multiline = self.words(slot, prop::INPUT_KIND)[0] == input_kind::MULTILINE;
        let submit = self.words(slot, prop::SUBMIT_ON_ENTER)[0] != 0;
        if multiline && !primary {
            self.input_insert(slot, "\n", Kind::Discrete, false);
            return true;
        }
        if submit {
            self.inputs.submits.push(node);
            return true;
        }
        multiline
    }

    /// The selected text of an input.
    fn input_selected(&self, id: u32) -> String {
        let Some((_, (a, f))) = self.content(id) else {
            return String::new();
        };
        let text = self.input_text(id);
        let (lo, hi) = (a.min(f), a.max(f));
        text.chars()
            .skip(lo as usize)
            .take((hi - lo) as usize)
            .collect()
    }

    /// The standard context menu of an input (spec 12.7): which of Undo, Cut, Copy, Paste,
    /// Delete and Select All are enabled now.
    pub(super) fn input_menu_state(&mut self, node: u32) -> Option<[bool; 6]> {
        let slot = self.nodes.slot(NodeId(node))?;
        if !self.is_input(slot) {
            return None;
        }
        let read_only = self.words(slot, prop::READ_ONLY)[0] != 0;
        let selected = !self.input_selected(node).is_empty()
            || self.content(node).is_some_and(|(_, (a, f))| a != f);
        let secret = self.password(slot);
        let undo = self
            .inputs
            .map
            .get(&node)
            .is_some_and(|i| !i.undo.is_empty());
        let paste = !read_only && self.clipboard_text().is_some_and(|t| !t.is_empty());
        let filled = !self.input_text(node).is_empty();
        Some([
            undo && !read_only,
            selected && !read_only && !secret,
            selected && !secret,
            paste,
            selected && !read_only,
            filled,
        ])
    }

    /// An entry of the standard context menu (`MenuSystemRole`) acts on the input.
    pub(super) fn input_menu_action(&mut self, node: u32, role: u32) {
        use crate::schema::enums::menu_system_role as r;
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return;
        };
        if !self.is_input(slot) {
            return;
        }
        self.input_ready(slot);
        let read_only = self.words(slot, prop::READ_ONLY)[0] != 0;
        match role {
            r::UNDO if !read_only => self.input_undo(slot, true),
            r::CUT | r::COPY if !self.password(slot) => {
                let selected = self.input_selected(node);
                if !selected.is_empty() {
                    self.clipboard_put_text(&selected);
                    if role == r::CUT && !read_only {
                        self.input_apply(slot, Edit::Backspace, Kind::Discrete, "");
                    }
                }
            }
            r::PASTE if !read_only => {
                if let Some(text) = self.clipboard_text() {
                    self.input_insert(slot, &text, Kind::Discrete, false);
                }
            }
            r::DELETE if !read_only => self.input_apply(slot, Edit::Delete, Kind::Discrete, ""),
            r::SELECT_ALL => self.input_apply(slot, Edit::SelectAll, Kind::Discrete, ""),
            _ => {}
        }
    }

    /// Undo (`true`) or redo: restores a snapshot and keeps the other way.
    fn input_undo(&mut self, slot: Slot, undo: bool) {
        let id = self.nodes.id(slot).0;
        let current = Snapshot {
            text: self.input_text(id).into(),
            selection: self.content(id).map_or((0, 0), |(_, s)| s),
        };
        let state = self.inputs.map.entry(id).or_default();
        let (from, to) = if undo {
            (&mut state.undo, &mut state.redo)
        } else {
            (&mut state.redo, &mut state.undo)
        };
        let Some(snap) = from.pop() else {
            return;
        };
        to.push(current);
        state.typing = None;
        state.changed = true;
        self.input_show(slot, &snap.text);
        let (style, multiline, width) = self.input_params(slot);
        if let Some(t) = self.text.get() {
            let (a, f) = snap.selection;
            t.borrow_mut()
                .edit(id, &style, multiline, width, Edit::Select(a, f));
        }
        self.input_stored(slot);
    }

    /// A caret jump ends the current typing step (spec 12.7).
    fn input_moved(&mut self, id: u32) {
        if let Some(state) = self.inputs.map.get_mut(&id) {
            state.typing = None;
        }
    }

    /// Committed text for the focused node of `window` (`HOST_TEXT`, native text input).
    pub(super) fn text_input(&mut self, focused: Option<u32>, text: &str) {
        if self.menu_swallows(text) {
            return;
        }
        let Some(node) = focused else {
            return;
        };
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return;
        };
        if self.is_grid(node) {
            // spec 21.5: type-ahead over the loaded rows; the app may search the others
            self.grid_text(node, text);
        }
        if self.is_input(slot) {
            self.input_insert(slot, text, Kind::Typing, false);
        } else if self.words(slot, prop::EVENTS)[0] & event_mask::TEXT_INPUT != 0 {
            // spec 08: committed text for custom editors
            let mut e = Event::new(event_type::TEXT_INPUT);
            e.node = node;
            e.node_bound = true;
            e.data = Some(Payload::plain(text.as_bytes()));
            self.events.push(e);
        }
    }

    /// `HOST_TEXT` (spec 06.11, 27.1).
    pub(super) fn host_text(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if self.nodes.node_type(slot) != Some(NodeType::Window) {
            return Err(diag(
                D::WrongNodeType,
                r.node,
                format!("node {}: HOST_TEXT needs a window", r.node),
            ));
        }
        let bytes = batch
            .data(r.data_ref())
            .map_err(|e| super::data_diag(e, r.node, "HOST_TEXT text"))?;
        let text = utf8(bytes).map_err(|e| super::data_diag(e, r.node, "HOST_TEXT text"))?;
        // text and IME input come to the active window
        self.activated_by_input(r.node);
        let focused = self.focused_in(r.node);
        self.text_input(focused, text);
        Ok(())
    }

    /// A press or drag on an input: caret, word or line selection, extension (spec 12.7).
    pub(super) fn input_pointer(&mut self, node: u32, at: [f32; 2], kind: u32, shift: bool) {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return;
        };
        if matches!(kind, host_pointer_kind::UP | host_pointer_kind::CANCEL)
            && let Some(s) = self.inputs.map.get_mut(&node)
        {
            s.dragging = false;
        }
        if !self.is_input(slot) || self.disabled(slot) {
            return;
        }
        let Some(content) = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.content(node))
        else {
            return;
        };
        self.input_ready(slot);
        let scroll_x = self.inputs.map.get(&node).map_or(0.0, |s| s.scroll_x.get());
        let rect = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.rect(node))
            .unwrap_or_default();
        // `at` is local to the border box; the editor counts from the content box
        let point = [
            at[0] - (content.x - rect.x) + scroll_x,
            at[1] - (content.y - rect.y),
        ];
        let now = self.now_ms();
        match kind {
            host_pointer_kind::DOWN => {
                let state = self.inputs.map.entry(node).or_default();
                let count = click_count(&mut state.last_press, now, at);
                state.dragging = true;
                let op = match count {
                    2 => Edit::WordAt(point),
                    3 => Edit::LineAt(point),
                    _ if shift => Edit::ExtendTo(point),
                    _ => Edit::Place(point),
                };
                self.input_apply(slot, op, Kind::Discrete, "");
                self.input_moved(node);
            }
            host_pointer_kind::MOVE => {
                if self.inputs.map.get(&node).is_some_and(|s| s.dragging) {
                    self.input_apply(slot, Edit::ExtendTo(point), Kind::Discrete, "");
                }
            }
            host_pointer_kind::UP | host_pointer_kind::CANCEL => {
                if let Some(s) = self.inputs.map.get_mut(&node) {
                    s.dragging = false;
                }
            }
            _ => {}
        }
    }

    /// Ends a mouse selection of every input when the pointer moves or is released; the
    /// pressed input follows the pointer even outside its box.
    pub(super) fn input_drag(&mut self, window: u32, position: [f32; 2], kind: u32) {
        let dragging: Vec<u32> = self
            .inputs
            .map
            .iter()
            .filter(|(_, s)| s.dragging)
            .map(|(id, _)| *id)
            .collect();
        for node in dragging {
            let in_window = self
                .nodes
                .slot(NodeId(node))
                .is_some_and(|s| self.window_of_slot(s) == Some(window));
            if in_window {
                let at = self.local(node, position);
                self.input_pointer(node, at, kind, false);
            } else if let Some(s) = self.inputs.map.get_mut(&node) {
                s.dragging = false;
            }
        }
        // a selection of static text follows the same pointer (spec 12.5)
        self.select_drag(window, position, kind);
    }

    /// Focus by keyboard selects everything with `select_on_focus` (spec 07, Input group).
    pub(super) fn input_focused(&mut self, node: u32, keyboard: bool) {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return;
        };
        if self.is_input(slot) {
            self.caret_restart();
        }
        if keyboard && self.is_input(slot) && self.words(slot, prop::SELECT_ON_FOCUS)[0] != 0 {
            self.input_apply(slot, Edit::SelectAll, Kind::Discrete, "");
        }
    }

    /// `input_kind` changed: a password input masks its text, another shows it again.
    pub(super) fn input_kind_set(&mut self, slot: Slot) {
        let id = self.nodes.id(slot).0;
        if !self.is_input(slot) || self.content(id).is_none() {
            return;
        }
        let real = self.input_text(id);
        if let Some(state) = self.inputs.map.get_mut(&id) {
            state.secret = None;
        }
        self.input_show(slot, &real);
        self.input_paint(slot);
    }

    /// The app set `value` (spec 12.7): no event, no undo step, the redo history goes.
    pub(super) fn input_value_set(&mut self, slot: Slot) {
        if !self.is_input(slot) {
            return;
        }
        let id = self.nodes.id(slot).0;
        // the app's change ends a composition
        self.ime_cancel(id);
        let value = self.value_text(slot);
        let known = self.content(id).is_some();
        if known && self.input_text(id) == value {
            return;
        }
        self.input_show(slot, &value);
        self.input_paint(slot);
        if let Some(state) = self.inputs.map.get_mut(&id) {
            state.redo.clear();
            state.typing = None;
        }
    }

    /// `INPUT_SET_SELECTION` (spec 06): clamped to the text length.
    pub(super) fn input_set_selection(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.input_slot(r)?;
        self.ime_cancel(r.node);
        self.input_ready(slot);
        let (style, multiline, width) = self.input_params(slot);
        if let Some(t) = self.text.get() {
            t.borrow_mut()
                .edit(r.node, &style, multiline, width, Edit::Select(r.a, r.b));
        }
        self.input_moved(r.node);
        self.input_paint(slot);
        Ok(())
    }

    /// The agent endpoint's `node.set_text` (spec 18.7): the whole content replaced like
    /// user input, so `read_only`, the number filter and `max_length` apply and `TEXT_CHANGED`
    /// follows. `false` for a node that is no input.
    pub(super) fn agent_replace_text(&mut self, node: u32, text: &str) -> bool {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return false;
        };
        if !self.is_input(slot) {
            return false;
        }
        self.ime_cancel(node);
        self.input_ready(slot);
        let (style, multiline, width) = self.input_params(slot);
        if let Some(t) = self.text.get() {
            t.borrow_mut()
                .edit(node, &style, multiline, width, Edit::Select(0, u32::MAX));
        }
        if text.is_empty() {
            self.input_apply(slot, Edit::DeleteSelection, Kind::Discrete, "");
        } else {
            self.input_insert(slot, text, Kind::Discrete, false);
        }
        true
    }

    /// `INPUT_REPLACE` (spec 06): an undoable edit with `TEXT_CHANGED`.
    pub(super) fn input_replace(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let slot = self.input_slot(r)?;
        self.ime_cancel(r.node);
        let bytes = batch
            .data(DataRef {
                offset: r.v_u32(0),
                length: r.v_u32(1),
            })
            .map_err(|e| super::data_diag(e, r.node, "INPUT_REPLACE text"))?;
        let text = utf8(bytes).map_err(|e| super::data_diag(e, r.node, "INPUT_REPLACE text"))?;
        self.input_ready(slot);
        let (style, multiline, width) = self.input_params(slot);
        if let Some(t) = self.text.get() {
            t.borrow_mut()
                .edit(r.node, &style, multiline, width, Edit::Select(r.a, r.b));
        }
        // an edit of the app: read_only, the number filter and max_length are for the user
        let text = text.to_owned();
        if text.is_empty() {
            self.input_apply(slot, Edit::DeleteSelection, Kind::Discrete, "");
        } else {
            self.input_insert(slot, &text, Kind::Discrete, true);
        }
        Ok(())
    }

    fn input_slot(&self, r: Record) -> Result<Slot, Diagnostic> {
        let slot = self.slot(r.node)?;
        if self.is_input(slot) {
            Ok(slot)
        } else {
            Err(diag(
                D::WrongNodeType,
                r.node,
                format!("node {}: needs an input node", r.node),
            ))
        }
    }

    /// `TEXT_CHANGED`, `SELECTION_CHANGED` and `SUBMIT` of this frame, at most once per
    /// input (spec 12.7); also keeps the caret of single-line inputs in view.
    pub(super) fn input_events(&mut self) {
        self.input_changes();
        // selectable text reports its selection the same way (spec 12.5)
        self.select_events();
        // after the content it submits (spec 12.7)
        for node in std::mem::take(&mut self.inputs.submits) {
            let mut e = Event::new(event_type::SUBMIT);
            e.node = node;
            e.node_bound = true;
            self.events.push(e);
        }
    }

    fn input_changes(&mut self) {
        // a preedit the IME took away without a commit was a cancel
        for id in std::mem::take(&mut self.inputs.cleared) {
            if self.nodes.slot(NodeId(id)).is_some() {
                self.composition_event(id, composition_phase::CANCEL, "");
            }
        }
        if self.inputs.map.is_empty() {
            return;
        }
        let mut ids: Vec<u32> = self.inputs.map.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            if self.nodes.slot(NodeId(id)).is_none() {
                self.inputs.map.remove(&id);
                continue;
            }
            let changed = self
                .inputs
                .map
                .get_mut(&id)
                .is_some_and(|s| std::mem::take(&mut s.changed));
            if changed {
                let mut e = Event::new(event_type::TEXT_CHANGED);
                e.node = id;
                e.node_bound = true;
                let text = self.input_text(id);
                e.data = Some(Payload::plain(text.as_bytes()));
                self.events.push(e);
                // the input of a `text_field` template drives its parameter (spec 21.3)
                self.text_field_typed(id, &text);
            }
            // positions inside preedit text are no selection of the content
            if self.input_composing(id) {
                continue;
            }
            let Some((a, f)) = self.text.get().and_then(|t| t.borrow().edit_selection(id)) else {
                continue;
            };
            let sel = (a.min(f), a.max(f));
            let state = self.inputs.map.entry(id).or_default();
            if state.reported != Some(sel) {
                let first = state.reported.is_none();
                state.reported = Some(sel);
                // the initial caret at 0 is no change
                if !(first && sel == (0, 0)) {
                    let mut e = Event::new(event_type::SELECTION_CHANGED);
                    e.node = id;
                    e.node_bound = true;
                    e.a = sel.0;
                    e.b = sel.1;
                    self.events.push(e);
                }
            }
        }
    }

    /// An input never edited yet shows its `value` (bullets for a password); nothing else
    /// changes, unlike `input_ready`.
    fn input_shown(&self, slot: Slot, style: &Style, multiline: bool, width: f32) {
        let id = self.nodes.id(slot).0;
        let Some(engine) = self.text.get() else {
            return;
        };
        if self.content(id).is_some() {
            return;
        }
        let value = self.value_text(slot);
        let shown = if self.password(slot) {
            BULLET.to_string().repeat(value.chars().count())
        } else {
            value
        };
        engine
            .borrow_mut()
            .edit_set_text(id, style, multiline, width, &shown);
    }

    /// `text_hit_test` and `text_caret_rect` on an input (spec 09.3): `local` is relative to
    /// the border box, `index` a code point; the answer as the query's `v`.
    pub(super) fn input_text_query(
        &self,
        id: u32,
        local: [f32; 2],
        index: Option<u32>,
    ) -> Option<[u32; 4]> {
        let slot = self.nodes.slot(NodeId(id))?;
        if !self.is_input(slot) {
            return None;
        }
        let layout = self.layout.get().and_then(Option::as_ref)?;
        let (content, rect) = (layout.content(id)?, layout.rect(id)?);
        let (style, multiline, width) = self.input_params_at(slot, content.width);
        self.input_shown(slot, &style, multiline, width);
        // the text starts at the content box and is scrolled sideways in one line
        let scroll_x = self.inputs.map.get(&id).map_or(0.0, |s| s.scroll_x.get());
        let shift = [content.x - rect.x - scroll_x, content.y - rect.y];
        let mut engine = self.text.get()?.borrow_mut();
        Some(match index {
            None => {
                let point = [local[0] - shift[0], local[1] - shift[1]];
                let (at, side) = engine.edit_hit(id, &style, multiline, width, point)?;
                [at, side, 0, 0]
            }
            Some(index) => {
                let mut r = engine.edit_caret_rect(id, &style, multiline, width, index)?;
                r[0] += shift[0];
                r[1] += shift[1];
                r.map(f32::to_bits)
            }
        })
    }

    /// What an input draws at content width `width`: text or placeholder, caret while
    /// focused, selection, and its horizontal scroll (spec 12.7).
    pub(super) fn input_view(&self, id: u32, width: f32) -> Option<InputDraw> {
        let slot = self.nodes.slot(NodeId(id))?;
        if !self.is_input(slot) {
            return None;
        }
        let (style, multiline, width) = self.input_params_at(slot, width);
        let engine = self.text.get()?;
        self.input_shown(slot, &style, multiline, width);
        // the caret shows while the input has focus, in the shown half of its blink
        let focused =
            self.state(slot).0 & state_mask::FOCUS != 0 && self.caret_visible(self.now_ms());
        let mut view = engine
            .borrow_mut()
            .edit_view(id, &style, multiline, width, focused);
        let empty = self.content(id).is_none_or(|(t, _)| t.is_empty());
        let placeholder = self.text(slot, prop::PLACEHOLDER);
        if empty && !placeholder.is_empty() {
            let mut faded = style.clone();
            faded.color = self
                .color_of(slot, prop::PLACEHOLDER_COLOR)
                .unwrap_or(style.color);
            view.runs = engine
                .borrow_mut()
                .glyph_runs(id, &placeholder, &faded, width);
            view.decorations = engine
                .borrow_mut()
                .decorations(id, &placeholder, &faded, width);
        }
        let state = self.inputs.map.get(&id);
        let mut scroll_x = state.map_or(0.0, |s| s.scroll_x.get());
        if !multiline && width.is_finite() {
            // keep the moving end of the selection inside the content box
            if let Some([x, _, w, _]) = view.focus {
                if x + w > scroll_x + width {
                    scroll_x = x + w - width;
                } else if x < scroll_x {
                    scroll_x = x;
                }
            }
            // the caret after the last character counts as content
            let end = view
                .focus
                .map_or(0.0, |[x, _, w, _]| x + w)
                .max(view.size[0]);
            scroll_x = scroll_x.clamp(0.0, (end - width).max(0.0));
            if let Some(s) = state {
                s.scroll_x.set(scroll_x);
            }
        } else {
            scroll_x = 0.0;
        }
        Some(InputDraw {
            view,
            scroll_x,
            selection_color: self
                .color_of(slot, prop::SELECTION_COLOR)
                .unwrap_or(SYSTEM_SELECTION),
            caret_color: self
                .color_of(slot, prop::CARET_COLOR)
                .unwrap_or(style.color),
            ink: style.color,
        })
    }

    /// The caret (the moving end of the selection) of an input in window coordinates, as
    /// last laid out.
    pub(super) fn caret_rect(&self, id: u32) -> Option<[f32; 4]> {
        let content = self.layout.get().and_then(Option::as_ref)?.content(id)?;
        let draw = self.input_view(id, content.width)?;
        // a preedit with a hidden cursor: the IME window goes to the preedit
        let [x, y, w, h] = draw
            .view
            .focus
            .or_else(|| draw.view.compose.first().copied())?;
        Some([content.x + x - draw.scroll_x, content.y + y, w, h])
    }

    /// A color property; `None` while it is `system` (spec 07).
    pub(super) fn color_of(&self, slot: Slot, id: u16) -> Option<[f32; 4]> {
        let words = match PropertyInfo::get(id).map(|info| self.effective(slot, info)) {
            Some(Resolved::Set(Value::Fixed(w))) => *w,
            Some(Resolved::Default(DefaultValue::Fixed(w))) => w,
            _ => return None,
        };
        Some(words.map(|w| {
            let v = f32::from_bits(w);
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        }))
    }

    /// Forgets a destroyed node.
    pub(super) fn input_removed(&mut self, id: u32) {
        self.inputs.map.remove(&id);
        self.inputs.texts.remove(&id);
        self.inputs.submits.retain(|n| *n != id);
    }

    /// The input state and the editors, for a `STRICT` snapshot.
    pub(super) fn input_snapshot(&self) -> (Inputs, Editors) {
        let editors = self
            .text
            .get()
            .map(|t| t.borrow().editors_snapshot())
            .unwrap_or_default();
        (self.inputs.clone(), editors)
    }

    /// Restores a `STRICT` snapshot.
    pub(super) fn input_restore(&mut self, saved: (Inputs, Editors)) {
        self.inputs = saved.0;
        if let Some(t) = self.text.get() {
            t.borrow_mut().editors_restore(saved.1);
        }
    }
}
