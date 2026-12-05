//! Menus as overlays (spec 17.4, 16.5): a `menu` node's items drawn by the core from the active
//! style's tokens, context menus (`CONTEXT_MENU`, `SHOW_CONTEXT_MENU`) and the standard context
//! menu of `input` (spec 12.7).

use std::collections::VecDeque;
use std::sync::Arc;

use super::Kernel;
use crate::context::events::Event;
use crate::nodes::{IdSet, Slot};
use crate::schema::enums::{
    focus_scope, focusable, menu_item_kind, menu_system_role, modifiers, overlay_kind, placement,
    platform, role,
};
use crate::schema::{NodeId, NodeType, PropertyId, StateMask, event_type, prop};
use crate::style::Value;

/// Items of one menu at most (rule N6).
const MAX_ITEMS: usize = 1024;

/// Submenus open at once at most (rule N6: a menu that is its own submenu ends here).
const MAX_DEPTH: usize = 16;

/// A menu the core shows as an overlay.
#[derive(Clone, Debug)]
struct Shown {
    /// The overlay (an internal node).
    overlay: u32,
    /// The `menu` node it shows.
    menu: u32,
    /// Its rows and the `menu_item` each stands for.
    rows: Vec<(u32, u32)>,
    /// The menu it opened from, for submenus.
    parent: Option<u32>,
    /// The input of a standard context menu (spec 12.7).
    input: Option<u32>,
    /// A `menu` node the core made itself (the standard context menu), destroyed with it.
    own_menu: Option<u32>,
}

/// The menus of a context.
#[derive(Clone, Debug, Default)]
pub(super) struct Menus {
    shown: Vec<Shown>,
    /// Overlays (and own menu nodes) of closed menus, destroyed at the next frame.
    doomed: Vec<u32>,
    /// A menu entry was chosen with Space: the platform's committed space that follows
    /// is no text for the input focus goes back to.
    swallow_space: bool,
}

/// The labels of the standard context menu by language (spec 12.7): Undo, Cut, Copy, Paste,
/// Delete, Select All.
fn standard_labels(locale: &str) -> [&'static str; 6] {
    match locale.split(['-', '_']).next().unwrap_or("") {
        "de" => [
            "Rückgängig",
            "Ausschneiden",
            "Kopieren",
            "Einfügen",
            "Löschen",
            "Alles auswählen",
        ],
        "fr" => [
            "Annuler",
            "Couper",
            "Copier",
            "Coller",
            "Supprimer",
            "Tout sélectionner",
        ],
        "es" => [
            "Deshacer",
            "Cortar",
            "Copiar",
            "Pegar",
            "Eliminar",
            "Seleccionar todo",
        ],
        "it" => [
            "Annulla",
            "Taglia",
            "Copia",
            "Incolla",
            "Elimina",
            "Seleziona tutto",
        ],
        "pt" => [
            "Desfazer",
            "Recortar",
            "Copiar",
            "Colar",
            "Excluir",
            "Selecionar tudo",
        ],
        "ru" => [
            "Отменить",
            "Вырезать",
            "Копировать",
            "Вставить",
            "Удалить",
            "Выделить всё",
        ],
        "zh" => ["撤销", "剪切", "复制", "粘贴", "删除", "全选"],
        "ja" => [
            "元に戻す",
            "切り取り",
            "コピー",
            "貼り付け",
            "削除",
            "すべて選択",
        ],
        "ko" => [
            "실행 취소",
            "잘라내기",
            "복사",
            "붙여넣기",
            "삭제",
            "모두 선택",
        ],
        _ => ["Undo", "Cut", "Copy", "Paste", "Delete", "Select All"],
    }
}

/// A label without its access key markers: `&` marks the key, `&&` is a literal `&`.
fn plain_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Names of the named keys of spec 04.5 as a menu row shows them, by index. Shorter than
/// the spec names `key_named` in `agent.rs` parses, so the two tables differ on purpose.
const KEY_NAMES: [&str; 36] = [
    "Enter",
    "Tab",
    "Backspace",
    "Esc",
    "Del",
    "Ins",
    "Home",
    "End",
    "PgUp",
    "PgDn",
    "Space",
    "Clear",
    "\u{2190}",
    "\u{2192}",
    "\u{2191}",
    "\u{2193}",
    "CapsLock",
    "NumLock",
    "ScrollLock",
    "PrtSc",
    "Pause",
    "BrowserBack",
    "BrowserForward",
    "Help",
    "Menu",
    "Shift",
    "Ctrl",
    "Alt",
    "Meta",
    "Play/Pause",
    "Stop",
    "Next Track",
    "Previous Track",
    "Volume Up",
    "Volume Down",
    "Mute",
];

