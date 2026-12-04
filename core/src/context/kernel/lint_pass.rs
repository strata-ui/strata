//! Lint diagnostics in the kernel (spec 18.6, 24): after layout, with `STRATA_INIT_DEBUG`,
//! `DEBUG_SET` bit 2 or a batch with `VALIDATE`, every window's tree is checked and each
//! finding is reported once per node until the app changes the node.

use std::collections::HashSet;

use super::{D, Kernel, diag};
use crate::a11y::lint::Lint;
use crate::schema::{NodeId, NodeType, prop};

/// `DEBUG_SET` bit 2: lint checks (spec 06).
pub(super) const LINT_CHECKS: u32 = 1 << 2;

/// Lint state of a kernel.
#[derive(Clone, Debug, Default)]
pub(super) struct Lints {
    /// Lints are on for the whole context (`STRATA_INIT_DEBUG`).
    pub(super) always: bool,
    /// A `VALIDATE` batch asks for one check after its frame's layout.
    pub(super) once: bool,
    /// Findings already reported, until their node changes.
    reported: HashSet<(u32, Lint)>,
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

impl Kernel {
    /// Turns lint checks on for the whole context (`STRATA_INIT_DEBUG`, spec 24).
    pub fn set_lint_always(&mut self, on: bool) {
        self.lints.always = on;
    }

    /// The app changed `node`: its lints may be reported again.
    pub(super) fn lints_forget(&mut self, node: u32) {
        if !self.lints.reported.is_empty() {
            self.lints.reported.retain(|(n, _)| *n != node);
        }
    }

    /// Stage 6, after layout: the lint checks, when asked for.
    pub(super) fn lint_pass(&mut self) {
        let once = std::mem::take(&mut self.lints.once);
        if !(self.lints.always || once || self.debug_flags & LINT_CHECKS != 0) {
            return;
        }
        let mut windows: Vec<u32> = self.windows.keys().copied().collect();
        windows.sort_unstable();
        let mut findings = Vec::new();
        for window in windows {
            let Some(slot) = self.nodes.slot(NodeId(window)) else {
                continue;
            };
            // a transparent window shows whatever lies behind it: white is assumed
            let w = self.words(slot, prop::BACKGROUND_COLOR);
            let background = w.map(f32::from_bits);
            findings.extend(self.lint_findings(window, background));
        }
        let mut found: Vec<(u32, D, String)> = findings
            .into_iter()
            .map(|f| {
                let node =
                    super::instance::public_node(&self.nodes, self.instances.overlay_map(), f.node);
                (node, f.lint, f.message)
            })
            .filter(|(node, lint, _)| *node != 0 && self.lints.reported.insert((*node, *lint)))
            .map(|(node, lint, message)| (node, code(lint), message))
            .collect();
        // spec 24: nodes neither attached nor a root at the end of the frame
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
                            )
                        )
                })
            })
            .collect();
        orphans.sort_unstable();
        for id in orphans {
            if self.lints.reported.insert((id, Lint::Orphan)) {
                found.push((
                    id,
                    D::LintOrphanNode,
                    format!("node {id}: neither attached nor a root at the end of the frame"),
                ));
            }
        }
        for (node, code, message) in found {
            self.push_load_diag(&diag(code, node, message));
        }
    }
}
