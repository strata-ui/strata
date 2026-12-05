//! Overlays as layers of their window (spec 16.5): which are open and in what order, their
//! defaults per kind, placement input for layout, closing by `dismiss`, focus on opening and
//! closing, and what they block while modal.

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::Event;
use crate::layout::{
    Rect,
    overlay::{Anchor, OverlayRoot},
};
use crate::nodes::{IdMap, IdSet, Slot};
use crate::scene::{Item, Shape};
use crate::schema::enums::{
    dismiss, dismiss_reason, focus_reason, focus_scope, overlay_kind, placement, state_mask,
};
use crate::schema::{NodeId, NodeType, PropertyId, PropertyInfo, StateMask, event_type, prop};
use crate::style::{Resolved, Value};

/// Open overlays at the same time at most (spec 05.7).
const MAX_OPEN: usize = 256;

/// The properties whose transitions hold a closed overlay on screen (spec 16.5: exit
/// animation).
const EXIT_PROPS: [u16; 3] = [prop::OPACITY, prop::SCALE, prop::TRANSLATE];

/// The overlays of a context.
#[derive(Clone, Debug, Default)]
pub(super) struct Overlays {
    /// Every overlay node.
    all: IdSet<u32>,
    /// The open ones in opening order; the last is on top. Includes the [`Self::exiting`]
    /// ones, which keep their place in the stack until their exit animation ends.
    open: Vec<u32>,
    /// The window each open overlay was opened in.
    owners: IdMap<u32, u32>,
    /// Closed overlays still shown for their exit animation (spec 16.5): drawn and laid out,
    /// but closed for everything else (input, focus, semantics, `modal`).
    exiting: IdMap<u32, Exit>,
    /// Overlays the app set `open` on that are not open yet (no more than [`MAX_OPEN`]), so
    /// that the limit check never walks every overlay.
    wanted: IdSet<u32>,
    /// Where focus goes back when an overlay closes: the node focused before it opened.
    returns: IdMap<u32, Option<u32>>,
    /// The pointer position at opening, for `placement cursor`.
    cursor: IdMap<u32, [f32; 2]>,
    /// Overlays that hold the focus of their window, for `dismiss focus_loss`.
    focused: IdSet<u32>,
    /// Tooltips with an anchor the core opens and closes (spec 16.5).
    tips: IdMap<u32, Tip>,
}

/// What holds a closed overlay on screen (spec 16.5: exit animation).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Exit {
    /// Its running transitions on [`EXIT_PROPS`]; it leaves when none runs any more.
    Running,
    /// Closed by `dismiss`: the app answers `DISMISS` with the values that start the
    /// transitions. `delivered`: the frame that carries `DISMISS` is over, so the app's next
    /// batch is its answer. Without an answer it waits until `deadline` (the transitions'
    /// delay and duration from the close), so an app that never answers cannot hold it.
    Dismissed { delivered: bool, deadline: f64 },
}

/// A core-run tooltip: when its anchor started or stopped being hovered or focused.
#[derive(Clone, Copy, Debug, Default)]
struct Tip {
    /// Since when the anchor is hovered or focused (open after `hover_delay.x`).
    wanted_since: Option<f64>,
    /// Since when it no longer is (close after `hover_delay.y`).
    unwanted_since: Option<f64>,
    /// Closed by `dismiss` while still wanted: it stays closed until the anchor is left.
    suppressed: bool,
    /// The anchor had keyboard focus when it was last wanted (losing it closes at once).
    by_focus: bool,
    /// The anchor this state belongs to; another anchor starts over.
    anchor: u32,
    /// The core opened it: only then does the core close it again.
    core_open: bool,
}

/// Tooltip delays are held within this many ms (rule N6: the frame loop turns them into a
/// `Duration`).
const MAX_TIP_DELAY: f64 = 1.0e7;

/// A `hover_delay` value in ms: finite, within 0 and [`MAX_TIP_DELAY`].
fn tip_ms(v: f32) -> f64 {
    if v.is_finite() {
        f64::from(v).clamp(0.0, MAX_TIP_DELAY)
    } else {
        0.0
    }
}

impl Kernel {
    /// A node of type `overlay` was created.
    pub(super) fn overlay_created(&mut self, id: u32) {
        self.overlays.all.insert(id);
    }

    /// An overlay about to be destroyed closes without `DISMISS`, while its node still says
    /// where focus goes back to.
    pub(super) fn overlay_destroying(&mut self, id: u32) {
        self.overlay_close(id, None);
    }

    /// A destroyed overlay is forgotten.
    pub(super) fn overlay_destroyed(&mut self, id: u32) {
        self.overlays.all.remove(&id);
        self.overlays.tips.remove(&id);
        self.overlays.open.retain(|&o| o != id);
        self.overlays.owners.remove(&id);
        self.overlays.exiting.remove(&id);
        self.overlays.wanted.remove(&id);
        self.overlays.returns.remove(&id);
        self.overlays.cursor.remove(&id);
        self.overlays.focused.remove(&id);
    }

