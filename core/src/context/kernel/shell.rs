//! Shell integration in the kernel (spec 17.5, 07 groups Tray and App): `tray` nodes, the
//! badge, the recent documents and the jump list tasks (`app_dock_menu`) of the app node
//! become platform operations when they change; tray clicks and menu choices come back as
//! events.

use std::collections::{BTreeMap, BTreeSet};

use super::Kernel;
use crate::context::events::Event;
use crate::parser::formats::{Cursor, string_list};
use crate::platform::WindowOp;
use crate::platform::services::ServiceOp;
use crate::platform::shell::{Icon, MenuEntry, Task, TraySpec, jump_tasks};
use crate::schema::enums::{menu_item_kind, platform};
use crate::schema::{NodeId, NodeType, event_type, prop};

/// Deepest submenu nesting a native menu shows.
const MAX_MENU_DEPTH: usize = 8;
/// Most entries of one native menu, submenus included.
const MAX_MENU_ENTRIES: usize = 500;
/// Most recent documents passed on at once.
const MAX_RECENT: usize = 64;
/// Most tray icons of one context (spec 05.7 limits).
const MAX_TRAYS: usize = 64;

/// What the platform was told last.
#[derive(Clone, Debug, Default)]
pub(super) struct Shell {
    /// Every `tray` node created; a destroyed one is removed at the next sync.
    known: BTreeSet<u32>,
    trays: BTreeMap<u32, TraySpec>,
    /// `app_badge_count` and `app_badge_text` as sent last (nothing before the first).
    badge: (u32, String),
    recent: Vec<String>,
    /// `app_dock_menu` at the last sync, so that the apply loop needs no property lookup.
    dock_menu: u32,
    /// The jump list's tasks as sent last (empty before the first).
    dock: Vec<Task>,
    /// A command or a load may have changed what the shell shows.
    dirty: bool,
    /// What was reported once already.
    reported: Reported,
}

/// Diagnostics the shell gives once per context.
#[derive(Clone, Copy, Debug, Default)]
struct Reported {
    /// Off Windows: the missing platform code.
    platform: bool,
    /// The tray limit.
    limit: bool,
    /// Off Windows: `app_dock_menu`.
    dock: bool,
}

