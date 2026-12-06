//! Windows modal for other windows (spec 16.6, 07 `modal_for`): the check of the reference,
//! the input a blocked owner no longer takes, and the platform's part (owned, disabled windows).

use std::collections::BTreeSet;

use super::{D, Diagnostic, Kernel, diag};
use crate::platform::{WindowOp, WindowRequest};
use crate::schema::NodeId;
use crate::schema::{NodeType, enums::platform, prop};

/// What the kernel remembers about modal windows.
#[derive(Debug, Default)]
pub(super) struct Modal {
    /// `modal_for` was reported as not shown natively on this platform.
    reported: bool,
}

impl Kernel {
    /// Checks a `modal_for` value of window `node` (spec 07): 0, or another window whose own
    /// `modal_for` chain does not lead back to `node`. Anything else is `INVALID_VALUE` as a
    /// warning and the value is not stored.
    pub(super) fn check_modal_for(&mut self, node: u32, target: u32) -> Result<(), Diagnostic> {
        if target == 0 {
            return Ok(());
        }
        let window = |id: u32| {
            self.nodes
                .slot(NodeId(id))
                .filter(|&s| self.nodes.node_type(s) == Some(NodeType::Window))
        };
        let problem = if target == node {
            Some("a window cannot be modal for itself")
        } else if window(target).is_none() {
            Some("modal_for must name a window")
        } else {
            // the chain is at most as long as there are windows; longer means a cycle elsewhere
            let mut cur = target;
            let mut cycle = false;
            for _ in 0..=self.windows.len() {
                let Some(slot) = window(cur) else {
                    break;
                };
                cur = self.words(slot, prop::MODAL_FOR)[0];
                if cur == node {
                    cycle = true;
                    break;
                }
                if cur == 0 {
                    break;
                }
            }
            cycle.then_some("modal_for would make the windows modal for each other")
        };
        if let Some(why) = problem {
            let mut d = diag(
                D::InvalidValue,
                node,
                format!("node {node}: {why} (modal_for {target} ignored)"),
            );
            d.warning = true;
            return Err(d);
        }
        // spec 16.6: the kernel blocks the owner everywhere; only Windows shows it natively
        if !matches!(self.info.platform, platform::WINDOWS | platform::HEADLESS)
            && !self.modal.reported
        {
            self.modal.reported = true;
            self.push_load_diag(&diag(
                D::UnsupportedOnPlatform,
                node,
                "modal_for: input to the owner is blocked, but the platform does not show the \
                 windows as belonging together yet (spec 16.6)",
            ));
        }
        Ok(())
    }

    /// The windows a shown window is modal for (spec 16.6).
    fn blocked_owners(&self) -> BTreeSet<u32> {
        self.windows
            .iter()
            .filter(|(_, m)| m.open && m.visible)
            .filter_map(|(id, _)| {
                let slot = self.nodes.slot(NodeId(*id))?;
                let owner = self.words(slot, prop::MODAL_FOR)[0];
                (owner != 0 && owner != *id).then_some(owner)
            })
            .collect()
    }

    /// The shown window that is modal for `window`, if any (spec 16.6).
    pub(super) fn modal_blocker(&self, window: u32) -> Option<u32> {
        self.windows
            .iter()
            .filter(|(id, m)| m.open && m.visible && **id != window)
            .map(|(id, _)| *id)
            .find(|id| {
                self.nodes
                    .slot(NodeId(*id))
                    .is_some_and(|s| self.words(s, prop::MODAL_FOR)[0] == window)
            })
    }

    /// Whether a shown window modal for `window` blocks its pointer, key, text and assistive
    /// technology input (spec 16.6, like a modal overlay in spec 16.5).
    pub(super) fn window_blocked(&self, window: u32) -> bool {
        self.modal_blocker(window).is_some()
    }

    /// The window that takes the activation of a blocked `window`: the end of the chain of
    /// windows modal for it; `None` when it is not blocked or the chain does not end.
    pub(super) fn modal_target(&self, window: u32) -> Option<u32> {
        let mut cur = self.modal_blocker(window)?;
        for _ in 0..self.windows.len() {
            match self.modal_blocker(cur) {
                Some(next) => cur = next,
                None => return Some(cur),
            }
        }
        None
    }

