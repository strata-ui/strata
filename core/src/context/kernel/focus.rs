//! Focus and keyboard (spec 13.3, 13.4, 08.5): the focused node per window, the states
//! `focus`, `focus_visible` and `focus_within`, `FOCUS`, focus by click, and key presses from
//! `HOST_KEY` through shortcuts, focus navigation, triggering and `KEY_DOWN`/`KEY_UP`.

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::Event;
use crate::nodes::{IdMap, IdSet, Slot};
use crate::parser::{Batch, Record};
use crate::platform::KeyReport;
use crate::schema::enums::{
    activate_source, display, event_mask, focus_reason, focus_scope, focusable, layout_direction,
    modifiers, platform, state_mask,
};
use crate::schema::{NodeId, NodeType, event_type, prop};
use crate::style::Value;

/// Logical keys used by the kernel (spec 04.5).
pub(super) mod key {
    pub(in crate::context::kernel) const ENTER: u32 = 0x0011_0000;
    pub(super) const TAB: u32 = 0x0011_0001;
    pub(in crate::context::kernel) const BACKSPACE: u32 = 0x0011_0002;
    pub(super) const ESCAPE: u32 = 0x0011_0003;
    pub(in crate::context::kernel) const DELETE: u32 = 0x0011_0004;
    pub(in crate::context::kernel) const HOME: u32 = 0x0011_0006;
    pub(in crate::context::kernel) const END: u32 = 0x0011_0007;
    pub(in crate::context::kernel) const PAGE_UP: u32 = 0x0011_0008;
    pub(in crate::context::kernel) const PAGE_DOWN: u32 = 0x0011_0009;
    pub(in crate::context::kernel) const SPACE_NAMED: u32 = 0x0011_000A;
    pub(in crate::context::kernel) const LEFT: u32 = 0x0011_000C;
    pub(in crate::context::kernel) const RIGHT: u32 = 0x0011_000D;
    pub(in crate::context::kernel) const UP: u32 = 0x0011_000E;
    pub(in crate::context::kernel) const DOWN: u32 = 0x0011_000F;
    pub(in crate::context::kernel) const SPACE: u32 = 0x20;
    pub(in crate::context::kernel) const CONTEXT_MENU: u32 = 0x0011_0018;
    pub(in crate::context::kernel) const F10: u32 = 0x0011_0109;
}

/// `HOST_KEY` `b` bit 31: pressed (else released).
const PRESSED: u32 = 1 << 31;

/// How long Enter or Space keeps `pressed` on (spec 07.2).
const KEY_PRESS_MS: f64 = 100.0;

/// The modifiers shortcuts compare (spec 13.4); lock keys do not count.
const CHORD_MODIFIERS: u32 = modifiers::SHIFT | modifiers::CTRL | modifiers::ALT | modifiers::META;

/// Focus state of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct FocusState {
    /// The focused node of each window, and whether its ring shows.
    focused: IdMap<u32, (u32, bool)>,
    /// The link span focused inside the focused `text` node of a window (spec 12.4).
    link: IdMap<u32, u32>,
    /// The window that receives keyboard input (spec 13.3).
    active: Option<u32>,
    /// The most recently focused member of each `group` scope.
    group_member: IdMap<u32, u32>,
    /// Keys whose `KEY_DOWN` was delivered, by physical code when known (the logical key
    /// can change between press and release, Shift+1), with the node that got it.
    down: IdMap<u64, u32>,
    /// Nodes `pressed` by Enter or Space until a clock time.
    key_pressed: Vec<(u32, f64)>,
    /// The nodes with `focus_within` set for each window's focus.
    within: IdMap<u32, Vec<u32>>,
    /// Nodes with a non-empty `shortcut`, so key presses do not walk the tree.
    shortcuts: IdSet<u32>,
}

impl FocusState {
    /// Whether frames must keep coming (a `pressed` from Enter or Space ends on time).
    pub(super) fn timed(&self) -> bool {
        !self.key_pressed.is_empty()
    }
}

/// The key of the `down` map.
fn pairing(logical: u32, physical: u32) -> u64 {
    if physical == 0 {
        u64::from(logical)
    } else {
        (1 << 32) | u64::from(physical)
    }
}

impl Kernel {
    /// The `focusable` mode of a node: `input` defaults to `tab` (spec 13.3).
    pub(super) fn focus_mode(&self, slot: Slot) -> u32 {
        let set = self.store.own(
            slot,
            crate::schema::PropertyId(prop::FOCUSABLE),
            crate::schema::StateMask::BASE,
        );
        match set {
            Some(Value::Fixed(w)) => w[0],
            _ if self.nodes.node_type(slot) == Some(NodeType::Input) => focusable::TAB,
            _ => self.words(slot, prop::FOCUSABLE)[0],
        }
    }

    /// The window a node is attached to, or `None`.
    pub(super) fn window_of_slot(&self, slot: Slot) -> Option<u32> {
        let mut cur = Some(slot);
        while let Some(s) = cur {
            if self.nodes.node_type(s) == Some(NodeType::Window) {
                return Some(self.nodes.id(s).0);
            }
            // an open overlay belongs to its owner window (spec 16.5)
            if self.is_overlay(s) {
                return self.overlay_owner(self.nodes.id(s).0);
            }
            cur = self.nodes.parent(s);
        }
        None
    }