impl Kernel {
    /// A `tray` node was created.
    pub(super) fn shell_tray_created(&mut self, id: u32) {
        self.shell.known.insert(id);
        self.shell.dirty = true;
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

    /// Something the shell shows may have changed: the next sync looks.
    pub(super) fn shell_touched(&mut self) {
        self.shell.dirty = true;
    }

    /// Whether a command may change what the shell shows: tray, menu and app nodes, the tree
    /// (menu entries come and go) and resources (tray icons).
    pub(super) fn shell_concerns(&self, opcode: u16, node: u32) -> bool {
        use crate::schema::opcode as op;
        if node == NodeId::APP.0 {
            return true;
        }
        // the dock menu's entries are menu nodes too; a command that sets the dock menu is
        // one on the app node, so the value of the last sync is current enough
        if self.shell.known.is_empty() && self.shell.dock_menu == 0 {
            return false;
        }
        match opcode {
            op::DESTROY
            | op::DESTROY_CHILDREN
            | op::APPEND
            | op::INSERT_BEFORE
            | op::DETACH
            | op::RESOURCE_CREATE
            | op::RESOURCE_DESTROY
            | op::RESOURCE_WRITE => true,
            _ => self.nodes.slot(NodeId(node)).is_some_and(|s| {
                matches!(
                    self.nodes.node_type(s),
                    Some(NodeType::Tray | NodeType::Menu | NodeType::MenuItem)
                )
            }),
        }
    }

    /// Tells the platform what changed in the trays, the badge and the recent documents
    /// (spec 17.5): after a batch that touched them and after a frame's loads.
    pub(super) fn sync_shell(&mut self) {
        if !std::mem::take(&mut self.shell.dirty) {
            return;
        }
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
            // spec 05.7: a bounded number of tray icons; the rest is reported once
            if !self.shell.trays.contains_key(&id) && self.shell.trays.len() >= MAX_TRAYS {
                if !self.shell.reported.limit {
                    self.shell.reported.limit = true;
                    self.push_load_diag(&super::diag(
                        super::D::LimitExceeded,
                        id,
                        format!("tray {id}: at most {MAX_TRAYS} tray icons are shown"),
                    ));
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
            // the platform shortens it to what its badge can show
            let badge = (
                self.words(app, prop::APP_BADGE_COUNT)[0],
                self.text(app, prop::APP_BADGE_TEXT),
            );
            if badge != self.shell.badge {
                ops.push(ServiceOp::Badge(badge.0, badge.1.clone()));
                self.shell.badge = badge;
            }
            let recent = self.recent_documents(app);
            // the first entry is the most recent one: what is new or moved forward goes out,
            // the oldest of those first, so that the first ends up on top
            let moved: Vec<String> = recent
                .iter()
                .enumerate()
                .filter(|(i, p)| {
                    self.shell
                        .recent
                        .iter()
                        .position(|q| q == *p)
                        .is_none_or(|before| before > *i)
                })
                .map(|(_, p)| p.clone())
                .rev()
                .collect();
            if !moved.is_empty() {
                ops.push(ServiceOp::RecentDocuments(moved));
            }
            self.shell.recent = recent;
            let menu = self.words(app, prop::APP_DOCK_MENU)[0];
            self.shell.dock_menu = menu;
            if matches!(self.info.platform, platform::WINDOWS | platform::HEADLESS) {
                // Windows: the jump list's tasks; 0 takes them away again
                let mut budget = MAX_MENU_ENTRIES;
                // only what the jump list shows counts: a check mark does not rewrite it
                let dock = if menu == 0 {
                    Vec::new()
                } else {
                    jump_tasks(&self.native_menu(menu, 0, &mut budget))
                };
                if dock != self.shell.dock {
                    ops.push(ServiceOp::JumpList(dock.clone()));
                    self.shell.dock = dock;
                }
            } else if menu != 0 && !self.shell.reported.dock {
                // the dock menu (macOS) and desktop actions (Linux) have no platform code yet
                self.shell.reported.dock = true;
                self.push_load_diag(&super::diag(
                    super::D::UnsupportedOnPlatform,
                    NodeId::APP.0,
                    "app_dock_menu: dock menu tasks are not offered on this platform yet (spec 17.5)",
                ));
            }
        }
        if ops.is_empty() {
            return;
        }
        // spec 24: platforms without the code hear it once (headless has no shell at all);
        // the diagnostic belongs to no command, so it names neither batch nor command
        let supported = matches!(self.info.platform, platform::WINDOWS | platform::HEADLESS);
        if !supported && !self.shell.reported.platform {
            self.shell.reported.platform = true;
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

    /// `app_recent_documents`: absolute local paths (rule N7), each once, the most recent
    /// first, at most [`MAX_RECENT`].
    fn recent_documents(&self, app: crate::nodes::Slot) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let list = self
            .data(app, prop::APP_RECENT_DOCUMENTS)
            .and_then(|d| string_list(&mut Cursor::new(d)).ok())
            .unwrap_or_default();
        for p in list {
            if out.len() >= MAX_RECENT {
                break;
            }
            if super::services::is_local_path(p) && !out.iter().any(|q| q == p) {
                out.push(p.to_owned());
            }
        }
        out
    }

    /// A click on a tray icon (spec 08 `TRAY_EVENT`): kind and screen position.
    pub(super) fn tray_event(&mut self, tray: u32, kind: u32, position: [f32; 2]) {
        let is_tray = self
            .nodes
            .slot(NodeId(tray))
            .is_some_and(|s| self.nodes.node_type(s) == Some(NodeType::Tray));
        if !is_tray {
            return;
        }
        let mut e = Event::new(event_type::TRAY_EVENT);
        e.node = tray;
        e.node_bound = true;
        e.a = kind;
        e.v = [position[0].to_bits(), position[1].to_bits(), 0, 0];
        self.events.push(e);
    }

    /// An entry of a tray's native menu was chosen (spec 08 `MENU_ACTIVATED`): only an
    /// enabled command of the menu that tray shows now.
    pub(super) fn tray_menu_chosen(&mut self, tray: u32, item: u32) {
        fn holds(entries: &[MenuEntry], item: u32) -> bool {
            entries
                .iter()
                .any(|e| e.item == item || holds(&e.children, item))
        }
        let shown = self
            .shell
            .trays
            .get(&tray)
            .is_some_and(|spec| holds(&spec.menu, item));
        let command = self.nodes.slot(NodeId(item)).is_some_and(|s| {
            self.nodes.node_type(s) == Some(NodeType::MenuItem)
                && self.words(s, prop::ITEM_ENABLED)[0] != 0
                && !matches!(
                    self.words(s, prop::ITEM_KIND)[0],
                    menu_item_kind::SEPARATOR | menu_item_kind::HEADER | menu_item_kind::SUBMENU
                )
        });
        if shown && command {
            let mut e = Event::new(event_type::MENU_ACTIVATED);
            e.node = item;
            e.node_bound = true;
            self.events.push(e);
        }
    }
}