/// The first named key and the first function key of spec 04.5.
const NAMED_FIRST: u32 = 0x0011_0000;
const F1: u32 = 0x0011_0100;

/// A shortcut as a menu row shows it (spec 07 `item_shortcut`): `primary` resolved for the
/// platform, modifier symbols on Apple platforms (Ctrl, Option, Shift, Cmd), names joined
/// with `+` elsewhere. `None` for a key without a name (spec 04.5 unknown key `0x0011FFFF`).
fn chord_label(key: u32, mods: u32, apple: bool) -> Option<String> {
    let mut mods = mods;
    if mods & modifiers::PRIMARY != 0 {
        mods = (mods & !modifiers::PRIMARY)
            | if apple {
                modifiers::META
            } else {
                modifiers::CTRL
            };
    }
    let key_name: String = match key {
        k if (F1..F1 + 24).contains(&k) => format!("F{}", k - F1 + 1),
        k if k >= NAMED_FIRST => (*usize::try_from(k - NAMED_FIRST)
            .ok()
            .and_then(|i| KEY_NAMES.get(i))?)
        .to_owned(),
        0x20 => "Space".to_owned(),
        k => char::from_u32(k)
            .filter(|c| !c.is_control())?
            .to_uppercase()
            .collect(),
    };
    let names: [(u32, &str, &str); 4] = [
        (modifiers::CTRL, "\u{2303}", "Ctrl"),
        (modifiers::ALT, "\u{2325}", "Alt"),
        (modifiers::SHIFT, "\u{21E7}", "Shift"),
        (modifiers::META, "\u{2318}", "Meta"),
    ];
    let held = names.iter().filter(|(bit, _, _)| mods & bit != 0);
    Some(if apple {
        held.map(|(_, symbol, _)| *symbol)
            .chain([key_name.as_str()])
            .collect()
    } else {
        held.map(|(_, _, name)| *name)
            .chain([key_name.as_str()])
            .collect::<Vec<_>>()
            .join("+")
    })
}

impl Kernel {
    fn menu_words(&mut self, slot: Slot, p: u16, words: [u32; 4]) {
        self.store
            .set(slot, PropertyId(p), StateMask::BASE, Value::Fixed(words));
    }

    fn menu_data(&mut self, slot: Slot, p: u16, bytes: &[u8]) {
        self.store.set(
            slot,
            PropertyId(p),
            StateMask::BASE,
            Value::Data(Arc::from(bytes)),
        );
    }

    /// A new internal node, appended to `parent` (or a root).
    fn menu_node(&mut self, ty: NodeType, parent: Option<u32>) -> Option<(u32, Slot)> {
        let id = self.alloc_internal()?;
        let slot = self.new_node(id, ty).ok()?;
        if let Some(p) = parent.and_then(|p| self.nodes.slot(NodeId(p))) {
            self.nodes.append(p, slot, 0).ok()?;
            self.layout_rechild(Some(p));
        }
        Some((id, slot))
    }