    /// Visible: `visible` and no `display none` on the node and its ancestors.
    fn on_screen(&self, slot: Slot) -> bool {
        let mut cur = Some(slot);
        while let Some(s) = cur {
            if self.words(s, prop::VISIBLE)[0] == 0
                || self.words(s, prop::DISPLAY)[0] == display::NONE
            {
                return false;
            }
            cur = self.nodes.parent(s);
        }
        true
    }

    /// Focusable (spec 13.3): `focusable` not `none`, visible, enabled and attached.
    pub(super) fn can_focus(&self, id: u32) -> bool {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return false;
        };
        self.focus_mode(slot) != focusable::NONE
            && self.on_screen(slot)
            && self.state(slot).0 & state_mask::DISABLED == 0
            // spec 16.5: nothing below a modal overlay takes focus
            && self
                .window_of_slot(slot)
                .is_some_and(|w| !self.blocked_by_modal(w, id))
    }

    /// Whether the links of `node` can take focus (spec 12.4): the node is visible, enabled,
    /// attached and not below a modal overlay, as for a focusable node.
    pub(super) fn links_reachable(&self, node: u32) -> bool {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return false;
        };
        self.on_screen(slot)
            && self.state(slot).0 & state_mask::DISABLED == 0
            && self
                .window_of_slot(slot)
                .is_some_and(|w| !self.blocked_by_modal(w, node))
    }

    /// Whether link span `span` of the `text` node `node` can take focus (spec 12.4).
    pub(super) fn can_focus_link(&self, node: u32, span: u32) -> bool {
        self.links_reachable(node) && self.links_of(node).contains(&span)
    }

    /// Whether the focus `window` keeps on `node` is valid: the node can take focus, or the
    /// link focused inside it can.
    fn focus_valid(&self, window: u32, node: u32) -> bool {
        match self.focus.link.get(&window) {
            Some(&span) => self.can_focus_link(node, span),
            None => self.can_focus(node),
        }
    }

    /// The link span focused in `window` (spec 12.4), if any.
    pub(super) fn focused_link(&self, window: u32) -> Option<u32> {
        self.focus.link.get(&window).copied()
    }

    /// Sets or clears a focus state bit on one node.
    fn focus_bit(&mut self, id: u32, bit: u32, on: bool) {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return;
        };
        let index = slot.index();
        if self.states.len() <= index {
            self.states
                .resize(index + 1, crate::schema::StateMask::BASE);
        }
        let old = self.states[index].0;
        let new = if on { old | bit } else { old & !bit };
        if new != old {
            self.states[index] = crate::schema::StateMask(new);
            self.layout_touch(slot, None);
        }
    }

    /// The node and its ancestors.
    fn ancestors(&self, id: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut cur = self.nodes.slot(NodeId(id));
        while let Some(s) = cur {
            out.push(self.nodes.id(s).0);
            cur = self.nodes.parent(s);
        }
        out
    }

    fn focus_event(&mut self, ty: u16, node: u32, reason: u32, visible: bool) {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return;
        };
        if self.words(slot, prop::EVENTS)[0] & event_mask::FOCUS == 0 {
            return;
        }
        let mut e = Event::new(ty);
        e.node = node;
        e.node_bound = true;
        if ty == event_type::FOCUS {
            e.sub = u16::from(visible);
            e.a = reason;
        }
        self.events.push(e);
    }

    /// Moves the focus of `window` to `node` (spec 13.3): `BLUR` and `FOCUS`, the state bits,
    /// and the member memory of `group` scopes.
    pub(super) fn set_focus(&mut self, window: u32, node: u32, reason: u32, ring: bool) {
        let is_input = self
            .nodes
            .slot(NodeId(node))
            .and_then(|s| self.nodes.node_type(s))
            == Some(NodeType::Input);
        let visible = ring || is_input;
        // the node itself takes focus, not a link inside it
        self.focus.link.remove(&window);
        let old = self.focus.focused.get(&window).copied();
        if old.map(|(n, _)| n) == Some(node) {
            if old.map(|(_, v)| v) != Some(visible) {
                self.focus.focused.insert(window, (node, visible));
                self.focus_bit(node, state_mask::FOCUS_VISIBLE, visible);
            }
            return;
        }
        if old.is_some() {
            self.blur_window(window, true);
        }
        self.focus.focused.insert(window, (node, visible));
        self.focus_bit(node, state_mask::FOCUS, true);
        self.focus_bit(node, state_mask::FOCUS_VISIBLE, visible);
        let within = self.ancestors(node);
        for &a in &within {
            self.focus_bit(a, state_mask::FOCUS_WITHIN, true);
            if let Some(slot) = self.nodes.slot(NodeId(a))
                && a != node
                && self.words(slot, prop::FOCUS_SCOPE)[0] == focus_scope::GROUP
            {
                self.focus.group_member.insert(a, node);
            }
        }
        self.focus.within.insert(window, within);
        self.focus_event(event_type::FOCUS, node, reason, visible);
        self.input_focused(node, reason == focus_reason::KEYBOARD);
    }

    /// Takes the focus of `window` away: the state bits of the node and its former
    /// ancestors, and `BLUR` when `event` (not for destroyed nodes).
    pub(super) fn blur_window(&mut self, window: u32, event: bool) {
        let Some((node, _)) = self.focus.focused.get(&window).copied() else {
            return;
        };
        // a composition ends with the focus
        self.ime_cancel(node);
        self.focus.focused.remove(&window);
        self.focus.link.remove(&window);
        self.focus_bit(node, state_mask::FOCUS, false);
        self.focus_bit(node, state_mask::FOCUS_VISIBLE, false);
        for a in self.focus.within.remove(&window).unwrap_or_default() {
            self.focus_bit(a, state_mask::FOCUS_WITHIN, false);
        }
        if event {
            self.focus_event(event_type::BLUR, node, 0, false);
        }
    }

    /// Drops focus that is no longer valid (spec 13.3): the node was destroyed, moved to
    /// another window, hidden or disabled.
    fn validate_focus(&mut self) {
        if self.focus.focused.is_empty() {
            return;
        }
        let mut windows: Vec<u32> = self.focus.focused.keys().copied().collect();
        windows.sort_unstable();
        for w in windows {
            let Some((node, _)) = self.focus.focused.get(&w).copied() else {
                continue;
            };
            let alive = self.nodes.slot(NodeId(node));
            let here = alive.is_some_and(|s| self.window_of_slot(s) == Some(w));
            if here && self.focus_valid(w, node) {
                continue;
            }
            // spec 12.4: a focused link that is gone leaves the focus on its text when the
            // text is a stop of its own
            if here && self.focus.link.contains_key(&w) && self.can_focus(node) {
                self.focus.link.remove(&w);
                continue;
            }
            self.blur_window(w, alive.is_some());
        }
    }

    /// The active window (keys go there).
    pub(super) fn active_window(&self) -> Option<u32> {
        self.focus.active
    }

    /// The node a window keeps focus on, active or not.
    pub(super) fn focus_of_window(&self, window: u32) -> Option<u32> {
        self.focus.focused.get(&window).map(|(n, _)| *n)
    }

    /// The focused node of the active window, if it is still focusable there.
    pub(super) fn focused_now(&self) -> Option<(u32, u32, bool)> {
        let window = self.focus.active?;
        let (node, visible) = self.focus.focused.get(&window).copied()?;
        let here = self
            .nodes
            .slot(NodeId(node))
            .is_some_and(|s| self.window_of_slot(s) == Some(window));
        (here && self.focus_valid(window, node)).then_some((window, node, visible))
    }

    /// `FOCUS` (spec 06.7): an unfocusable node is a warning and changes nothing.
    pub(super) fn focus_command(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        let window = self.window_of_slot(slot);
        match window {
            Some(window) if self.can_focus(r.node) => {
                self.set_focus(window, r.node, focus_reason::PROGRAMMATIC, r.b == 1);
                Ok(())
            }
            _ => {
                let mut d = diag(
                    D::InvalidValue,
                    r.node,
                    format!(
                        "node {}: not focusable (focusable, visible, enabled, attached)",
                        r.node
                    ),
                );
                d.warning = true;
                Err(d)
            }
        }
    }

    /// A pointer press focuses the deepest focusable node on its path (spec 13.3); presses
    /// elsewhere leave focus alone.
    pub(super) fn focus_on_press(&mut self, window: u32, path: &[u32]) {
        if let Some(&node) = path.iter().find(|&&n| self.can_focus(n)) {
            self.set_focus(window, node, focus_reason::POINTER, false);
        }
    }

    /// A window was activated or deactivated: activation restores its last focus (spec
    /// 13.3).
    pub(super) fn window_activated(&mut self, window: u32, active: bool) {
        if !active {
            // a composition does not outlive the window's activation
            if let Some(node) = self.focused_node(window) {
                self.ime_cancel(node);
            }
            if self.focus.active == Some(window) {
                self.focus.active = None;
            }
            self.overlays_window_blur(window);
            return;
        }
        self.focus.active = Some(window);
        if let Some((node, visible)) = self.focus.focused.get(&window).copied()
            && self.focus_valid(window, node)
        {
            self.focus_event(
                event_type::FOCUS,
                node,
                focus_reason::WINDOW_ACTIVATION,
                visible,
            );
        }
    }

    /// Forgets a destroyed node.
    pub(super) fn focus_removed(&mut self, id: u32) {
        let windows: Vec<u32> = self
            .focus
            .focused
            .iter()
            .filter(|(w, (n, _))| **w == id || *n == id)
            .map(|(w, _)| *w)
            .collect();
        for w in windows {
            self.blur_window(w, false);
        }
        self.focus.shortcuts.remove(&id);
        self.focus.group_member.retain(|g, m| *g != id && *m != id);
        self.focus.down.retain(|_, n| *n != id);
        self.focus.within.remove(&id);
        self.focus.link.remove(&id);
        self.focus.key_pressed.retain(|(n, _)| *n != id);
        if self.focus.active == Some(id) {
            self.focus.active = None;
        }
    }

    /// The focus state, for a `STRICT` snapshot.
    pub(super) fn focus_snapshot(&self) -> FocusState {
        self.focus.clone()
    }

    /// Restores a `STRICT` snapshot.
    pub(super) fn focus_restore(&mut self, saved: FocusState) {
        self.focus = saved;
    }

    /// Ends the `pressed` state that Enter or Space set (spec 07.2).
    pub fn tick_input(&mut self) {
        self.validate_focus();
        self.tick_caret();
        self.tick_tooltips();
        if self.focus.key_pressed.is_empty() {
            return;
        }
        let now = self.now_ms();
        let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.focus.key_pressed)
            .into_iter()
            .partition(|(_, until)| *until <= now);
        self.focus.key_pressed = keep;
        for (node, _) in done {
            // a newer Enter (auto-repeat) or a pointer still holds it
            let still = self.focus.key_pressed.iter().any(|(n, _)| *n == node)
                || self.pointers.values().any(|p| p.pressed.contains(&node));
            if !still {
                self.focus_bit(node, state_mask::PRESSED, false);
            }
        }
    }

    /// `HOST_KEY` (spec 06.11, 27.1): a key event forwarded to a window.
    pub(super) fn host_key(&mut self, _batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if self.nodes.node_type(slot) != Some(NodeType::Window) {
            return Err(diag(
                D::WrongNodeType,
                r.node,
                format!("node {}: HOST_KEY needs a window", r.node),
            ));
        }
        let mods = r.b & !PRESSED;
        let physical = r.v_u32(0);
        self.key_input(
            r.node,
            KeyReport {
                logical: r.a,
                physical,
                location: r.v_u32(1),
                modifiers: mods,
                pressed: r.b & PRESSED != 0,
                repeat: false,
            },
        );
        Ok(())
    }

    /// A key event of a window, from `HOST_KEY` or the platform (spec 08.5).
    pub(super) fn key_input(&mut self, window: u32, k: KeyReport) {
        // spec 16.5: an overlay the app closed takes no more input
        self.overlays_sync();
        self.activated_by_input(window);
        self.validate_focus();
        let codes = [k.physical, k.location];
        if !k.pressed {
            if let Some(node) = self.focus.down.remove(&pairing(k.logical, k.physical)) {
                self.key_event(
                    event_type::KEY_UP,
                    node,
                    k.logical,
                    k.modifiers,
                    codes,
                    false,
                );
            }
            return;
        }
        // spec 13.5: Escape cancels a drag before anything else sees it
        if k.logical == key::ESCAPE && self.dnd_escape() {
            return;
        }
        self.key_down(window, k.logical, k.modifiers, codes, k.repeat);
    }

    /// Spec 08.5: the stages a key press passes; the first that consumes it ends it.
    fn key_down(&mut self, window: u32, logical: u32, mods: u32, codes: [u32; 2], repeat: bool) {
        // a space waiting to be dropped belongs to the key before this one only
        self.menu_swallow_space(false);
        let focused = self.focused_in(window);
        // stage 1: a composition takes every key (spec 08.5); the IME reports its result
        if focused.is_some_and(|n| self.input_composing(n)) {
            return;
        }
        // stage 2: the focused input edits (stage 3, native menus, comes later)
        if let Some(node) = focused
            && self.input_key(node, logical, mods)
        {
            return;
        }
        // a focused template instance's behaviors take their keys like an input does
        if let Some(node) = focused.and_then(|f| self.owning_instance(f))
            && self.behavior_key(node, logical, mods)
        {
            return;
        }
        // the context menu key and Shift+F10 ask for a context menu at the focused node
        // (spec 13.2)
        if logical == key::CONTEXT_MENU
            || (logical == key::F10 && mods & CHORD_MODIFIERS == modifiers::SHIFT)
        {
            let path = focused.map(|f| self.ancestors(f)).unwrap_or_default();
            let at = focused
                .and_then(|f| self.layout.get().and_then(Option::as_ref)?.rect(f))
                .map_or([0.0; 2], |r| [r.x, r.y + r.height]);
            if self.context_menu_request(window, &path, at, 1) {
                return;
            }
        }
        // a menu's arrow keys: the right arrow opens a submenu, the left one closes it
        if self.menu_key(focused, logical) {
            return;
        }
        // stage 4: shortcuts
        if let Some(node) = self.shortcut_target(window, focused, logical, mods, codes[0]) {
            self.activate(node, activate_source::SHORTCUT);
            return;
        }
        // stage 5: focus navigation
        if self.navigate(window, focused, logical, mods) {
            return;
        }
        // stage 6: Enter and Space trigger activatable nodes; Enter triggers a focused link
        // (spec 12.4)
        let plain = mods & CHORD_MODIFIERS == 0;
        if plain
            && logical == key::ENTER
            && let Some(node) = focused
            && let Some(span) = self.focused_link(window)
        {
            self.activate_link(node, span, activate_source::KEYBOARD);
            return;
        }
        if plain
            && matches!(logical, key::ENTER | key::SPACE | key::SPACE_NAMED)
            && let Some(node) = focused
            && let Some(s) = self.nodes.slot(NodeId(node))
            && self.words(s, prop::ACTIVATABLE)[0] != 0
        {
            // Space on a menu entry: its committed space is no text for the input focus goes
            // back to
            let menu_space = logical != key::ENTER && self.is_menu_row(node);
            self.activate(node, activate_source::KEYBOARD);
            self.menu_swallow_space(menu_space);
            self.focus_bit(node, state_mask::PRESSED, true);
            let until = self.now_ms() + KEY_PRESS_MS;
            self.focus.key_pressed.push((node, until));
            return;
        }
        // stage 6: Escape closes the topmost overlay with `dismiss escape` (spec 16.5)
        if plain && logical == key::ESCAPE && self.overlays_escape(window) {
            return;
        }
        // stage 7: the window's default and cancel buttons
        if plain && matches!(logical, key::ENTER | key::ESCAPE) {
            let p = if logical == key::ENTER {
                prop::DEFAULT_BUTTON
            } else {
                prop::CANCEL_BUTTON
            };
            let button = self
                .nodes
                .slot(NodeId(window))
                .map_or(0, |s| self.words(s, p)[0]);
            if button != 0 && self.enabled_in(window, button) {
                self.activate(button, activate_source::KEYBOARD);
                return;
            }
        }
        // stage 8: KEY_DOWN to the focused node or its nearest ancestor that asks for keys
        let start = focused.unwrap_or(window);
        let target = self.ancestors(start).into_iter().find(|&n| {
            self.nodes
                .slot(NodeId(n))
                .is_some_and(|s| self.words(s, prop::EVENTS)[0] & event_mask::KEYS != 0)
        });
        if let Some(node) = target {
            self.focus.down.insert(pairing(logical, codes[0]), node);
            self.key_event(event_type::KEY_DOWN, node, logical, mods, codes, repeat);
        } else {
            // nobody asked for the key: scroll keys move the nearest scroll area (spec 11);
            // a forwarded surface hands the rest back to its host (spec 19.2)
            let scrolled = (plain || mods == modifiers::SHIFT)
                && self.scroll_key(window, focused, logical, mods);
            if !scrolled && self.forwarded(window) {
                self.key_unhandled(window, logical, mods, codes);
            }
        }
    }

    fn key_event(
        &mut self,
        ty: u16,
        node: u32,
        logical: u32,
        mods: u32,
        codes: [u32; 2],
        repeat: bool,
    ) {
        let mut e = Event::new(ty);
        // KEY_DOWN sub 1: an auto-repeat (spec 08.6)
        e.sub = u16::from(repeat);
        e.node = node;
        e.node_bound = true;
        e.a = logical;
        e.b = mods;
        e.v = [codes[0], codes[1], 0, 0];
        self.events.push(e);
    }

    /// `ACTIVATE` from `source` (assistive technology, agents).
    pub(super) fn activate_from(&mut self, node: u32, source: u32) {
        self.activate(node, source);
    }

    /// `ACTIVATE` for link span `span` of the text `node` (spec 12.4: `b` = span index).
    pub(super) fn activate_link(&mut self, node: u32, span: u32, source: u32) {
        let mut e = Event::new(event_type::ACTIVATE);
        e.node = node;
        e.node_bound = true;
        e.a = source;
        e.b = span;
        self.events.push(e);
    }

    /// Moves the focus of `window` to link span `span` of the text `node` (spec 12.4): the
    /// node holds the focus (`FOCUS` when it did not have it before, none when focus moves
    /// between its links) and the link is remembered.
    pub(super) fn focus_link(
        &mut self,
        window: u32,
        node: u32,
        span: u32,
        reason: u32,
        ring: bool,
    ) {
        match self.focus.focused.get(&window).copied() {
            Some((n, visible)) if n == node => {
                if ring && !visible {
                    self.focus.focused.insert(window, (node, true));
                    self.focus_bit(node, state_mask::FOCUS_VISIBLE, true);
                }
            }
            _ => self.set_focus(window, node, reason, ring),
        }
        self.focus.link.insert(window, span);
    }

    /// Focuses a tab stop: a node, or a link inside a `text` node.
    pub(super) fn focus_stop(
        &mut self,
        window: u32,
        (node, span): (u32, Option<u32>),
        reason: u32,
        ring: bool,
    ) {
        match span {
            Some(span) => self.focus_link(window, node, span, reason, ring),
            None => self.set_focus(window, node, reason, ring),
        }
    }

    /// Focus moved by the core on request (assistive technology), with the ring.
    pub(super) fn focus_programmatic(&mut self, window: u32, node: u32, reason: u32) {
        self.set_focus(window, node, reason, true);
    }

    fn activate(&mut self, node: u32, source: u32) {
        // a row of a menu the core shows acts on its item instead (spec 17.4)
        if self.menu_row_activated(node) {
            return;
        }
        let mut e = Event::new(event_type::ACTIVATE);
        e.node = node;
        e.node_bound = true;
        e.a = source;
        self.events.push(e);
        // behaviors of a template instance act on it (spec 21.3)
        self.behavior_activated(node);
    }

    /// Visible, enabled and in `window` (spec 13.4).
    fn enabled_in(&self, window: u32, node: u32) -> bool {
        self.nodes.slot(NodeId(node)).is_some_and(|s| {
            self.on_screen(s)
                && self.state(s).0 & state_mask::DISABLED == 0
                && self.window_of_slot(s) == Some(window)
                && !self.blocked_by_modal(window, node)
        })
    }

    /// `primary` is Cmd on macOS and iOS, Ctrl elsewhere (spec 04.4 `KeyChordList`).
    fn resolve_primary(&self, mods: u32) -> u32 {
        if mods & modifiers::PRIMARY == 0 {
            return mods;
        }
        let apple = matches!(self.info.platform, platform::MACOS | platform::IOS);
        let real = if apple {
            modifiers::META
        } else {
            modifiers::CTRL
        };
        (mods & !modifiers::PRIMARY) | real
    }

    /// Spec 13.4: the node whose `shortcut` matches, first on the focus path, then the other
    /// visible, enabled nodes of the window in tree order.
    fn shortcut_target(
        &self,
        window: u32,
        focused: Option<u32>,
        logical: u32,
        mods: u32,
        physical: u32,
    ) -> Option<u32> {
        if self.focus.shortcuts.is_empty() {
            return None;
        }
        // the nodes with shortcuts: those on the focus path first, the rest in tree order
        let path = focused.map(|f| self.ancestors(f)).unwrap_or_default();
        let mut order: Vec<u32> = path
            .iter()
            .copied()
            .filter(|n| self.focus.shortcuts.contains(n))
            .collect();
        let mut rest: Vec<(Vec<usize>, u32)> = self
            .focus
            .shortcuts
            .iter()
            .copied()
            .filter(|n| !path.contains(n))
            .map(|n| (self.tree_position(n), n))
            .collect();
        rest.sort();
        order.extend(rest.into_iter().map(|(_, n)| n));
        let pressed = mods & CHORD_MODIFIERS;
        let by_key = order.iter().copied().find(|&n| {
            self.chords(n).iter().any(|&(k, m)| {
                chord_matches(
                    k,
                    self.resolve_primary(m) & CHORD_MODIFIERS,
                    logical,
                    pressed,
                )
            }) && self.enabled_in(window, n)
        });
        if by_key.is_some() {
            return by_key;
        }
        // non-Latin layouts: the US-layout letter of the physical key (spec 13.4); not for
        // Latin letters (AZERTY's A is the US Q) nor AltGr, which arrives as Ctrl+Alt
        let latin_key = (u32::from(b'a')..=u32::from(b'z')).contains(&logical);
        let alt_gr = mods & (modifiers::CTRL | modifiers::ALT) == modifiers::CTRL | modifiers::ALT;
        if latin_key || alt_gr {
            return None;
        }
        let latin = us_letter(physical)?;
        order.into_iter().find(|&n| {
            self.chords(n).iter().any(|&(k, m)| {
                (u32::from(b'a')..=u32::from(b'z')).contains(&k)
                    && chord_matches(k, self.resolve_primary(m) & CHORD_MODIFIERS, latin, pressed)
            }) && self.enabled_in(window, n)
        })
    }

    /// The chords of a node's `shortcut` (spec 04.4 `KeyChordList`).
    fn chords(&self, node: u32) -> Vec<(u32, u32)> {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return Vec::new();
        };
        let Some(Value::Data(bytes)) = self.store.own(
            slot,
            crate::schema::PropertyId(prop::SHORTCUT),
            crate::schema::StateMask::BASE,
        ) else {
            return Vec::new();
        };
        let word = |at: usize| {
            bytes
                .get(at..at + 4)
                .and_then(|b| b.try_into().ok())
                .map_or(0, u32::from_le_bytes)
        };
        let count = usize::try_from(word(0)).unwrap_or(0);
        (0..count)
            .take_while(|i| 4 + 8 * i + 8 <= bytes.len())
            .map(|i| (word(4 + 8 * i), word(8 + 8 * i)))
            .collect()
    }

    /// Sibling positions from the root down to `node`, which sort in tree order.
    fn tree_position(&self, node: u32) -> Vec<usize> {
        let mut out = Vec::new();
        let mut cur = self.nodes.slot(NodeId(node));
        while let Some(s) = cur {
            let parent = self.nodes.parent(s);
            let index = parent.map_or(0, |p| {
                self.nodes.children(p).position(|c| c == s).unwrap_or(0)
            });
            out.push(index);
            cur = parent;
        }
        out.reverse();
        out
    }

    /// Keeps the index of nodes with shortcuts current after `shortcut` was set or reset.
    pub(super) fn shortcut_index(&mut self, node: u32) {
        if self.chords(node).is_empty() {
            self.focus.shortcuts.remove(&node);
        } else {
            self.focus.shortcuts.insert(node);
        }
    }

    /// The subtree of `root` in tree order (depth first, children in order), iteratively.
    fn tree_order(&self, root: u32, out: &mut Vec<u32>) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            out.push(id);
            if let Some(slot) = self.nodes.slot(NodeId(id)) {
                let kids: Vec<u32> = self
                    .nodes
                    .children(slot)
                    .map(|c| self.nodes.id(c).0)
                    .collect();
                stack.extend(kids.into_iter().rev());
            }
        }
    }

    /// Spec 13.3 focus navigation: Tab and Shift+Tab between tab stops, arrows, Home and End
    /// inside `group` scopes. True when the key was used.
    fn navigate(&mut self, window: u32, focused: Option<u32>, logical: u32, mods: u32) -> bool {
        let others = mods & (modifiers::CTRL | modifiers::ALT | modifiers::META);
        if others != 0 {
            return false;
        }
        let back = mods & modifiers::SHIFT != 0;
        // spec 13.3: a navigation key shows the ring again after a click
        let nav = matches!(
            logical,
            key::TAB | key::LEFT | key::RIGHT | key::UP | key::DOWN | key::HOME | key::END
        );
        if nav
            && let Some(node) = focused
            && self.focus.focused.get(&window).is_some_and(|(_, v)| !v)
        {
            self.focus.focused.insert(window, (node, true));
            self.focus_bit(node, state_mask::FOCUS_VISIBLE, true);
        }
        if logical == key::TAB {
            match self.next_stop_wrap(window, focused, back) {
                // spec 19.3: the root of an embedded surface does not wrap; focus leaves it
                Some((_, true)) if self.surface(window).is_some() => {
                    self.focus_exit(window, back);
                }
                Some((next, _)) => self.focus_stop(window, next, focus_reason::KEYBOARD, true),
                // a surface without tab stops hands Tab straight back to its host
                None if self.surface(window).is_some() => self.focus_exit(window, back),
                None => {}
            }
            // Tab is consumed even when there is nowhere to go
            return true;
        }
        if back {
            return false;
        }
        let Some(current) = focused else {
            return false;
        };
        let Some(group) = self.group_of(current) else {
            return false;
        };
        let members = self.group_members(group);
        let Some(at) = members.iter().position(|&m| m == current) else {
            return false;
        };
        let rtl = self
            .nodes
            .slot(NodeId(group))
            .is_some_and(|s| self.words(s, prop::LAYOUT_DIRECTION)[0] == layout_direction::RTL);
        let (forward, backward) = if rtl {
            (key::LEFT, key::RIGHT)
        } else {
            (key::RIGHT, key::LEFT)
        };
        let target = match logical {
            k if k == forward || k == key::DOWN => members.get(at + 1),
            k if k == backward || k == key::UP => at.checked_sub(1).and_then(|i| members.get(i)),
            key::HOME => members.first(),
            key::END => members.last(),
            _ => return false,
        };
        if let Some(&next) = target {
            self.set_focus(window, next, focus_reason::KEYBOARD, true);
        }
        true
    }

    /// The nearest `group` scope above `node`.
    fn group_of(&self, node: u32) -> Option<u32> {
        self.ancestors(node).into_iter().skip(1).find(|&a| {
            self.nodes
                .slot(NodeId(a))
                .is_some_and(|s| self.words(s, prop::FOCUS_SCOPE)[0] == focus_scope::GROUP)
        })
    }

    /// Focusable members of a group in tree order.
    fn group_members(&self, group: u32) -> Vec<u32> {
        let mut all = Vec::new();
        self.tree_order(group, &mut all);
        all.into_iter()
            .filter(|&n| n != group && self.can_focus(n))
            .collect()
    }

    /// Spec 13.3 tab order: the stops of the scope Tab moves in (the nearest `contain`
    /// scope, else the window), by `tab_index`, ties in tree order; a `group` is one stop,
    /// the links of a `text` node are stops after the node (spec 12.4). A stop is a node and
    /// the link span inside it.
    pub(super) fn next_stop(
        &self,
        window: u32,
        focused: Option<u32>,
        back: bool,
    ) -> Option<(u32, Option<u32>)> {
        self.next_stop_wrap(window, focused, back).map(|(n, _)| n)
    }

    /// The node focused in `window`, active or not.
    pub(super) fn focused_node(&self, window: u32) -> Option<u32> {
        self.focus.focused.get(&window).map(|(n, _)| *n)
    }

    /// Keyboard input in a window makes it the active one (as a platform would report).
    pub(super) fn activated_by_input(&mut self, window: u32) {
        if self.focus.active != Some(window) {
            self.window_activated(window, true);
        }
    }

    /// Makes `window` the active one without restoring a focus (spec 19.3, `HOST_FOCUS`).
    pub(super) fn focus_window_only(&mut self, window: u32) {
        self.focus.active = Some(window);
    }

    /// The next tab stop, and whether the order wrapped around at the window's root.
    fn next_stop_wrap(
        &self,
        window: u32,
        focused: Option<u32>,
        back: bool,
    ) -> Option<((u32, Option<u32>), bool)> {
        // the link focused inside the focused node
        let focused_link = focused
            .filter(|&f| self.focused_node(window) == Some(f))
            .and_then(|_| self.focused_link(window));
        // a dialog contains Tab; focus in another overlay stays in it; a modal overlay takes
        // Tab even when nothing is focused (spec 16.5)
        let in_overlay = focused
            .and_then(|f| self.ancestors(f).last().copied())
            .filter(|&r| self.overlay_owner(r).is_some());
        let scope = focused
            .and_then(|f| {
                self.ancestors(f).into_iter().skip(1).find(|&a| {
                    self.overlay_contains_focus(a)
                        || self.nodes.slot(NodeId(a)).is_some_and(|s| {
                            self.words(s, prop::FOCUS_SCOPE)[0] == focus_scope::CONTAIN
                        })
                })
            })
            .or(in_overlay)
            .or_else(|| self.modal_overlay(window))
            .unwrap_or(window);
        // (tab_index, tree position, place inside the node, group or node, link span)
        let mut stops: Vec<(i32, usize, usize, u32, Option<u32>)> = Vec::new();
        let mut here: Option<(i32, usize, usize)> = None;
        let mut position = 0usize;
        let mut stack = vec![scope];
        while let Some(id) = stack.pop() {
            let Some(slot) = self.nodes.slot(NodeId(id)) else {
                continue;
            };
            position += 1;
            if Some(id) == focused {
                // a focused link comes after the node and its links before it
                let inside = focused_link
                    .and_then(|s| self.links_of(id).iter().position(|&l| l == s))
                    .map_or(0, |i| i + 1);
                here = Some((self.tab_index(slot), position, inside));
            }
            if id != scope {
                let scope_kind = self.words(slot, prop::FOCUS_SCOPE)[0];
                if scope_kind == focus_scope::GROUP {
                    let members = self.group_members(id);
                    if !members.is_empty() {
                        stops.push((self.tab_index(slot), position, 0, id, None));
                    }
                    if focused.is_some_and(|f| members.contains(&f)) {
                        here = Some((self.tab_index(slot), position, 0));
                    }
                    continue;
                }
                if self.focus_mode(slot) == focusable::TAB && self.can_focus(id) {
                    stops.push((self.tab_index(slot), position, 0, id, None));
                }
                // spec 12.4: each link of a text is a stop of its own
                if self.nodes.node_type(slot) == Some(NodeType::Text) {
                    let links = self.links_of(id);
                    if !links.is_empty() && self.links_reachable(id) {
                        let t = self.tab_index(slot);
                        stops.extend(
                            links
                                .into_iter()
                                .enumerate()
                                .map(|(i, s)| (t, position, i + 1, id, Some(s))),
                        );
                    }
                }
            }
            let kids: Vec<u32> = self
                .nodes
                .children(slot)
                .map(|c| self.nodes.id(c).0)
                .collect();
            stack.extend(kids.into_iter().rev());
        }
        stops.sort_unstable();
        if stops.is_empty() {
            return None;
        }
        let len = stops.len();
        // from the focused node's place in the order, also when it is no stop itself
        // (programmatic, or inside a nested group or scope)
        let (next, wrapped) = match (here, back) {
            (Some(key), false) => stops
                .iter()
                .position(|(t, p, i, _, _)| (*t, *p, *i) > key)
                .map_or((0, true), |i| (i, false)),
            (Some(key), true) => stops
                .iter()
                .rposition(|(t, p, i, _, _)| (*t, *p, *i) < key)
                .map_or((len - 1, true), |i| (i, false)),
            (None, false) => (0, false),
            (None, true) => (len - 1, false),
        };
        let &(_, _, _, stop, span) = stops.get(next)?;
        let stop = match span {
            Some(_) => (stop, span),
            None => (self.enter_group(stop), None),
        };
        Some((stop, wrapped && scope == window))
    }

    /// The node a tab stop focuses: a group's remembered member, else its `selected` member,
    /// else its first (spec 13.3).
    fn enter_group(&self, stop: u32) -> u32 {
        let members = self.group_members(stop);
        if members.is_empty() {
            return stop;
        }
        if let Some(&m) = self.focus.group_member.get(&stop)
            && members.contains(&m)
        {
            return m;
        }
        members
            .iter()
            .copied()
            .find(|&m| {
                self.nodes
                    .slot(NodeId(m))
                    .is_some_and(|s| self.words(s, prop::SELECTED)[0] != 0)
            })
            .unwrap_or(members[0])
    }

    fn tab_index(&self, slot: Slot) -> i32 {
        i32::from_ne_bytes(self.words(slot, prop::TAB_INDEX)[0].to_ne_bytes())
    }
}