    /// Tells the platform which open windows are blocked (spec 16.6): `unblock` sends only the
    /// owners that take input again, otherwise only those that stop. An owner is enabled again
    /// before its modal window goes, or Windows activates another application's window.
    pub(super) fn sync_modality(&mut self, unblock: bool) {
        let blocked = self.blocked_owners();
        let changes: Vec<(u32, bool)> = self
            .windows
            .iter()
            .filter(|(id, m)| m.open && self.surface(**id).is_none())
            .map(|(id, m)| (*id, m.blocked, blocked.contains(id)))
            .filter(|(_, was, now)| was != now && *now != unblock)
            .map(|(id, _, now)| (id, now))
            .collect();
        for (id, now) in changes {
            if let Some(m) = self.windows.get_mut(&id) {
                m.blocked = now;
            }
            self.ops
                .push(WindowOp::Request(id, WindowRequest::SetEnabled(!now)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Kernel;
    use crate::parser::Batch;
    use crate::platform::{PlatformEvent, PointerReport, WindowOp, WindowRequest};
    use crate::schema::enums::{
        self, host_pointer_kind, mouse_button, node_type as nt, pointer_type, window_action,
    };
    use crate::schema::{DiagnosticCode as D, event_type, opcode, prop};
    use crate::testing::{Buf, Ev, decode};

    fn kernel() -> Kernel {
        Kernel::new(
            crate::platform::headless().info(),
            enums::renderer::SOFTWARE,
        )
    }

    fn run(k: &mut Kernel, buf: &Buf) -> Vec<Ev> {
        k.apply(&Batch::new(&buf.bytes()).unwrap());
        drain(k)
    }

    fn drain(k: &mut Kernel) -> Vec<Ev> {
        let mut out = vec![0u8; 1 << 16];
        let written = k.write_events(&mut out).unwrap();
        decode(&out[..written.bytes]).1
    }

    fn action(b: &mut Buf, node: u32, a: u32) {
        b.rec(opcode::WINDOW_ACTION, 0, node, a, 0, [0; 4]);
    }

    /// Windows 1 (owner) and 2 (modal for 1), both shown, with a clickable box in window 1.
    fn two_windows() -> Kernel {
        let mut k = kernel();
        let mut b = Buf::new(1);
        b.create(1, nt::WINDOW)
            .create(2, nt::WINDOW)
            .create(3, nt::BOX);
        b.append(1, 3);
        b.set(3, prop::EVENTS, 0, [enums::event_mask::CLICK, 0, 0, 0]);
        b.set(3, prop::WIDTH, 0, [50f32.to_bits(), 0, 0, 0]);
        b.set(3, prop::HEIGHT, 0, [50f32.to_bits(), 0, 0, 0]);
        b.set(2, prop::MODAL_FOR, 0, [1, 0, 0, 0]);
        action(&mut b, 1, window_action::SHOW);
        action(&mut b, 2, window_action::SHOW);
        run(&mut k, &b);
        k.layout();
        k
    }

    fn enabled_ops(k: &mut Kernel) -> Vec<(u32, bool)> {
        k.take_platform_ops()
            .into_iter()
            .filter_map(|op| match op {
                WindowOp::Request(id, WindowRequest::SetEnabled(on)) => Some((id, on)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn invalid_self_and_cyclic_references_are_warnings_and_ignored() {
        let mut k = kernel();
        let mut b = Buf::new(1);
        b.create(1, nt::WINDOW)
            .create(2, nt::WINDOW)
            .create(3, nt::BOX);
        b.set(1, prop::MODAL_FOR, 0, [1, 0, 0, 0]); // itself
        b.set(1, prop::MODAL_FOR, 0, [3, 0, 0, 0]); // no window
        b.set(1, prop::MODAL_FOR, 0, [9, 0, 0, 0]); // no node
        b.set(1, prop::MODAL_FOR, 0, [2, 0, 0, 0]); // fine
        b.set(2, prop::MODAL_FOR, 0, [1, 0, 0, 0]); // a cycle
        let events = run(&mut k, &b);
        let diags: Vec<(u32, u16)> = events
            .iter()
            .filter(|e| e.ty == event_type::DIAGNOSTIC)
            .map(|e| (e.b, e.sub))
            .collect();
        let warning = u16::try_from(enums::severity::WARNING).unwrap();
        assert_eq!(diags, [(D::InvalidValue as u32, warning); 4]);
        // warnings are no errors of the batch
        let applied = events.last().unwrap();
        assert_eq!((applied.ty, applied.b), (event_type::BATCH_APPLIED, 0));
        let words = |k: &Kernel, id: u32| {
            let slot = k.nodes.slot(crate::schema::NodeId(id)).unwrap();
            k.words(slot, prop::MODAL_FOR)[0]
        };
        assert_eq!((words(&k, 1), words(&k, 2)), (2, 0));
    }

    #[test]
    fn the_owner_is_disabled_while_the_modal_window_is_shown() {
        let mut k = two_windows();
        let ops = k.take_platform_ops();
        // the owner is created first and disabled after the modal window exists
        let syncs: Vec<(u32, u32)> = ops
            .iter()
            .filter_map(|op| match op {
                WindowOp::Sync(id, spec, _) => Some((*id, spec.owner)),
                _ => None,
            })
            .collect();
        assert_eq!(syncs, [(1, 0), (2, 1)]);
        assert_eq!(
            ops.last(),
            Some(&WindowOp::Request(1, WindowRequest::SetEnabled(false)))
        );
        // hidden: enabled again before the modal window is hidden
        let mut b = Buf::new(2);
        action(&mut b, 2, window_action::HIDE);
        run(&mut k, &b);
        let ops = k.take_platform_ops();
        assert!(matches!(
            ops.as_slice(),
            [
                WindowOp::Request(1, WindowRequest::SetEnabled(true)),
                WindowOp::Sync(2, ..)
            ]
        ));
        // shown again and closed
        let mut b = Buf::new(3);
        action(&mut b, 2, window_action::SHOW);
        run(&mut k, &b);
        assert_eq!(enabled_ops(&mut k), [(1, false)]);
        let mut b = Buf::new(4);
        action(&mut b, 2, window_action::CLOSE);
        run(&mut k, &b);
        assert_eq!(
            k.take_platform_ops(),
            [
                WindowOp::Request(1, WindowRequest::SetEnabled(true)),
                WindowOp::Close(2)
            ]
        );
        // destroyed while shown
        let mut b = Buf::new(5);
        action(&mut b, 2, window_action::SHOW);
        run(&mut k, &b);
        assert_eq!(enabled_ops(&mut k), [(1, false)]);
        let mut b = Buf::new(6);
        b.rec(opcode::DESTROY, 0, 2, 0, 0, [0; 4]);
        run(&mut k, &b);
        assert_eq!(
            k.take_platform_ops(),
            [
                WindowOp::Request(1, WindowRequest::SetEnabled(true)),
                WindowOp::Close(2)
            ]
        );
    }

    #[test]
    fn a_blocked_owner_takes_no_input_and_passes_its_activation_on() {
        let mut k = two_windows();
        let _ = drain(&mut k);
        let _ = k.take_platform_ops();
        let press = |kind| PointerReport {
            kind,
            pointer_type: pointer_type::MOUSE,
            button: mouse_button::PRIMARY,
            modifiers: 0,
            position: [10.0, 10.0],
            wheel: [0.0, 0.0],
        };
        for kind in [host_pointer_kind::DOWN, host_pointer_kind::UP] {
            k.platform_event(PlatformEvent::Pointer(1, press(kind)));
        }
        k.platform_event(PlatformEvent::Text(1, "x".into()));
        assert!(
            drain(&mut k)
                .iter()
                .all(|e| e.ty != event_type::CLICK && e.ty != event_type::POINTER_DOWN)
        );
        // activating the owner activates the modal window
        k.platform_event(PlatformEvent::FocusChanged(1, true));
        assert_eq!(
            k.take_platform_ops(),
            [WindowOp::Request(2, WindowRequest::Focus)]
        );
        // closed: the owner takes input again
        let mut b = Buf::new(2);
        action(&mut b, 2, window_action::CLOSE);
        run(&mut k, &b);
        for kind in [host_pointer_kind::DOWN, host_pointer_kind::UP] {
            k.platform_event(PlatformEvent::Pointer(1, press(kind)));
        }
        assert!(
            drain(&mut k)
                .iter()
                .any(|e| e.ty == event_type::CLICK && e.node == 3)
        );
    }
}