    /// Opens `menu` as an overlay of `window`: at `at` (window coordinates) or, for a
    /// submenu, beside the row `beside`. Returns the overlay.
    fn open_menu(
        &mut self,
        menu: u32,
        window: u32,
        at: [f32; 2],
        beside: Option<(u32, u32)>,
        input: Option<u32>,
        own_menu: Option<u32>,
    ) -> Option<u32> {
        if self.menus.shown.len() >= MAX_DEPTH {
            return None;
        }
        let mslot = self.nodes.slot(NodeId(menu))?;
        let items: Vec<u32> = self
            .nodes
            .children(mslot)
            .map(|c| self.nodes.id(c).0)
            .take(MAX_ITEMS)
            .collect();
        let (overlay, oslot) = self.menu_node(NodeType::Overlay, None)?;
        self.overlay_created(overlay);
        let mode = self.mode_of(Some(window));
        let style = self.active_style();
        let color = |name: &str| {
            style
                .color(name, &mode)
                .map_or([0; 4], |c| c.map(f32::to_bits))
        };
        let px = |v: f32| [v.to_bits(), crate::schema::enums::unit::PX, 0, 0];
        let shadow = style.shadow_list("shadow/md", &mode);
        let body = style.typography("type/body").cloned();
        for (p, w) in [
            (prop::OVERLAY_KIND, [overlay_kind::MENU, 0, 0, 0]),
            (prop::OWNER_WINDOW, [window, 0, 0, 0]),
            (prop::PLACEMENT_OFFSET, [0; 4]),
            (
                prop::FLEX_DIRECTION,
                [crate::schema::enums::flex_direction::COLUMN, 0, 0, 0],
            ),
            (prop::MIN_WIDTH, px(160.0)),
            (prop::PADDING_TOP, px(4.0)),
            (prop::PADDING_BOTTOM, px(4.0)),
            (prop::PADDING_LEFT, px(4.0)),
            (prop::PADDING_RIGHT, px(4.0)),
            (prop::CORNER_RADIUS, [8.0f32.to_bits(); 4]),
            (prop::BORDER_WIDTH, [1.0f32.to_bits(); 4]),
            (prop::BACKGROUND_COLOR, color("bg/raised")),
            (prop::BORDER_COLOR, color("border/default")),
            (prop::FOCUS_SCOPE, [focus_scope::GROUP, 0, 0, 0]),
        ] {
            self.menu_words(oslot, p, w);
        }
        if let Some(list) = shadow {
            self.menu_data(oslot, prop::BOX_SHADOW, &list);
        }
        if let Some((row, _)) = beside {
            self.menu_words(oslot, prop::ANCHOR, [row, 0, 0, 0]);
            self.menu_words(oslot, prop::PLACEMENT, [placement::RIGHT_START, 0, 0, 0]);
        } else {
            self.menu_words(
                oslot,
                prop::ANCHOR_RECT,
                [at[0].to_bits(), at[1].to_bits(), 0, 0],
            );
            self.menu_words(oslot, prop::PLACEMENT, [placement::BOTTOM_START, 0, 0, 0]);
        }
        let mut rows = Vec::new();
        for item in items {
            let Some(islot) = self.nodes.slot(NodeId(item)) else {
                continue;
            };
            if self.nodes.node_type(islot) != Some(NodeType::MenuItem) {
                continue;
            }
            let kind = self.words(islot, prop::ITEM_KIND)[0];
            let enabled = self.words(islot, prop::ITEM_ENABLED)[0] != 0;
            let checked = self.words(islot, prop::ITEM_CHECKED)[0] != 0;
            let label = plain_label(&self.text(islot, prop::ITEM_LABEL));
            if kind == menu_item_kind::SEPARATOR {
                let Some((_, line)) = self.menu_node(NodeType::Box, Some(overlay)) else {
                    break;
                };
                for (p, w) in [
                    (prop::HEIGHT, px(1.0)),
                    (prop::MARGIN_TOP, px(4.0)),
                    (prop::MARGIN_BOTTOM, px(4.0)),
                    (prop::BACKGROUND_COLOR, color("border/default")),
                    (prop::ROLE, [role::SEPARATOR, 0, 0, 0]),
                ] {
                    self.menu_words(line, p, w);
                }
                continue;
            }
            let Some((row, rslot)) = self.menu_node(NodeType::Box, Some(overlay)) else {
                break;
            };
            let header = kind == menu_item_kind::HEADER;
            let row_role = match kind {
                menu_item_kind::CHECKBOX => role::MENU_ITEM_CHECKBOX,
                menu_item_kind::RADIO => role::MENU_ITEM_RADIO,
                _ if header => role::HEADING,
                _ => role::MENU_ITEM,
            };
            for (p, w) in [
                (
                    prop::FLEX_DIRECTION,
                    [crate::schema::enums::flex_direction::ROW, 0, 0, 0],
                ),
                (
                    prop::ALIGN_ITEMS,
                    [crate::schema::enums::align_items::CENTER, 0, 0, 0],
                ),
                (prop::GAP_COLUMN, px(8.0)),
                (prop::HEIGHT, px(28.0)),
                (prop::PADDING_LEFT, px(8.0)),
                (prop::PADDING_RIGHT, px(12.0)),
                (prop::CORNER_RADIUS, [4.0f32.to_bits(); 4]),
                (prop::ROLE, [row_role, 0, 0, 0]),
            ] {
                self.menu_words(rslot, p, w);
            }
            self.menu_data(rslot, prop::LABEL, label.as_bytes());
            let checkable = matches!(kind, menu_item_kind::CHECKBOX | menu_item_kind::RADIO);
            let checked = checked && checkable;
            if checked {
                self.menu_words(rslot, prop::CHECKED, [1, 0, 0, 0]);
            }
            if !header {
                if enabled {
                    self.menu_words(rslot, prop::ACTIVATABLE, [1, 0, 0, 0]);
                    self.menu_words(rslot, prop::FOCUSABLE, [focusable::TAB, 0, 0, 0]);
                    let hover = color("bg/hover");
                    for state in [
                        crate::schema::enums::state_mask::HOVER,
                        crate::schema::enums::state_mask::FOCUS,
                    ] {
                        self.store.set(
                            rslot,
                            PropertyId(prop::BACKGROUND_COLOR),
                            StateMask(state),
                            Value::Fixed(hover),
                        );
                    }
                } else {
                    self.menu_words(rslot, prop::DISABLED, [1, 0, 0, 0]);
                }
                // the check column
                if let Some((_, mark)) = self.menu_node(NodeType::Path, Some(row)) {
                    for (p, w) in [
                        (prop::WIDTH, px(12.0)),
                        (prop::HEIGHT, px(12.0)),
                        (prop::VIEW_BOX, [0, 0, 12.0f32.to_bits(), 12.0f32.to_bits()]),
                        (prop::FILL_COLOR, [0; 4]),
                        (
                            prop::STROKE_COLOR,
                            if checked {
                                color("text/primary")
                            } else {
                                [0; 4]
                            },
                        ),
                        (prop::STROKE_WIDTH, [1.5f32.to_bits(), 0, 0, 0]),
                    ] {
                        self.menu_words(mark, p, w);
                    }
                    self.menu_data(mark, prop::PATH_DATA, b"M2.5 6.2L5 8.5L9.5 3.5");
                }
            }
            if let Some((_, text)) = self.menu_node(NodeType::Text, Some(row)) {
                self.menu_data(text, prop::TEXT, label.as_bytes());
                self.menu_words(text, prop::FLEX_GROW, [1.0f32.to_bits(), 0, 0, 0]);
                let ink = if !enabled || header {
                    color("text/disabled")
                } else {
                    color("text/primary")
                };
                self.menu_words(text, prop::COLOR, ink);
                if let Some(t) = &body {
                    for (p, v) in super::instance::typography_values(t) {
                        self.store.set(text, PropertyId(p), StateMask::BASE, v);
                    }
                }
            }
            // spec 07 `item_shortcut`: the first chord, at the end of the row; a submenu
            // entry does not answer to it (`item_choosable`), so it shows none
            let apple = matches!(self.info.platform, platform::MACOS | platform::IOS);
            if let Some(&(key, mods)) = self.chords(item).first()
                && !header
                && kind != menu_item_kind::SUBMENU
                && let Some(shown) = chord_label(key, mods, apple)
                && let Some((_, keys)) = self.menu_node(NodeType::Text, Some(row))
            {
                self.menu_data(keys, prop::TEXT, shown.as_bytes());
                let ink = if enabled {
                    color("text/secondary")
                } else {
                    color("text/disabled")
                };
                self.menu_words(keys, prop::COLOR, ink);
                if let Some(t) = &body {
                    for (p, v) in super::instance::typography_values(t) {
                        self.store.set(keys, PropertyId(p), StateMask::BASE, v);
                    }
                }
            }
            if kind == menu_item_kind::SUBMENU
                && let Some((_, chevron)) = self.menu_node(NodeType::Path, Some(row))
            {
                for (p, w) in [
                    (prop::WIDTH, px(12.0)),
                    (prop::HEIGHT, px(12.0)),
                    (prop::VIEW_BOX, [0, 0, 12.0f32.to_bits(), 12.0f32.to_bits()]),
                    (prop::FILL_COLOR, [0; 4]),
                    (prop::STROKE_COLOR, color("text/secondary")),
                    (prop::STROKE_WIDTH, [1.5f32.to_bits(), 0, 0, 0]),
                ] {
                    self.menu_words(chevron, p, w);
                }
                self.menu_data(chevron, prop::PATH_DATA, b"M4.5 3L7.5 6L4.5 9");
            }
            rows.push((row, item));
        }
        self.layout_touch(oslot, None);
        self.menu_words(oslot, prop::OPEN, [1, 0, 0, 0]);
        self.menus.shown.push(Shown {
            overlay,
            menu,
            rows,
            parent: beside.map(|(_, parent)| parent),
            input,
            own_menu,
        });
        // spec 16.5: a menu opens at once and takes focus on its first item
        self.overlays_sync();
        Some(overlay)
    }

