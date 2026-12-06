//! Lint diagnostics in the kernel (spec 18.6, 24): after layout, with `STRATA_INIT_DEBUG`,
//! `DEBUG_SET` bit 2 or a batch with `VALIDATE`, every window's tree is checked when
//! something changed. A finding is reported once per node: again only after the app
//! changed the node or the finding went away in between.

use std::collections::HashMap;

use super::{D, Kernel, diag};
use crate::a11y::lint::Lint;
use crate::schema::{NodeId, NodeType, opcode, prop};

/// `DEBUG_SET` bit 2: lint checks (spec 06).
pub(super) const LINT_CHECKS: u32 = 1 << 2;

/// Lint state of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct Lints {
    /// Lints are on for the whole context (`STRATA_INIT_DEBUG`).
    pub(super) always: bool,
    /// A `VALIDATE` batch asks for one check after its frame's layout.
    pub(super) once: bool,
    /// Something changed since the last check (a batch, a layout).
    pub(super) dirty: bool,
    /// The findings of the last check per node, as [`Lint::bit`]s.
    reported: HashMap<u32, u8>,
}

#[cfg(test)]
impl Lints {
    /// Marks `node` as reported with the findings `bits`.
    pub(super) fn mark_reported(&mut self, node: u32, bits: u8) {
        self.reported.insert(node, bits);
    }

    /// Whether the last check reported findings for `node` that are not forgotten yet.
    pub(super) fn is_reported(&self, node: u32) -> bool {
        self.reported.contains_key(&node)
    }
}

fn code(lint: Lint) -> D {
    match lint {
        Lint::MissingRole => D::LintMissingRole,
        Lint::MissingLabel => D::LintMissingLabel,
        Lint::LowContrast => D::LintLowContrast,
        Lint::SmallTarget => D::LintSmallTarget,
        Lint::FocusUnreachable => D::LintFocusUnreachable,
        Lint::Orphan => D::LintOrphanNode,
    }
}

/// Whether a command changes the node it names (the others leave its lints alone).
pub(super) fn changes_node(op: u16) -> bool {
    matches!(
        op,
        opcode::CREATE
            | opcode::APPEND
            | opcode::INSERT_BEFORE
            | opcode::DETACH
            | opcode::DESTROY_CHILDREN
            | opcode::SET
            | opcode::SET_DATA
            | opcode::RESET
            | opcode::TEMPLATE_INSTANTIATE
    )
}

impl Kernel {
    /// Turns lint checks on for the whole context (`STRATA_INIT_DEBUG`, spec 24).
    pub fn set_lint_always(&mut self, on: bool) {
        self.lints.always = on;
    }

    /// The app changed `node`: its lints may be reported again.
    pub(super) fn lints_forget(&mut self, node: u32) {
        self.lints.reported.remove(&node);
    }

    /// Stage 6, after layout: the lint checks, when asked for and something changed.
    pub(super) fn lint_pass(&mut self) {
        let once = std::mem::take(&mut self.lints.once);
        let on = self.lints.always || self.debug_flags & LINT_CHECKS != 0;
        let dirty = std::mem::take(&mut self.lints.dirty);
        if !(once || (on && dirty)) {
            return;
        }
        let inspector = self.inspector.window;
        let mut windows: Vec<u32> = self
            .windows
            .keys()
            .copied()
            .filter(|w| *w != inspector)
            .collect();
        windows.sort_unstable();
        let mut found: Vec<(u32, Lint, String)> = Vec::new();
        for window in windows {
            let Some(slot) = self.nodes.slot(NodeId(window)) else {
                continue;
            };
            // a transparent window shows what lies behind it, which the core cannot know;
            // otherwise the frame starts white (render_pass)
            let backdrop = (self.words(slot, prop::TRANSPARENT)[0] == 0).then_some([1.0; 4]);
            for f in self.lint_findings(window, backdrop) {
                let node =
                    super::instance::public_node(&self.nodes, self.instances.overlay_map(), f.node);
                if node != 0 {
                    found.push((node, f.lint, f.message));
                }
            }
        }
        // spec 24: app nodes neither attached nor a root at the end of the frame
        let mut orphans: Vec<u32> = self
            .nodes
            .live_ids()
            .filter(|id| NodeId(*id).is_app_assignable())
            .filter(|id| {
                self.nodes.slot(NodeId(*id)).is_some_and(|s| {
                    self.nodes.parent(s).is_none()
                        && !matches!(
                            self.nodes.node_type(s),
                            Some(
                                NodeType::Window
                                    | NodeType::App
                                    | NodeType::Overlay
                                    | NodeType::Menu
                                    | NodeType::Tray
                            )
                        )
                })
            })
            .collect();
        orphans.sort_unstable();
        found.extend(orphans.into_iter().map(|id| {
            let message = format!("node {id}: neither attached nor a root at the end of the frame");
            (id, Lint::Orphan, message)
        }));
        // what this check found becomes the record: a finding that went away and comes back
        // is reported again
        let before = std::mem::take(&mut self.lints.reported);
        for (node, lint, message) in found {
            let known = before.get(&node).copied().unwrap_or(0);
            let now = self.lints.reported.entry(node).or_insert(0);
            if *now & lint.bit() != 0 {
                continue;
            }
            *now |= lint.bit();
            if known & lint.bit() == 0 {
                self.push_load_diag(&diag(code(lint), node, message));
            }
        }
    }
}