/// Whether a shortcut chord matches a pressed key (spec 13.4): letters compare without case,
/// Shift only counts for letters, named keys and digits.
fn chord_matches(chord_key: u32, chord_mods: u32, key: u32, mods: u32) -> bool {
    let lower = |k: u32| {
        char::from_u32(k)
            .filter(char::is_ascii_uppercase)
            .map_or(k, |c| u32::from(c.to_ascii_lowercase()))
    };
    if lower(chord_key) != lower(key) {
        return false;
    }
    let shift_counts = key >= 0x0011_0000 || char::from_u32(key).is_some_and(char::is_alphanumeric);
    let mask = if shift_counts {
        CHORD_MODIFIERS
    } else {
        CHORD_MODIFIERS & !modifiers::SHIFT
    };
    chord_mods & mask == mods & mask
}

/// The lowercase Latin letter a USB HID keyboard usage has on the US layout (spec 13.4).
fn us_letter(physical: u32) -> Option<u32> {
    let usage = physical & 0xFFFF;
    (physical >> 16 == 0x07 && (0x04..=0x1D).contains(&usage)).then(|| u32::from(b'a') + usage - 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_match_by_key_and_modifiers() {
        let ctrl = modifiers::CTRL;
        assert!(chord_matches(u32::from(b'c'), ctrl, u32::from(b'c'), ctrl));
        assert!(chord_matches(u32::from(b'C'), ctrl, u32::from(b'c'), ctrl));
        assert!(!chord_matches(
            u32::from(b'c'),
            ctrl,
            u32::from(b'c'),
            ctrl | modifiers::SHIFT
        ));
        // for punctuation Shift is part of the produced character, not of the chord
        assert!(chord_matches(
            u32::from(b'+'),
            ctrl,
            u32::from(b'+'),
            ctrl | modifiers::SHIFT
        ));
        assert!(!chord_matches(u32::from(b'c'), ctrl, u32::from(b'v'), ctrl));
    }

    #[test]
    fn physical_codes_map_to_us_letters() {
        assert_eq!(us_letter(0x0007_0004), Some(u32::from(b'a')));
        assert_eq!(us_letter(0x0007_001D), Some(u32::from(b'z')));
        assert_eq!(us_letter(0x0007_0028), None);
        assert_eq!(us_letter(0x000C_0004), None);
    }
}