    /// The rows of the menus shown, in order (for tests).
    #[cfg(test)]
    pub(super) fn menus_rows(&self) -> Vec<u32> {
        self.menus
            .shown
            .iter()
            .flat_map(|m| m.rows.iter().map(|(r, _)| *r))
            .collect()
    }

    /// Whether `node` is a `menu_item`.
    pub(super) fn is_menu_item(&self, node: u32) -> bool {
        self.nodes
            .slot(NodeId(node))
            .and_then(|s| self.nodes.node_type(s))
            == Some(NodeType::MenuItem)
    }

    /// Whether choosing `item` does something now: enabled and no separator, header or
    /// submenu.
    fn item_choosable(&self, item: u32) -> bool {
        self.nodes.slot(NodeId(item)).is_some_and(|s| {
            self.words(s, prop::ITEM_ENABLED)[0] != 0
                && !matches!(
                    self.words(s, prop::ITEM_KIND)[0],
                    menu_item_kind::SEPARATOR | menu_item_kind::HEADER | menu_item_kind::SUBMENU
                )
        })
    }

    /// Spec 08.5 stage 4: the entries of `indexed` (nodes with shortcuts) whose
    /// `item_shortcut` is active in `window`: those of the menus open in it, topmost first,
    /// and those of its `menu_bar` and the app's `app_menu_bar` with their submenus, unless a
    /// modal overlay blocks the window's shortcuts (spec 13.4).
    pub(super) fn menu_shortcut_items(
        &self,
        window: u32,
        indexed: &IdSet<u32>,
    ) -> (Vec<u32>, Vec<u32>) {
        if !indexed.iter().any(|&n| self.is_menu_item(n)) {
            return (Vec::new(), Vec::new());
        }
        let mut seen: IdSet<u32> = IdSet::default();
        let mut open = Vec::new();
        for shown in self.menus.shown.iter().rev() {
            if self.overlay_owner(shown.overlay) != Some(window) {
                continue;
            }
            for &(_, item) in &shown.rows {
                if indexed.contains(&item) && self.item_choosable(item) && seen.insert(item) {
                    open.push(item);
                }
            }
        }
        let mut bar = Vec::new();
        if self.modal_overlay(window).is_none() {
            let bar_of = |node: u32, p: u16| {
                self.nodes
                    .slot(NodeId(node))
                    .map_or(0, |s| self.words(s, p)[0])
            };
            let roots = [
                bar_of(window, prop::MENU_BAR),
                bar_of(NodeId::APP.0, prop::APP_MENU_BAR),
            ];
            let mut menus: VecDeque<u32> = roots.into_iter().filter(|&m| m != 0).collect();
            let mut visited: IdSet<u32> = IdSet::default();
            // rule N6: a bounded walk, also through menus that are their own submenus
            while let Some(menu) = menus.pop_front() {
                if visited.len() >= MAX_DEPTH * 4 || !visited.insert(menu) {
                    continue;
                }
                let Some(mslot) = self.nodes.slot(NodeId(menu)) else {
                    continue;
                };
                if self.nodes.node_type(mslot) != Some(NodeType::Menu) {
                    continue;
                }
                for child in self.nodes.children(mslot).take(MAX_ITEMS) {
                    let item = self.nodes.id(child).0;
                    if self.words(child, prop::ITEM_KIND)[0] == menu_item_kind::SUBMENU {
                        let sub = self.words(child, prop::SUBMENU)[0];
                        if sub != 0 {
                            menus.push_back(sub);
                        }
                    }
                    if indexed.contains(&item) && self.item_choosable(item) && seen.insert(item) {
                        bar.push(item);
                    }
                }
            }
        }
        (open, bar)
    }