    fn overlay_set(&self, slot: Slot, p: u16) -> bool {
        PropertyInfo::get(p)
            .is_some_and(|info| matches!(self.effective(slot, info), Resolved::Set(_)))
    }

    fn overlay_kind(&self, slot: Slot) -> u32 {
        self.words(slot, prop::OVERLAY_KIND)[0]
    }

    /// `modal`, by default for dialogs and sheets (spec 16.5).
    pub(super) fn overlay_modal(&self, id: u32) -> bool {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return false;
        };
        if self.overlay_set(slot, prop::MODAL) {
            return self.words(slot, prop::MODAL)[0] != 0;
        }
        matches!(
            self.overlay_kind(slot),
            overlay_kind::DIALOG | overlay_kind::SHEET
        )
    }

    /// `dismiss` with the defaults of the kind (spec 16.5).
    fn overlay_dismiss(&self, slot: Slot) -> u32 {
        if self.overlay_set(slot, prop::DISMISS) {
            return self.words(slot, prop::DISMISS)[0];
        }
        match self.overlay_kind(slot) {
            overlay_kind::MENU => dismiss::OUTSIDE_POINTER | dismiss::ESCAPE | dismiss::WINDOW_BLUR,
            overlay_kind::TOOLTIP => dismiss::ESCAPE | dismiss::SCROLL,
            overlay_kind::DIALOG | overlay_kind::SHEET => dismiss::ESCAPE,
            overlay_kind::TOAST => 0,
            _ => dismiss::OUTSIDE_POINTER | dismiss::ESCAPE,
        }
    }

    /// `focus_scope` with the default of spec 16.5: a menu overlay is an arrow-key group.
    pub(super) fn focus_scope_of(&self, slot: Slot) -> u32 {
        if self.is_overlay(slot)
            && !self.overlay_set(slot, prop::FOCUS_SCOPE)
            && self.overlay_kind(slot) == overlay_kind::MENU
        {
            return focus_scope::GROUP;
        }
        self.words(slot, prop::FOCUS_SCOPE)[0]
    }

    /// Whether a dialog or sheet contains Tab (spec 16.5: focus scope `contain`).
    pub(super) fn overlay_contains_focus(&self, id: u32) -> bool {
        self.overlay_is_open(id)
            && self.nodes.slot(NodeId(id)).is_some_and(|s| {
                !self.overlay_set(s, prop::FOCUS_SCOPE)
                    && matches!(
                        self.overlay_kind(s),
                        overlay_kind::DIALOG | overlay_kind::SHEET
                    )
            })
    }

    /// The window an open overlay belongs to: the one it opened in, while that exists. An
    /// overlay in its exit animation belongs to none: it takes no input (spec 16.5).
    pub(super) fn overlay_owner(&self, id: u32) -> Option<u32> {
        if self.overlays.exiting.contains_key(&id) {
            return None;
        }
        self.overlay_shown_in(id)
    }

    /// The window an overlay is shown in, open or in its exit animation.
    pub(super) fn overlay_shown_in(&self, id: u32) -> Option<u32> {
        let owner = *self.overlays.owners.get(&id)?;
        self.windows.contains_key(&owner).then_some(owner)
    }

    /// The open overlays of a window, bottom to top.
    pub(super) fn overlays_of(&self, window: u32) -> Vec<u32> {
        self.overlays
            .open
            .iter()
            .copied()
            .filter(|&o| self.overlay_owner(o) == Some(window))
            .collect()
    }

    /// The overlays drawn over a window, bottom to top: the open ones and those in their exit
    /// animation (spec 16.5).
    pub(super) fn overlays_drawn(&self, window: u32) -> Vec<u32> {
        self.overlays
            .open
            .iter()
            .copied()
            .filter(|&o| self.overlay_shown_in(o) == Some(window))
            .collect()
    }

    /// How long the exit animation of a closing overlay may take: the longest transition on
    /// `opacity`, `scale` or `translate` with its delay; `None` without such a transition
    /// (spec 16.5).
    fn overlay_exit_span(&self, id: u32) -> Option<f64> {
        EXIT_PROPS
            .iter()
            .filter_map(|&p| self.transition_span(id, p))
            .reduce(f64::max)
    }

    /// Whether one of those transitions runs.
    fn overlay_exit_running(&self, id: u32) -> bool {
        EXIT_PROPS.iter().any(|&p| self.transition_running(id, p))
    }

    /// Whether an overlay is in its exit animation, so frames must keep coming.
    pub(super) fn overlays_exiting(&self) -> bool {
        !self.overlays.exiting.is_empty()
    }

    /// A batch of the app is applied: it answers every `DISMISS` already delivered.
    pub(super) fn overlays_exit_batch(&mut self) {
        for exit in self.overlays.exiting.values_mut() {
            if matches!(
                exit,
                Exit::Dismissed {
                    delivered: true,
                    ..
                }
            ) {
                *exit = Exit::Running;
            }
        }
    }

    /// Ends the exit animations of overlays opened again or without a window; in the layout
    /// stage (`frame`) also those that are over: no transition of [`EXIT_PROPS`] runs any more
    /// and no answer to a `DISMISS` is awaited.
    pub(super) fn overlays_exit_tick(&mut self, frame: bool) {
        if self.overlays.exiting.is_empty() {
            return;
        }
        let now = self.now_ms();
        let mut ids: Vec<u32> = self.overlays.exiting.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let gone = self.should_be_open(id) || self.overlay_shown_in(id).is_none();
            if !gone && !frame {
                continue;
            }
            let Some(exit) = self.overlays.exiting.get(&id).copied() else {
                continue;
            };
            let waits = match exit {
                Exit::Running => false,
                Exit::Dismissed {
                    delivered,
                    deadline,
                } => !delivered || now < deadline,
            };
            if gone || (!waits && !self.overlay_exit_running(id)) {
                self.overlay_exit_end(id);
            } else if let Some(Exit::Dismissed { delivered, .. }) =
                self.overlays.exiting.get_mut(&id)
            {
                // this frame carries the `DISMISS`
                *delivered = true;
            }
        }
    }

    /// The overlay leaves the screen: its exit animation ended or it opens again.
    fn overlay_exit_end(&mut self, id: u32) {
        if self.overlays.exiting.remove(&id).is_none() {
            return;
        }
        let owner = self.overlay_shown_in(id);
        self.overlays.open.retain(|&o| o != id);
        self.overlays.owners.remove(&id);
        self.overlays.cursor.remove(&id);
        if let Some(layout) = self.layout.get_mut().and_then(Option::as_mut) {
            layout.unplace_root(id);
        }
        if let Some(owner) = owner {
            self.repaint.insert(owner);
            self.layout_repaint(owner);
            self.cursor_dirty = true;
        }
    }

    /// The root of the tree a node hangs in.
    fn root_of(&self, id: u32) -> Option<u32> {
        let mut slot = self.nodes.slot(NodeId(id))?;
        while let Some(p) = self.nodes.parent(slot) {
            slot = p;
        }
        Some(self.nodes.id(slot).0)
    }

    /// The overlay an overlay is anchored in (a submenu's menu), if any.
    fn overlay_parent(&self, id: u32) -> Option<u32> {
        let slot = self.nodes.slot(NodeId(id))?;
        let anchor = self.words(slot, prop::ANCHOR)[0];
        if anchor == 0 {
            return None;
        }
        self.root_of(anchor)
            .filter(|&r| r != id && self.overlays.owners.contains_key(&r))
    }

    /// Whether `node` lies in `overlay` or in an overlay anchored in it.
    fn in_overlay(&self, node: u32, overlay: u32) -> bool {
        let mut cur = self.root_of(node);
        let mut steps = 0;
        while let Some(r) = cur {
            if r == overlay {
                return true;
            }
            steps += 1;
            if steps > self.overlays.open.len() {
                return false;
            }
            cur = self.overlay_parent(r);
        }
        false
    }

    /// `LIMIT_EXCEEDED` when `open` on `id` would make more overlays open than spec 05.7
    /// allows; an overlay that is already open may be set again. Counts the open overlays and
    /// those the app opened since, each list held to [`MAX_OPEN`] entries (rule N6).
    pub(super) fn overlay_room(&mut self, id: u32) -> Result<(), Diagnostic> {
        let open = |k: &Self, o: u32| {
            k.nodes
                .slot(NodeId(o))
                .is_some_and(|s| k.words(s, prop::OPEN)[0] != 0)
        };
        if open(self, id) {
            return Ok(());
        }
        let mut wanted = std::mem::take(&mut self.overlays.wanted);
        wanted.retain(|&o| open(self, o) && !self.overlays.owners.contains_key(&o));
        let shown = self
            .overlays
            .open
            .iter()
            .filter(|&&o| open(self, o))
            .take(MAX_OPEN)
            .count();
        let room = shown + wanted.len() < MAX_OPEN;
        if room {
            wanted.insert(id);
        }
        self.overlays.wanted = wanted;
        if room {
            return Ok(());
        }
        Err(diag(
            D::LimitExceeded,
            id,
            format!("node {id}: more than {MAX_OPEN} open overlays"),
        ))
    }

    fn should_be_open(&self, id: u32) -> bool {
        self.nodes.slot(NodeId(id)).is_some_and(|s| {
            self.words(s, prop::OPEN)[0] != 0
                && self
                    .windows
                    .contains_key(&self.words(s, prop::OWNER_WINDOW)[0])
        })
    }

    /// Before layout: overlays opened or closed by their properties, and `focus_loss`.
    pub(super) fn overlays_sync(&mut self) {
        // template overlays follow their instance's window
        self.template_overlay_owners();
        // spec 16.5: overlays opened again during their exit animation
        self.overlays_exit_tick(false);
        // closed by the app, or moved to another window (it opens again there)
        for id in self.overlays.open.clone() {
            if self.overlays.exiting.contains_key(&id) {
                continue;
            }
            let moved = self.nodes.slot(NodeId(id)).is_some_and(|s| {
                Some(self.words(s, prop::OWNER_WINDOW)[0]) != self.overlays.owners.get(&id).copied()
            });
            if self.overlays.owners.contains_key(&id) && (moved || !self.should_be_open(id)) {
                self.overlay_close(id, None);
            }
        }
        let mut opening: Vec<u32> = self
            .overlays
            .all
            .iter()
            .copied()
            .filter(|id| !self.overlays.owners.contains_key(id) && self.should_be_open(*id))
            .collect();
        opening.sort_unstable();
        for id in opening {
            self.overlay_open(id);
        }
        // spec 16.5 `focus_loss`: focus left an overlay that held it
        for id in self.overlays.open.clone() {
            let Some(owner) = self.overlay_owner(id) else {
                continue;
            };
            let inside = self
                .focused_node(owner)
                .is_some_and(|f| self.in_overlay(f, id));
            let held = if inside {
                !self.overlays.focused.insert(id)
            } else {
                self.overlays.focused.remove(&id)
            };
            let wants = self
                .nodes
                .slot(NodeId(id))
                .is_some_and(|s| self.overlay_dismiss(s) & dismiss::FOCUS_LOSS != 0);
            if held && !inside && wants {
                self.overlay_dismiss_now(id, dismiss_reason::FOCUS_LOSS);
            }
        }
    }

    fn overlay_open(&mut self, id: u32) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        let owner = self.words(slot, prop::OWNER_WINDOW)[0];
        self.overlays.open.push(id);
        self.overlays.owners.insert(id, owner);
        self.overlay_triggers_follow();
        let at = self.cursor_at.get(&owner).copied().unwrap_or([0.0; 2]);
        self.overlays.cursor.insert(id, at);
        self.layout_touch(slot, None);
        self.repaint.insert(owner);
        // spec 13.3: modal overlays and menus take focus; tooltips and toasts do not
        let kind = self.overlay_kind(slot);
        if matches!(kind, overlay_kind::TOOLTIP | overlay_kind::TOAST) {
            return;
        }
        let before = self.focused_node(owner);
        match self.first_focusable(id) {
            Some(first) => {
                self.overlays.returns.insert(id, before);
                self.focus_programmatic(owner, first, focus_reason::PROGRAMMATIC);
                self.overlays.focused.insert(id);
            }
            // nothing to focus: a modal overlay still keeps keys from the window
            None if self.overlay_modal(id) => {
                self.overlays.returns.insert(id, before);
                self.blur_window(owner, true);
            }
            None => {}
        }
    }

    /// The first focusable node of a subtree in tree order.
    fn first_focusable(&self, root: u32) -> Option<u32> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if self.can_focus(id) {
                return Some(id);
            }
            if let Some(slot) = self.nodes.slot(NodeId(id)) {
                let kids: Vec<u32> = self
                    .nodes
                    .children(slot)
                    .map(|c| self.nodes.id(c).0)
                    .collect();
                stack.extend(kids.into_iter().rev());
            }
        }
        None
    }

    /// Closes an overlay and, with `DISMISS`, the overlays anchored in it directly or through
    /// others (spec 16.5: submenus), topmost first; iterative, so long chains cannot exhaust
    /// the stack (rule N6).
    fn overlay_close(&mut self, id: u32, reason: Option<u32>) {
        if self.overlays.exiting.contains_key(&id) {
            return;
        }
        let Some(at) = self.overlays.open.iter().position(|&o| o == id) else {
            return;
        };
        let mut chain: IdSet<u32> = IdSet::default();
        chain.insert(id);
        let mut inside = Vec::new();
        for &o in &self.overlays.open[at + 1..] {
            if self.overlays.exiting.contains_key(&o) {
                continue;
            }
            if self.overlay_parent(o).is_some_and(|p| chain.contains(&p)) {
                chain.insert(o);
                inside.push(o);
            }
        }
        let why = reason.unwrap_or(dismiss_reason::PROGRAMMATIC);
        for o in inside.into_iter().rev() {
            self.overlay_mark_dismissed(o, why);
            self.overlay_close_one(o, true);
        }
        self.overlay_close_one(id, reason.is_some());
    }

    /// Closes one overlay; `dismissed`: by `dismiss` (with `DISMISS`), not by the app.
    fn overlay_close_one(&mut self, id: u32, dismissed: bool) {
        let owner = self.overlays.owners.get(&id).copied();
        let focus_inside = owner
            .and_then(|w| self.focused_node(w))
            .map_or(self.overlays.returns.contains_key(&id), |f| {
                self.in_overlay(f, id)
            });
        // spec 16.5: with transitions on opacity, scale or translate the overlay stays on
        // screen until they end, closed for input, focus and assistive technology. The app
        // changed those properties in the batch that closed it, so its transitions run by
        // now; a `DISMISS` it still has to answer. One whose window is gone leaves at once (a
        // destroyed one: `overlay_destroyed`).
        let span = self.overlay_exit_span(id);
        let exit = if !owner.is_some_and(|w| self.windows.contains_key(&w)) {
            None
        } else if dismissed {
            span.map(|span| Exit::Dismissed {
                delivered: false,
                deadline: self.now_ms() + span,
            })
        } else {
            (span.is_some() && self.overlay_exit_running(id)).then_some(Exit::Running)
        };
        if let Some(how) = exit {
            self.overlays.exiting.insert(id, how);
        } else {
            self.overlays.open.retain(|&o| o != id);
            self.overlays.owners.remove(&id);
            self.overlays.cursor.remove(&id);
        }
        self.core_menu_closed(id);
        self.overlay_triggers_follow();
        self.overlays.focused.remove(&id);
        let back = self.overlays.returns.remove(&id).flatten();
        // off the UI thread the next pass takes its rectangles (`Layout::pass_with`)
        if exit.is_none()
            && let Some(layout) = self.layout.get_mut().and_then(Option::as_mut)
        {
            layout.unplace_root(id);
        }
        let Some(owner) = owner.filter(|w| self.windows.contains_key(w)) else {
            return;
        };
        self.repaint.insert(owner);
        self.layout_repaint(owner);
        self.cursor_dirty = true;
        // spec 13.3: focus goes back to the node focused before, if it is still in the window
        if focus_inside {
            let back = back.filter(|&b| {
                self.can_focus(b)
                    && self
                        .nodes
                        .slot(NodeId(b))
                        .is_some_and(|s| self.window_of_slot(s) == Some(owner))
            });
            match back {
                Some(b) => self.focus_programmatic(owner, b, focus_reason::RESTORE),
                None => self.blur_window(owner, true),
            }
        }
    }

    /// Closes an overlay for a `dismiss` reason: `open` becomes false and `DISMISS` goes out
    /// (spec 16.5).
    pub(super) fn overlay_dismiss_now(&mut self, id: u32, reason: u32) {
        if !self.overlays.owners.contains_key(&id) {
            return;
        }
        self.overlay_mark_dismissed(id, reason);
        self.overlay_close(id, Some(reason));
    }

    /// `open` becomes false and `DISMISS` goes out.
    fn overlay_mark_dismissed(&mut self, id: u32, reason: u32) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        self.store.set(
            slot,
            PropertyId(prop::OPEN),
            StateMask::BASE,
            Value::Fixed([0; 4]),
        );
        // a tooltip closed by `dismiss` stays closed while its anchor is still hovered
        if let Some(tip) = self.overlays.tips.get_mut(&id) {
            tip.suppressed = true;
        }
        // a menu the core shows is internal: no event names it
        if !self.is_core_menu(id) {
            let mut e = Event::new(event_type::DISMISS);
            e.node = id;
            e.node_bound = true;
            e.a = reason;
            self.events.push(e);
        }
        self.template_overlay_dismissed(id);
    }

    /// A press in a window: overlays above the hit that close on outside presses close
    /// (spec 16.5); a modal overlay ends the search.
    pub(super) fn overlays_pressed(&mut self, window: u32, hit: Option<u32>) {
        for id in self.overlays_of(window).into_iter().rev() {
            if !self.overlays.open.contains(&id) {
                continue;
            }
            if hit.is_some_and(|h| self.in_overlay(h, id)) {
                return;
            }
            // a template overlay's `overlay_trigger` toggles it itself
            if hit.is_some_and(|h| self.in_overlay_trigger(id, h)) {
                if self.overlay_modal(id) {
                    return;
                }
                continue;
            }
            let wants = self
                .nodes
                .slot(NodeId(id))
                .is_some_and(|s| self.overlay_dismiss(s) & dismiss::OUTSIDE_POINTER != 0);
            if wants {
                self.overlay_dismiss_now(id, dismiss_reason::OUTSIDE_POINTER);
            } else if self.overlay_modal(id) {
                return;
            }
        }
    }

    /// Keyboard stage 6: Escape closes the topmost overlay of the window whose `dismiss` has
    /// `escape` (spec 08.5); overlays without it (toasts) are passed, a modal one without it
    /// ends the search.
    pub(super) fn overlays_escape(&mut self, window: u32) -> bool {
        for id in self.overlays_of(window).into_iter().rev() {
            let wants = self
                .nodes
                .slot(NodeId(id))
                .is_some_and(|s| self.overlay_dismiss(s) & dismiss::ESCAPE != 0);
            if wants {
                self.overlay_dismiss_now(id, dismiss_reason::ESCAPE);
                return true;
            }
            if self.overlay_modal(id) {
                return false;
            }
        }
        false
    }

    /// Whether the pointer at `p` is over an open overlay of the window or held by a modal one:
    /// then the overlay, not the title bar buttons the core draws, gets it (spec 16.5).
    pub(super) fn overlay_covers(&self, window: u32, p: [f32; 2]) -> bool {
        self.overlays_of(window).into_iter().any(|o| {
            self.overlay_modal(o)
                || (self
                    .nodes
                    .slot(NodeId(o))
                    .is_some_and(|s| self.words(s, prop::OVERLAY_KIND)[0] != overlay_kind::TOOLTIP)
                    && self.hit_in(o, p).is_some())
        })
    }

    /// The window lost activation: overlays with `window_blur` close.
    pub(super) fn overlays_window_blur(&mut self, window: u32) {
        for id in self.overlays_of(window).into_iter().rev() {
            let wants = self
                .nodes
                .slot(NodeId(id))
                .is_some_and(|s| self.overlay_dismiss(s) & dismiss::WINDOW_BLUR != 0);
            if wants {
                self.overlay_dismiss_now(id, dismiss_reason::WINDOW_BLUR);
            }
        }
    }

    /// The scroll node `scrolled` of `window` moved: overlays with `scroll` close, except the
    /// ones it lies in. True when one closed.
    pub(super) fn overlays_scroll_dismiss(&mut self, window: u32, scrolled: u32) -> bool {
        let mut closed = false;
        for id in self.overlays_of(window).into_iter().rev() {
            if !self.overlays.open.contains(&id) || self.in_overlay(scrolled, id) {
                continue;
            }
            let wants = self
                .nodes
                .slot(NodeId(id))
                .is_some_and(|s| self.overlay_dismiss(s) & dismiss::SCROLL != 0);
            if wants {
                self.overlay_dismiss_now(id, dismiss_reason::SCROLL);
                closed = true;
            }
        }
        closed
    }

    /// The topmost modal overlay of a window.
    pub(super) fn modal_overlay(&self, window: u32) -> Option<u32> {
        self.overlays_of(window)
            .into_iter()
            .rev()
            .find(|&o| self.overlay_modal(o))
    }

    /// Whether input to `node` is blocked by a modal overlay above it (spec 13.1, 13.4).
    pub(super) fn blocked_by_modal(&self, window: u32, node: u32) -> bool {
        let Some(modal) = self.modal_overlay(window) else {
            return false;
        };
        let open = self.overlays_of(window);
        let rank = |o: u32| open.iter().position(|&x| x == o);
        // a node in the modal overlay or in one opened above it is not blocked
        match self.root_of(node) {
            Some(r) if r == modal => false,
            Some(r) => rank(r).is_none_or(|i| rank(modal).is_some_and(|m| i < m)),
            None => true,
        }
    }

    /// A tooltip with an anchor (spec 16.5): the core opens and closes it.
    fn core_tooltip(&self, id: u32) -> Option<u32> {
        let slot = self.nodes.slot(NodeId(id))?;
        if self.overlay_kind(slot) != overlay_kind::TOOLTIP {
            return None;
        }
        let anchor = self.words(slot, prop::ANCHOR)[0];
        (anchor != 0 && self.nodes.slot(NodeId(anchor)).is_some()).then_some(anchor)
    }

    /// Opens and closes the tooltips with an anchor: after `hover_delay.x` ms of hover or
    /// keyboard focus on the anchor, closed after `hover_delay.y` ms without either or at
    /// once on focus loss (spec 16.5).
    pub(super) fn tick_tooltips(&mut self) {
        let now = self.now_ms();
        let all = &self.overlays.all;
        self.overlays.tips.retain(|id, _| all.contains(id));
        let mut ids: Vec<u32> = self.overlays.all.iter().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(slot) = self.nodes.slot(NodeId(id)) else {
                continue;
            };
            let open = self.overlay_is_open(id);
            let mut tip = self.overlays.tips.get(&id).copied().unwrap_or_default();
            let anchor = self.core_tooltip(id);
            // no longer run by the core (anchor gone or changed, another kind): what the core
            // opened it closes, then it starts over
            if tip.anchor != 0 && anchor != Some(tip.anchor) {
                if tip.core_open && open {
                    let window = self.words(slot, prop::OWNER_WINDOW)[0];
                    self.tooltip_set(slot, window, false);
                }
                tip = Tip::default();
            }
            let Some(anchor) = anchor else {
                self.overlays.tips.remove(&id);
                continue;
            };
            let Some(aslot) = self.nodes.slot(NodeId(anchor)) else {
                continue;
            };
            tip.anchor = anchor;
            // the app or a dismiss closed what the core opened: closed until the anchor is left
            if tip.core_open && !open {
                tip.core_open = false;
                tip.suppressed = true;
            }
            let states = self.state(aslot).0;
            let window = self.window_of_slot(aslot);
            let hovered = states & state_mask::HOVER != 0;
            let focused = states & state_mask::FOCUS_VISIBLE != 0;
            // an anchor in no window (closed popover, detached) wants nothing
            let wanted = (hovered || focused) && window.is_some();
            let delay = self.words(slot, prop::HOVER_DELAY).map(f32::from_bits);
            let (open_after, close_after) = (tip_ms(delay[0]), tip_ms(delay[1]));
            if wanted {
                tip.unwanted_since = None;
                tip.by_focus = focused;
                let since = *tip.wanted_since.get_or_insert(now);
                if !open && !tip.suppressed && now - since >= open_after {
                    self.tooltip_set(slot, window.unwrap_or(0), true);
                    tip.core_open = true;
                }
            } else {
                tip.wanted_since = None;
                tip.suppressed = false;
                if open && tip.core_open {
                    // focus loss closes at once; leaving the anchor after the delay
                    let since = *tip.unwanted_since.get_or_insert(now);
                    if now - since >= close_after || tip.by_focus {
                        tip.unwanted_since = None;
                        tip.core_open = false;
                        let owner = self.words(slot, prop::OWNER_WINDOW)[0];
                        self.tooltip_set(slot, owner, false);
                    }
                }
            }
            self.overlays.tips.insert(id, tip);
        }
        self.overlays_sync();
    }

    fn tooltip_set(&mut self, slot: Slot, window: u32, open: bool) {
        for (p, w) in [(prop::OWNER_WINDOW, window), (prop::OPEN, u32::from(open))] {
            self.store.set(
                slot,
                PropertyId(p),
                StateMask::BASE,
                Value::Fixed([w, 0, 0, 0]),
            );
        }
    }

    /// How many ms until a tooltip opens or closes, if one is waiting.
    pub(super) fn tooltip_wake_in(&self) -> Option<f64> {
        let now = self.now_ms();
        self.overlays
            .tips
            .iter()
            .filter_map(|(&id, tip)| {
                let slot = self.nodes.slot(NodeId(id))?;
                let delay = self.words(slot, prop::HOVER_DELAY).map(f32::from_bits);
                let open = self.overlay_is_open(id);
                match (tip.wanted_since, tip.unwanted_since) {
                    (Some(s), _) if !open && !tip.suppressed => Some(s + tip_ms(delay[0]) - now),
                    (_, Some(s)) if open && tip.core_open => Some(s + tip_ms(delay[1]) - now),
                    _ => None,
                }
            })
            .map(|w| w.max(0.0))
            .reduce(f64::min)
    }

    /// Whether an overlay is open (one in its exit animation is closed).
    pub(super) fn overlay_is_open(&self, id: u32) -> bool {
        self.overlays.owners.contains_key(&id) && !self.overlays.exiting.contains_key(&id)
    }

    /// `overlay_trigger`: opens a closed overlay, closes an open one (`DISMISS programmatic`).
    pub(super) fn overlay_toggle(&mut self, id: u32) {
        if self.overlay_is_open(id) {
            self.overlay_dismiss_now(id, dismiss_reason::PROGRAMMATIC);
            return;
        }
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        self.store.set(
            slot,
            PropertyId(prop::OPEN),
            StateMask::BASE,
            Value::Fixed([1, 0, 0, 0]),
        );
        self.overlays_sync();
    }

    /// `dismiss`: closes the overlay the node lies in.
    pub(super) fn overlay_dismiss_enclosing(&mut self, node: u32) {
        if let Some(root) = self.root_of(node).filter(|r| self.overlay_is_open(*r)) {
            self.overlay_dismiss_now(root, dismiss_reason::PROGRAMMATIC);
        }
    }

    /// The `overlay_trigger` instances follow their overlay's state (`expanded`).
    fn overlay_triggers_follow(&mut self) {
        for i in self.instances_with("overlay_trigger") {
            self.behavior_states(i);
        }
    }

    /// Whether a toast's live region is set by the app (spec 16.5: set properties override
    /// the defaults of the kind).
    pub(super) fn overlay_live_set(&self, id: u32) -> bool {
        self.nodes
            .slot(NodeId(id))
            .is_some_and(|s| self.overlay_set(s, prop::LIVE_REGION))
    }

    /// Layout input for the open overlays, in opening order.
    pub(super) fn overlay_roots(&self) -> Vec<OverlayRoot> {
        let mut out = Vec::new();
        for &id in &self.overlays.open {
            let (Some(slot), Some(owner)) =
                (self.nodes.slot(NodeId(id)), self.overlay_shown_in(id))
            else {
                continue;
            };
            let (size, scale) = self.window_metrics.get(&owner).copied().unwrap_or_else(|| {
                let w = self
                    .nodes
                    .slot(NodeId(owner))
                    .map_or([0; 4], |s| self.words(s, prop::WINDOW_SIZE));
                ([f32::from_bits(w[0]), f32::from_bits(w[1])], 1.0)
            });
            let area = Rect {
                x: 0.0,
                y: 0.0,
                width: size[0].max(0.0),
                height: size[1].max(0.0),
            };
            let f = |w: u32| {
                let v = f32::from_bits(w);
                if v.is_finite() { v } else { 0.0 }
            };
            let offset = self.words(slot, prop::PLACEMENT_OFFSET);
            let rect = self.words(slot, prop::ANCHOR_RECT);
            let anchor_node = self.words(slot, prop::ANCHOR)[0];
            let explicit = self.overlay_set(slot, prop::PLACEMENT);
            let mut which = self.words(slot, prop::PLACEMENT)[0];
            let mut anchor = if anchor_node != 0 && self.nodes.slot(NodeId(anchor_node)).is_some() {
                Anchor::Node(anchor_node)
            } else {
                Anchor::Rect(Rect {
                    x: f(rect[0]),
                    y: f(rect[1]),
                    width: f(rect[2]).max(0.0),
                    height: f(rect[3]).max(0.0),
                })
            };
            let no_anchor = anchor_node == 0 && rect.iter().all(|&w| f(w) == 0.0);
            // spec 16.5: dialogs centered, toasts at the bottom, sheets at the top, menus
            // without an anchor at the pointer
            if !explicit {
                let kind = self.overlay_kind(slot);
                match kind {
                    overlay_kind::DIALOG => {
                        anchor = Anchor::Rect(area);
                        which = placement::CENTER;
                    }
                    overlay_kind::TOAST | overlay_kind::SHEET => {
                        let bottom = kind == overlay_kind::TOAST;
                        anchor = Anchor::Rect(Rect {
                            x: 0.0,
                            y: if bottom { area.height } else { 0.0 },
                            width: area.width,
                            height: 0.0,
                        });
                        which = if bottom {
                            placement::TOP
                        } else {
                            placement::BOTTOM
                        };
                    }
                    overlay_kind::MENU if no_anchor => which = placement::CURSOR,
                    _ => {}
                }
            }
            if which == placement::CURSOR {
                let at = self.overlays.cursor.get(&id).copied().unwrap_or([0.0; 2]);
                anchor = Anchor::Rect(Rect {
                    x: at[0],
                    y: at[1],
                    width: 0.0,
                    height: 0.0,
                });
            }
            out.push(OverlayRoot {
                root: id,
                scale,
                anchor,
                placement: which,
                // the property holds the cross axis first (spec 07: the default 0,4 keeps
                // 4 px between anchor and overlay)
                offset: [f(offset[1]), f(offset[0])],
                flip: self.words(slot, prop::FLIP)[0] != 0,
                match_width: self.words(slot, prop::MATCH_ANCHOR_WIDTH)[0] != 0,
                area,
            });
        }
        out
    }

    /// The scrim of a modal overlay, drawn over the window below it (spec 16.5).
    pub(super) fn overlay_scrim(&self, id: u32, size: [f32; 2]) -> Option<Item> {
        // a closed overlay in its exit animation no longer blocks the window: no scrim
        if !self.overlay_is_open(id) || !self.overlay_modal(id) {
            return None;
        }
        let slot = self.nodes.slot(NodeId(id))?;
        let color = self.words(slot, prop::SCRIM_COLOR).map(|v| {
            let v = f32::from_bits(v);
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        (color[3] > 0.0).then(|| {
            Item::Fill(
                Shape {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: size[0],
                        height: size[1],
                    },
                    radii: [[0.0; 2]; 4],
                },
                color,
            )
        })
    }

    /// Whether a node is an overlay root (for the walk up to a window).
    pub(super) fn is_overlay(&self, slot: Slot) -> bool {
        self.nodes.node_type(slot) == Some(NodeType::Overlay)
    }
}
