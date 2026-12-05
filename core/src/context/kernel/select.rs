//! Selectable static text (spec 12.5): a `text` with `selectable` is selected by dragging,
//! double click (word), triple click (paragraph) and Shift+arrow keys while focused, and
//! copied with primary+C. The motions are those of an input (spec 12.7) on the text node's
//! own layout; a press anywhere else in the window clears the selection, and so does new
//! text.

use std::hash::{DefaultHasher, Hash, Hasher};

use super::Kernel;
use super::edit::{SYSTEM_SELECTION, click_count};
use crate::context::events::Event;
use crate::nodes::Slot;
use crate::schema::enums::{host_pointer_kind, modifiers, platform};
use crate::schema::{NodeId, NodeType, event_type, prop};
use crate::text::{Pick, TextSelection};

/// The selection state of one text node.
#[derive(Clone, Debug, Default)]
pub(super) struct Selected {
    selection: TextSelection,
    /// Anchor and focus in code points, as last changed.
    range: (u32, u32),
    /// Hash of the text the selection was made in: other text clears it.
    text: u64,
    /// Start and end reported last; nothing reported counts as `(0, 0)`.
    reported: (u32, u32),
    /// A primary press selects while the pointer moves.
    dragging: bool,
    /// The last press: time, position and click count.
    last_press: Option<(f64, [f32; 2], u32)>,
}

impl Selected {
    /// Start and end in code points; a collapsed selection counts as none, `(0, 0)`.
    fn span(&self) -> (u32, u32) {
        let (a, f) = self.range;
        if a == f { (0, 0) } else { (a.min(f), a.max(f)) }
    }

    /// Whether something is selected.
    fn any(&self) -> bool {
        self.range.0 != self.range.1
    }
}