    /// A shortcut chose `node`: for a `menu_item`, its row in an open menu is chosen, else
    /// `MENU_ACTIVATED` goes out (spec 07 `item_shortcut`). False for other nodes.
    pub(super) fn menu_item_by_shortcut(&mut self, node: u32) -> bool {
        if !self.is_menu_item(node) {
            return false;
        }
        let row = self
            .menus
            .shown
            .iter()
            .rev()
            .find_map(|m| m.rows.iter().find(|(_, i)| *i == node).map(|(r, _)| *r));
        if let Some(row) = row
            && self.menu_row_activated(row)
        {
            return true;
        }
        let mut e = Event::new(event_type::MENU_ACTIVATED);
        e.node = node;
        e.node_bound = true;
        self.events.push(e);
        true
    }

    /// Whether an overlay is a menu the core shows (its events stay internal).
    pub(super) fn is_core_menu(&self, overlay: u32) -> bool {
        self.menus.shown.iter().any(|m| m.overlay == overlay)
    }

    /// A core menu overlay closed: it is destroyed at the next frame.
    pub(super) fn core_menu_closed(&mut self, overlay: u32) {
        let Some(at) = self.menus.shown.iter().position(|m| m.overlay == overlay) else {
            return;
        };
        let shown = self.menus.shown.remove(at);
        self.menus.doomed.push(shown.overlay);
        self.menus.doomed.extend(shown.own_menu);
    }

