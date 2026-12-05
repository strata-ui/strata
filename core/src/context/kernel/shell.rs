//! Shell integration in the kernel (spec 17.5, 07 groups Tray and App): `tray` nodes, the
//! badge and the recent documents of the app node become platform operations when they
//! change; tray clicks and menu choices come back as events.

use std::collections::{BTreeMap, BTreeSet};

use super::Kernel;
use crate::context::events::Event;
use crate::parser::formats::{Cursor, string_list};
use crate::platform::WindowOp;
use crate::platform::services::ServiceOp;
use crate::platform::shell::{Icon, MenuEntry, TraySpec, badge_label};
use crate::schema::enums::{menu_item_kind, platform};
use crate::schema::{NodeId, NodeType, event_type, prop};

/// Deepest submenu nesting a native menu shows.
const MAX_MENU_DEPTH: usize = 8;
/// Most entries of one native menu, submenus included.
const MAX_MENU_ENTRIES: usize = 500;
/// Most recent documents passed on at once.
const MAX_RECENT: usize = 64;

/// What the platform was told last.
#[derive(Clone, Debug, Default)]
pub(super) struct Shell {
    /// Every `tray` node created; a destroyed one is removed at the next sync.
    known: BTreeSet<u32>,
    trays: BTreeMap<u32, TraySpec>,
    /// The badge label last sent; whether anything was sent yet.
    badge: Option<String>,
    badge_sent: bool,
    recent: Vec<String>,
    /// Off Windows: whether the missing platform code was reported.
    reported: bool,
}

impl Kernel {
    /// A `tray` node was created.
    pub(super) fn shell_tray_created(&mut self, id: u32) {
        self.shell.known.insert(id);
    }

    /// The native menu of `menu` (a `menu` node), bounded in depth and size.
    fn native_menu(&self, menu: u32, depth: usize, budget: &mut usize) -> Vec<MenuEntry> {
        let Some(slot) = self
            .nodes
            .slot(NodeId(menu))
            .filter(|s| self.nodes.node_type(*s) == Some(NodeType::Menu))
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for child in self.nodes.children(slot) {
            if *budget == 0 {
                break;
            }
            if self.nodes.node_type(child) != Some(NodeType::MenuItem) {
                continue;
            }
            *budget -= 1;
            let kind = self.words(child, prop::ITEM_KIND)[0];
            let children = if kind == menu_item_kind::SUBMENU && depth < MAX_MENU_DEPTH {
                let sub = self.words(child, prop::SUBMENU)[0];
                self.native_menu(sub, depth + 1, budget)
            } else {
                Vec::new()
            };
            out.push(MenuEntry {
                item: self.nodes.id(child).0,
                label: self.text(child, prop::ITEM_LABEL),
                kind,
                checked: self.words(child, prop::ITEM_CHECKED)[0] != 0,
                enabled: self.words(child, prop::ITEM_ENABLED)[0] != 0,
                children,
            });
        }
        out
    }

    /// What tray node `id` shows now.
    fn tray_spec(&self, id: u32) -> Option<TraySpec> {
        let slot = self.nodes.slot(NodeId(id))?;
        let icon_id = self.words(slot, prop::TRAY_ICON)[0];
        let icon = (icon_id != 0)
            .then(|| self.resource_image(icon_id))
            .flatten()
            .map(|img| Icon {
                id: img.id,
                width: img.width,
                height: img.height,
                pixels: std::sync::Arc::clone(&img.pixels),
            });
        let menu = self.words(slot, prop::TRAY_MENU)[0];
        let mut budget = MAX_MENU_ENTRIES;
        Some(TraySpec {
            icon,
            tooltip: self.text(slot, prop::TRAY_TOOLTIP),
            visible: self.words(slot, prop::TRAY_VISIBLE)[0] != 0,
            menu: if menu == 0 {
                Vec::new()
            } else {
                self.native_menu(menu, 0, &mut budget)
            },
        })
    }

    /// Tells the platform what changed in the trays, the badge and the recent documents;
    /// called after every batch (spec 17.5).
    pub(super) fn sync_shell(&mut self) {
        let mut ops = Vec::new();
        let known: Vec<u32> = self.shell.known.iter().copied().collect();
        for id in known {
            if self
                .nodes
                .slot(NodeId(id))
                .is_none_or(|s| self.nodes.node_type(s) != Some(NodeType::Tray))
            {
                self.shell.known.remove(&id);
                if self.shell.trays.remove(&id).is_some() {
                    ops.push(ServiceOp::TrayRemove(id));
                }
                continue;
            }
            let Some(spec) = self.tray_spec(id) else {
                continue;
            };
            if self.shell.trays.get(&id) != Some(&spec) {
                self.shell.trays.insert(id, spec.clone());
                ops.push(ServiceOp::Tray(id, spec));
            }
        }
        if let Some(app) = self.nodes.slot(NodeId::APP) {
            let label = badge_label(
                self.words(app, prop::APP_BADGE_COUNT)[0],
                &self.text(app, prop::APP_BADGE_TEXT),
            );
            // nothing to clear before the first badge
            if label != self.shell.badge || (!self.shell.badge_sent && label.is_some()) {
                ops.push(ServiceOp::Badge(label.clone()));
                self.shell.badge_sent = true;
                self.shell.badge = label;
            }
            let recent: Vec<String> = self
                .data(app, prop::APP_RECENT_DOCUMENTS)
                .and_then(|d| string_list(&mut Cursor::new(d)).ok())
                .map(|list| {
                    list.into_iter()
                        .filter(|p| super::services::is_local_path(p))
                        .take(MAX_RECENT)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if recent != self.shell.recent {
                // only what is new: the system keeps its own list
                let added: Vec<String> = recent
                    .iter()
                    .filter(|p| !self.shell.recent.contains(p))
                    .cloned()
                    .collect();
                if !added.is_empty() {
                    ops.push(ServiceOp::RecentDocuments(added));
                }
                self.shell.recent = recent;
            }
        }
        if ops.is_empty() {
            return;
        }
        // spec 24: platforms without the code hear it once (headless has no shell at all)
        let supported = matches!(self.info.platform, platform::WINDOWS | platform::HEADLESS);
        if !supported && !self.shell.reported {
            self.shell.reported = true;
            self.push_load_diag(&super::diag(
                super::D::UnsupportedOnPlatform,
                0,
                "tray, badge and recent documents: not offered on this platform yet (spec 17.5)",
            ));
        }
        for op in ops {
            self.ops.push(WindowOp::Service(op));
        }
    }

    /// A click on a tray icon (spec 08 `TRAY_EVENT`): kind and screen position.
    pub(super) fn tray_event(&mut self, tray: u32, kind: u32, position: [f32; 2]) {
        if self.nodes.slot(NodeId(tray)).is_none() {
            return;
        }
        let mut e = Event::new(event_type::TRAY_EVENT);
        e.node = tray;
        e.node_bound = true;
        e.a = kind;
        e.v = [position[0].to_bits(), position[1].to_bits(), 0, 0];
        self.events.push(e);
    }

    /// An entry of a tray's native menu was chosen (spec 08 `MENU_ACTIVATED`).
    pub(super) fn tray_menu_chosen(&mut self, item: u32) {
        let enabled = self.nodes.slot(NodeId(item)).is_some_and(|s| {
            self.nodes.node_type(s) == Some(NodeType::MenuItem)
                && self.words(s, prop::ITEM_ENABLED)[0] != 0
        });
        if enabled {
            let mut e = Event::new(event_type::MENU_ACTIVATED);
            e.node = item;
            e.node_bound = true;
            self.events.push(e);
        }
    }
}