/// Hash of a text node's text, to notice new text.
fn text_hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl Kernel {
    /// Whether `slot` is a `text` with `selectable`.
    fn selectable(&self, slot: Slot) -> bool {
        self.nodes.node_type(slot) == Some(NodeType::Text)
            && self.words(slot, prop::SELECTABLE)[0] != 0
    }

    /// Applies `pick` to the selection of text node `id`. Clearing needs no layout, so a
    /// text that is not placed loses its selection too.
    fn select_apply(&mut self, id: u32, pick: Pick) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        if pick == Pick::Clear {
            if let Some(state) = self.inputs.texts.get_mut(&id) {
                state.selection = TextSelection::default();
                state.range = (0, 0);
            }
            self.layout_paint(slot);
            return;
        }
        let hash = self.text_of(slot).map_or(0, |t| text_hash(&t));
        // a selection made in other text does not carry over
        let current = self
            .inputs
            .texts
            .get(&id)
            .filter(|s| s.text == hash)
            .map(|s| s.selection)
            .unwrap_or_default();
        let next = {
            let (Some(text), Some(engine), Some(content)) = (
                self.text_of(slot),
                self.text.get(),
                self.layout
                    .get()
                    .and_then(Option::as_ref)
                    .and_then(|l| l.content(id)),
            ) else {
                return;
            };
            let style = self.text_style(slot);
            engine
                .borrow_mut()
                .text_select(id, &text, &style, content.width, current, pick)
        };
        let state = self.inputs.texts.entry(id).or_default();
        (state.selection, state.range) = next;
        state.text = hash;
        self.layout_paint(slot);
    }

    /// Clears the selection of `id` when its text changed since it was made or it is no
    /// longer `selectable` (spec 12.5).
    fn select_sync(&mut self, id: u32) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        let stale = self.inputs.texts.get(&id).is_some_and(|s| {
            s.any()
                && (!self.selectable(slot)
                    || self.text_of(slot).map_or(0, |t| text_hash(&t)) != s.text)
        });
        if stale {
            self.select_apply(id, Pick::Clear);
        }
    }

    /// A primary press in `window` on node `hit` at `position` (window coordinates): every
    /// other selection of the window goes; on selectable text the press places, extends
    /// (`shift`) or selects a word or paragraph.
    pub(super) fn select_press(
        &mut self,
        window: u32,
        hit: Option<u32>,
        position: [f32; 2],
        shift: bool,
    ) {
        let target = hit.filter(|&h| {
            self.nodes
                .slot(NodeId(h))
                .is_some_and(|s| self.selectable(s))
        });
        let mut others: Vec<u32> = self
            .inputs
            .texts
            .iter()
            .filter(|(id, s)| Some(**id) != target && s.any())
            .map(|(id, _)| *id)
            .collect();
        others.sort_unstable();
        for id in others {
            let in_window = self
                .nodes
                .slot(NodeId(id))
                .is_some_and(|s| self.window_of_slot(s) == Some(window));
            if in_window {
                self.select_apply(id, Pick::Clear);
            }
        }
        let Some(id) = target else {
            return;
        };
        let at = self.local(id, position);
        let point = self.content_point(id, at);
        let now = self.now_ms();
        let state = self.inputs.texts.entry(id).or_default();
        let count = click_count(&mut state.last_press, now, at);
        state.dragging = true;
        let pick = match count {
            2 => Pick::WordAt(point),
            3 => Pick::ParagraphAt(point),
            _ if shift => Pick::ExtendTo(point),
            _ => Pick::Place(point),
        };
        self.select_apply(id, pick);
    }

    /// `at`, local to the border box of `id`, relative to its content box.
    fn content_point(&self, id: u32, at: [f32; 2]) -> [f32; 2] {
        let layout = self.layout.get().and_then(Option::as_ref);
        match layout.and_then(|l| Some((l.content(id)?, l.rect(id)?))) {
            Some((content, rect)) => [at[0] - (content.x - rect.x), at[1] - (content.y - rect.y)],
            None => at,
        }
    }

    /// The pointer moved, was released or cancelled in `window`: a pressed selectable text
    /// follows it, also outside its box; release and cancel end the drag.
    pub(super) fn select_drag(&mut self, window: u32, position: [f32; 2], kind: u32) {
        let mut dragging: Vec<u32> = self
            .inputs
            .texts
            .iter()
            .filter(|(_, s)| s.dragging)
            .map(|(id, _)| *id)
            .collect();
        dragging.sort_unstable();
        for id in dragging {
            let in_window = self
                .nodes
                .slot(NodeId(id))
                .is_some_and(|s| self.window_of_slot(s) == Some(window) && self.selectable(s));
            if in_window && kind == host_pointer_kind::MOVE {
                let at = self.local(id, position);
                let point = self.content_point(id, at);
                self.select_apply(id, Pick::ExtendTo(point));
            } else if let Some(s) = self.inputs.texts.get_mut(&id) {
                s.dragging = false;
            }
        }
    }

    /// Whether `logical` and `mods` are primary+C, copy.
    fn copy_chord(&self, logical: u32, mods: u32) -> bool {
        let apple = matches!(self.info.platform, platform::MACOS | platform::IOS);
        let primary = if apple {
            modifiers::META
        } else {
            modifiers::CTRL
        };
        mods & primary != 0 && mods & modifiers::SHIFT == 0 && logical == u32::from('c')
    }

    /// Stage 2 of spec 08.5 for a focused selectable text: Shift+arrow keys extend its
    /// selection and primary+C copies it. True when consumed.
    pub(super) fn select_key(&mut self, focused: Option<u32>, logical: u32, mods: u32) -> bool {
        let Some(node) = focused.filter(|&f| {
            self.nodes
                .slot(NodeId(f))
                .is_some_and(|s| self.selectable(s))
        }) else {
            return false;
        };
        if self.copy_chord(logical, mods) {
            return self.select_copy(node);
        }
        if mods & modifiers::SHIFT == 0 {
            return false;
        }
        let Some(motion) = self.key_motion(logical, mods) else {
            return false;
        };
        self.select_apply(node, Pick::Extend(motion));
        true
    }

    /// After stage 8 of spec 08.5 found no node: primary+C copies the selected text of
    /// `window`. True when consumed.
    pub(super) fn select_copy_key(&mut self, window: u32, logical: u32, mods: u32) -> bool {
        if !self.copy_chord(logical, mods) {
            return false;
        }
        let mut candidates: Vec<u32> = self
            .inputs
            .texts
            .iter()
            .filter(|(_, s)| s.any())
            .map(|(id, _)| *id)
            .collect();
        candidates.retain(|&id| {
            self.nodes
                .slot(NodeId(id))
                .is_some_and(|s| self.window_of_slot(s) == Some(window))
        });
        candidates.sort_unstable();
        candidates.into_iter().any(|id| self.select_copy(id))
    }

    /// Copies the selected text of `id` as plain text; false when nothing is selected or the
    /// text is not placed.
    fn select_copy(&mut self, id: u32) -> bool {
        self.select_sync(id);
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return false;
        };
        let placed = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .is_some_and(|l| l.content(id).is_some());
        if !self.selectable(slot) || !placed {
            return false;
        }
        let (start, end) = self.inputs.texts.get(&id).map_or((0, 0), Selected::span);
        let selected: String = self
            .text_of(slot)
            .map(|t| {
                t.chars()
                    .skip(start as usize)
                    .take((end - start) as usize)
                    .collect()
            })
            .unwrap_or_default();
        if selected.is_empty() {
            return false;
        }
        self.clipboard_put_text(&selected);
        true
    }

    /// `SELECTION_CHANGED` of selectable text whose selection changed in this frame, at most
    /// once per node (spec 08, 12.5).
    pub(super) fn select_events(&mut self) {
        if self.inputs.texts.is_empty() {
            return;
        }
        let mut ids: Vec<u32> = self.inputs.texts.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            self.select_sync(id);
            let Some(state) = self.inputs.texts.get_mut(&id) else {
                continue;
            };
            let span = state.span();
            if state.reported == span {
                continue;
            }
            state.reported = span;
            let mut e = Event::new(event_type::SELECTION_CHANGED);
            e.node = id;
            e.node_bound = true;
            e.a = span.0;
            e.b = span.1;
            self.events.push(e);
        }
    }

    /// The selection of a selectable text drawn at content width `width`: rectangles
    /// relative to the content box and their color; `None` without a selection.
    pub(super) fn select_view(&self, id: u32, width: f32) -> Option<(Vec<[f32; 4]>, [f32; 4])> {
        let state = self.inputs.texts.get(&id)?;
        if !state.any() {
            return None;
        }
        let slot = self.nodes.slot(NodeId(id))?;
        if !self.selectable(slot) {
            return None;
        }
        let text = self.text_of(slot)?;
        // new text clears the selection with the frame's events
        if text_hash(&text) != state.text {
            return None;
        }
        let style = self.text_style(slot);
        let rects = self.text.get()?.borrow_mut().text_selection_rects(
            id,
            &text,
            &style,
            width,
            state.selection,
        );
        let color = self
            .color_of(slot, prop::SELECTION_COLOR)
            .unwrap_or(SYSTEM_SELECTION);
        Some((rects, color))
    }
}