    /// Destroys the nodes of closed menus (stage 6, before layout).
    pub(super) fn destroy_closed_menus(&mut self) {
        for id in std::mem::take(&mut self.menus.doomed) {
            if let Some(slot) = self.nodes.slot(NodeId(id)) {
                self.overlay_destroying(id);
                let gone = self.nodes.destroy(slot);
                self.forget(&gone);
            }
        }
    }

    /// `SHOW_CONTEXT_MENU` (spec 06): node = menu, a = window, f32[0..1] position.
    pub(super) fn show_context_menu(
        &mut self,
        r: crate::parser::Record,
    ) -> Result<(), super::Diagnostic> {
        let slot = self.slot(r.node)?;
        let window = r.a;
        let is_window = self
            .nodes
            .slot(NodeId(window))
            .and_then(|s| self.nodes.node_type(s))
            == Some(NodeType::Window);
        if self.nodes.node_type(slot) != Some(NodeType::Menu) || !is_window {
            return Err(super::diag(
                super::D::WrongNodeType,
                r.node,
                format!(
                    "node {}: SHOW_CONTEXT_MENU needs a menu and a window",
                    r.node
                ),
            ));
        }
        let at = [r.v_f32(0), r.v_f32(1)].map(|v| if v.is_finite() { v } else { 0.0 });
        // a new context menu replaces the open ones
        self.close_all_menus();
        self.open_menu(r.node, window, at, None, None, None);
        Ok(())
    }

    /// A context menu is asked for in `window` at `at` for the nodes of `path` (deepest
    /// first): `CONTEXT_MENU` to the nearest node that wants it, else an input's standard
    /// menu (spec 12.7, 13.2). True when something happened.
    pub(super) fn context_menu_request(
        &mut self,
        window: u32,
        path: &[u32],
        at: [f32; 2],
        source: u32,
    ) -> bool {
        let mask = crate::schema::enums::event_mask::CONTEXT_MENU;
        // the nearest node decides: one that asks for CONTEXT_MENU, or an input (spec 12.7)
        let Some(&target) = path.iter().find(|&&n| {
            self.nodes.slot(NodeId(n)).is_some_and(|s| {
                self.words(s, prop::EVENTS)[0] & mask != 0
                    || self.nodes.node_type(s) == Some(NodeType::Input)
            })
        }) else {
            return false;
        };
        // a new context menu replaces the open ones
        self.close_all_menus();
        let wants = self
            .nodes
            .slot(NodeId(target))
            .is_some_and(|s| self.words(s, prop::EVENTS)[0] & mask != 0);
        if wants {
            let node = target;
            let local = self.local(node, at);
            let mut e = Event::new(event_type::CONTEXT_MENU);
            e.node = node;
            e.node_bound = true;
            e.a = source;
            e.v = [local[0], local[1], at[0], at[1]].map(f32::to_bits);
            self.events.push(e);
            return true;
        }
        self.standard_menu(window, target, at)
    }

    /// The standard context menu of an input (spec 12.7).
    fn standard_menu(&mut self, window: u32, input: u32, at: [f32; 2]) -> bool {
        if self.menus.shown.len() >= MAX_DEPTH {
            return false;
        }
        // the menu acts on the input: it gets focus first, so focus comes back to it
        if self.focused_node(window) != Some(input) && self.can_focus(input) {
            self.focus_programmatic(window, input, crate::schema::enums::focus_reason::POINTER);
        }
        let Some(enabled) = self.input_menu_state(input) else {
            return false;
        };
        let labels = standard_labels(&super::platform_info::locale());
        let Some((menu, _)) = self.menu_node(NodeType::Menu, None) else {
            return false;
        };
        let roles = [
            menu_system_role::UNDO,
            menu_system_role::CUT,
            menu_system_role::COPY,
            menu_system_role::PASTE,
            menu_system_role::DELETE,
            menu_system_role::SELECT_ALL,
        ];
        for (i, (label, sys)) in labels.iter().zip(roles).enumerate() {
            if (i == 1 || i == 5)
                && let Some((_, sep)) = self.menu_node(NodeType::MenuItem, Some(menu))
            {
                self.menu_words(sep, prop::ITEM_KIND, [menu_item_kind::SEPARATOR, 0, 0, 0]);
            }
            let Some((_, item)) = self.menu_node(NodeType::MenuItem, Some(menu)) else {
                break;
            };
            self.menu_data(item, prop::ITEM_LABEL, label.as_bytes());
            self.menu_words(item, prop::SYSTEM_ROLE, [sys, 0, 0, 0]);
            self.menu_words(item, prop::ITEM_ENABLED, [u32::from(enabled[i]), 0, 0, 0]);
        }
        if self
            .open_menu(menu, window, at, None, Some(input), Some(menu))
            .is_none()
        {
            // not shown: its nodes go at the next frame
            self.menus.doomed.push(menu);
            return false;
        }
        true
    }

    /// Closes every menu the core shows.
    fn close_all_menus(&mut self) {
        let roots: Vec<u32> = self
            .menus
            .shown
            .iter()
            .filter(|m| m.parent.is_none())
            .map(|m| m.overlay)
            .collect();
        for root in roots {
            self.close_core_menu(root);
        }
    }

    /// The app destroyed a node: a menu showing it (its `menu` or one of its items) closes.
    pub(super) fn menu_node_destroyed(&mut self, id: u32) {
        let hit: Vec<u32> = self
            .menus
            .shown
            .iter()
            .filter(|m| m.menu == id || m.rows.iter().any(|(_, item)| *item == id))
            .map(|m| m.overlay)
            .collect();
        for overlay in hit {
            let root = self.menu_root(overlay);
            self.close_core_menu(root);
        }
    }

    /// Whether a node is a row of a menu the core shows.
    pub(super) fn is_menu_row(&self, node: u32) -> bool {
        self.menus
            .shown
            .iter()
            .any(|m| m.rows.iter().any(|(r, _)| *r == node))
    }

    /// The next committed text is a space typed with the Space that chose a menu entry.
    pub(super) fn menu_swallow_space(&mut self, on: bool) {
        self.menus.swallow_space = on;
    }

    /// Whether committed `text` is that space (it is dropped once).
    pub(super) fn menu_swallows(&mut self, text: &str) -> bool {
        std::mem::take(&mut self.menus.swallow_space) && text == " "
    }

    /// A menu row was triggered: a submenu opens, the standard menu acts on its input, any
    /// other item reports `MENU_ACTIVATED` (spec 08); the menus close. True for menu rows.
    pub(super) fn menu_row_activated(&mut self, row: u32) -> bool {
        let Some(at) = self
            .menus
            .shown
            .iter()
            .position(|m| m.rows.iter().any(|(r, _)| *r == row))
        else {
            return false;
        };
        let shown = self.menus.shown[at].clone();
        let Some(&(_, item)) = shown.rows.iter().find(|(r, _)| *r == row) else {
            return true;
        };
        let Some(islot) = self.nodes.slot(NodeId(item)) else {
            return true;
        };
        // the item may have changed since the menu opened
        let kind = self.words(islot, prop::ITEM_KIND)[0];
        if self.words(islot, prop::ITEM_ENABLED)[0] == 0
            || matches!(kind, menu_item_kind::SEPARATOR | menu_item_kind::HEADER)
        {
            return true;
        }
        if kind == menu_item_kind::SUBMENU {
            self.open_submenu(row);
            return true;
        }
        let sys = self.words(islot, prop::SYSTEM_ROLE)[0];
        // the whole chain closes; focus goes back where it was before the first menu
        let root = self.menu_root(shown.overlay);
        self.close_core_menu(root);
        match self.menus_input(&shown) {
            Some(input) if sys != menu_system_role::NONE => self.input_menu_action(input, sys),
            _ => {
                let mut e = Event::new(event_type::MENU_ACTIVATED);
                e.node = item;
                e.node_bound = true;
                self.events.push(e);
            }
        }
        true
    }

    fn menus_input(&self, shown: &Shown) -> Option<u32> {
        let mut cur = Some(shown.clone());
        let mut steps = 0;
        while let Some(m) = cur {
            if m.input.is_some() || steps > MAX_DEPTH {
                return m.input;
            }
            steps += 1;
            cur = m
                .parent
                .and_then(|p| self.menus.shown.iter().find(|s| s.overlay == p).cloned());
        }
        None
    }

    /// The first menu of a chain of submenus.
    fn menu_root(&self, overlay: u32) -> u32 {
        let mut cur = overlay;
        for _ in 0..=MAX_DEPTH {
            match self
                .menus
                .shown
                .iter()
                .find(|m| m.overlay == cur)
                .and_then(|m| m.parent)
            {
                Some(p) => cur = p,
                None => break,
            }
        }
        cur
    }

    /// Closes a core menu and its submenus without events of internal nodes.
    fn close_core_menu(&mut self, overlay: u32) {
        if let Some(slot) = self.nodes.slot(NodeId(overlay)) {
            self.menu_words(slot, prop::OPEN, [0; 4]);
        }
        self.overlays_sync();
    }

    /// Opens the submenu of a row beside it (Enter, Space, a click or the right arrow).
    fn open_submenu(&mut self, row: u32) {
        let Some(shown) = self
            .menus
            .shown
            .iter()
            .find(|m| m.rows.iter().any(|(r, _)| *r == row))
            .cloned()
        else {
            return;
        };
        let Some(&(_, item)) = shown.rows.iter().find(|(r, _)| *r == row) else {
            return;
        };
        let Some(islot) = self.nodes.slot(NodeId(item)) else {
            return;
        };
        let sub = self.words(islot, prop::SUBMENU)[0];
        let is_menu = self
            .nodes
            .slot(NodeId(sub))
            .and_then(|s| self.nodes.node_type(s))
            == Some(NodeType::Menu);
        // one submenu per menu at a time
        let open_children: Vec<u32> = self
            .menus
            .shown
            .iter()
            .filter(|m| m.parent == Some(shown.overlay))
            .map(|m| m.overlay)
            .collect();
        for child in open_children {
            self.close_core_menu(child);
        }
        if !is_menu {
            return;
        }
        let Some(window) = self.overlay_owner(shown.overlay) else {
            return;
        };
        self.open_menu(
            sub,
            window,
            [0.0; 2],
            Some((row, shown.overlay)),
            shown.input,
            None,
        );
    }

    /// Keys in a core menu: the right arrow opens a row's submenu, the left arrow closes a
    /// submenu (spec 16.5: the arrow key group of menus). True when used.
    pub(super) fn menu_key(&mut self, focused: Option<u32>, logical: u32) -> bool {
        let Some(row) = focused else {
            return false;
        };
        let Some(shown) = self
            .menus
            .shown
            .iter()
            .find(|m| m.rows.iter().any(|(r, _)| *r == row))
            .cloned()
        else {
            return false;
        };
        // the left and right arrows belong to the menu: they never move between its rows
        match logical {
            super::focus::key::RIGHT => {
                let sub = shown
                    .rows
                    .iter()
                    .find(|(r, _)| *r == row)
                    .and_then(|(_, item)| self.nodes.slot(NodeId(*item)))
                    .is_some_and(|s| self.words(s, prop::ITEM_KIND)[0] == menu_item_kind::SUBMENU);
                if sub {
                    self.open_submenu(row);
                }
                true
            }
            super::focus::key::LEFT => {
                if shown.parent.is_some() {
                    self.close_core_menu(shown.overlay);
                }
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_keys_leave_the_label() {
        assert_eq!(plain_label("&File"), "File");
        assert_eq!(plain_label("Save && Close"), "Save & Close");
        assert_eq!(plain_label("&&&x"), "&x");
        assert_eq!(standard_labels("de-DE")[1], "Ausschneiden");
        assert_eq!(standard_labels("xx")[5], "Select All");
    }

    fn chord_label_or_empty(key: u32, mods: u32, apple: bool) -> String {
        chord_label(key, mods, apple).unwrap_or_default()
    }

    #[test]
    fn shortcuts_read_like_the_platform_writes_them() {
        let s = u32::from(b's');
        assert_eq!(chord_label_or_empty(s, modifiers::PRIMARY, false), "Ctrl+S");
        assert_eq!(
            chord_label_or_empty(s, modifiers::PRIMARY | modifiers::SHIFT, true),
            "\u{21E7}\u{2318}S"
        );
        assert_eq!(chord_label_or_empty(0x0011_0104, 0, false), "F5");
        assert_eq!(
            chord_label_or_empty(0x0011_0004, modifiers::ALT, false),
            "Alt+Del"
        );
        assert_eq!(
            chord_label_or_empty(0x0011_000E, modifiers::CTRL, true),
            "\u{2303}\u{2191}"
        );
        assert_eq!(
            chord_label_or_empty(u32::from(b'+'), modifiers::PRIMARY, false),
            "Ctrl++"
        );
        assert_eq!(
            chord_label_or_empty(0x0011_0021, modifiers::PRIMARY, false),
            "Ctrl+Volume Up"
        );
        // a key without a name shows no shortcut at all, not a bare "Ctrl+"
        assert_eq!(chord_label(0x0011_FFFF, modifiers::PRIMARY, false), None);
    }
}
