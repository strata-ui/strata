//! Input of the native component DataGrid (spec 21.5): selection and focus by pointer and
//! keyboard, tree expansion, sorting, resizing and reordering columns, type-ahead.

use super::Kernel;
use super::datagrid::{CELL_PADDING, HeaderPress, INDENT, Params};
use super::focus::key;
use super::input::PointerInput;
use crate::resource::grid_data::{self as data, Column};
use crate::resource::template::Fixed;
use crate::schema::NodeId;
use crate::schema::enums::{
    activate_source, host_pointer_kind, modifiers, mouse_button, platform, selection_mode,
};

/// A press within this many px of a header's right edge resizes the column.
const RESIZE_EDGE: f32 = 5.0;
/// A header press that moves this far is a drag (reorder), not a click (sort).
const DRAG_DISTANCE: f32 = 4.0;
/// Typed text older than this starts a new type-ahead search.
const TYPE_AHEAD_MS: f64 = 1000.0;
/// The longest type-ahead text, in characters.
const MAX_TYPED: usize = 64;

/// How a row press or a move changes the selection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    /// Only this row.
    Only,
    /// The range from the anchor.
    Range,
    /// This row added or taken out.
    Toggle,
    /// Focus moves, the selection stays.
    Keep,
}

impl Kernel {
    /// The modifier of single-selection clicks and of primary+A: Cmd on Apple platforms.
    fn grid_primary(&self) -> u32 {
        if matches!(self.info.platform, platform::MACOS | platform::IOS) {
            modifiers::META
        } else {
            modifiers::CTRL
        }
    }

    /// Moves the focused row, changes the selection per `pick` and keeps the row visible.
    fn grid_go(&mut self, id: u32, p: &Params, row: u32, pick: Pick) {
        if p.row_count == 0 {
            return;
        }
        let row = row.min(p.row_count - 1);
        // the app's own focused row is the anchor until the user starts a range
        let anchor = self
            .instances
            .grids
            .get(&id)
            .and_then(|g| g.anchor)
            .unwrap_or(p.focused.min(p.row_count - 1));
        let multiple = p.mode == selection_mode::MULTIPLE;
        match pick {
            Pick::Range if multiple => self.grid_select(id, p, &data::span(anchor, row)),
            Pick::Toggle if multiple => self.grid_select(id, p, &data::toggle(&p.selection, row)),
            Pick::Keep => {}
            _ => self.grid_select(id, p, &data::span(row, row)),
        }
        if let Some(g) = self.instances.grids.get_mut(&id) {
            g.anchor = Some(if pick == Pick::Range && multiple {
                anchor
            } else {
                row
            });
        }
        self.grid_set(id, "focused_row", Fixed::Words([row, 0, 0, 0]));
        self.grid_reveal(id, p, row);
    }

    /// Scrolls the rows so `row` is visible.
    fn grid_reveal(&mut self, id: u32, p: &Params, row: u32) {
        let Some(body) = self.slot_node(id, 0) else {
            return;
        };
        let Some(slot) = self.nodes.slot(NodeId(body)) else {
            return;
        };
        let Some(view) = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.rect(body))
        else {
            return;
        };
        let (pos, _) = self.layout_scroll(body).unwrap_or(([0.0; 2], [0.0; 2]));
        #[expect(
            clippy::cast_precision_loss,
            reason = "row offsets are approximate past 2^24"
        )]
        let top = row as f32 * p.step();
        let target = if top < pos[1] {
            top
        } else if top + p.step() > pos[1] + view.height {
            top + p.step() - view.height
        } else {
            return;
        };
        self.scroll_by_behavior(slot, body, [pos[0], target], 0);
    }

    /// Rows per page: the rows that fit the visible height.
    fn grid_page(&self, id: u32, p: &Params) -> u32 {
        let height = self
            .slot_node(id, 0)
            .and_then(|b| self.layout.get().and_then(Option::as_ref)?.rect(b))
            .map_or(0.0, |r| r.height);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a page is a small positive row count"
        )]
        let rows = (height / p.step()).floor().max(1.0) as u32;
        rows
    }

    /// Keys of a focused grid (spec 21.5); true when used.
    pub(super) fn grid_key(&mut self, id: u32, logical: u32, mods: u32) -> bool {
        // a focusable node in a cell keeps its own keys
        let own = self
            .nodes
            .slot(NodeId(id))
            .and_then(|s| self.window_of_slot(s))
            .and_then(|w| self.focused_in(w))
            == Some(id);
        if !own || mods & (modifiers::ALT | modifiers::META) & !self.grid_primary() != 0 {
            return false;
        }
        let Some(p) = self.grid_params(id) else {
            return false;
        };
        if p.row_count == 0 {
            return false;
        }
        let primary = self.grid_primary();
        let plain = mods & (modifiers::SHIFT | modifiers::CTRL | modifiers::META) == 0;
        let shift = mods & modifiers::SHIFT != 0;
        let pick = if shift {
            Pick::Range
        } else if mods & primary != 0 {
            Pick::Keep
        } else {
            Pick::Only
        };
        let last = p.row_count - 1;
        let at = p.focused.min(last);
        let page = self.grid_page(id, &p);
        let target = match logical {
            key::UP => at.saturating_sub(1),
            key::DOWN => at.saturating_add(1).min(last),
            key::HOME => 0,
            key::END => last,
            key::PAGE_UP => at.saturating_sub(page),
            key::PAGE_DOWN => at.saturating_add(page).min(last),
            key::ENTER if plain => {
                self.grid_activate(id, at, activate_source::KEYBOARD);
                return true;
            }
            // during a type-ahead search a space is part of the text
            key::SPACE | key::SPACE_NAMED if self.grid_typing(id) => return false,
            key::SPACE | key::SPACE_NAMED if mods & modifiers::SHIFT == 0 => {
                let pick = if p.mode == selection_mode::MULTIPLE {
                    Pick::Toggle
                } else {
                    Pick::Only
                };
                self.grid_go(id, &p, at, pick);
                return true;
            }
            _ if mods & primary != 0
                && (logical == u32::from('a') || logical == u32::from('A')) =>
            {
                if p.mode == selection_mode::MULTIPLE {
                    self.grid_select(id, &p, &[(0, p.row_count)]);
                }
                return true;
            }
            key::RIGHT | key::LEFT if p.tree => return self.grid_tree_key(id, &p, logical),
            _ => return false,
        };
        self.grid_go(id, &p, target, pick);
        true
    }

    /// Right expands or goes to the first child, left collapses or goes to the parent.
    fn grid_tree_key(&mut self, id: u32, p: &Params, logical: u32) -> bool {
        let at = p.focused.min(p.row_count - 1);
        let open = data::contains(&p.expanded, at);
        let has_children = data::contains(&p.expandable, at);
        if logical == key::RIGHT {
            if has_children && !open {
                self.grid_expand(id, p, at, true);
            } else if has_children {
                self.grid_go(id, p, at + 1, Pick::Only);
            }
            return true;
        }
        if open {
            self.grid_expand(id, p, at, false);
            return true;
        }
        // the parent: the nearest row above with a lower level, among the loaded rows
        let level = p.level(at);
        if level == 0 {
            return true;
        }
        let loaded = u32::try_from(p.levels.len()).unwrap_or(u32::MAX);
        let parent = (p.first..at.min(p.first.saturating_add(loaded)))
            .rev()
            .find(|r| p.level(*r) < level);
        if let Some(parent) = parent {
            self.grid_go(id, p, parent, Pick::Only);
        }
        true
    }

    /// Whether a type-ahead search is going on (text typed within the last second).
    fn grid_typing(&self, id: u32) -> bool {
        let now = self.now_ms();
        self.instances
            .grids
            .get(&id)
            .is_some_and(|g| !g.typed.0.is_empty() && now - g.typed.1 <= TYPE_AHEAD_MS)
    }

    /// Expands or collapses `row` (`VALUE_CHANGED` of `row_expanded`).
    fn grid_expand(&mut self, id: u32, p: &Params, row: u32, open: bool) {
        if data::contains(&p.expanded, row) == open {
            return;
        }
        let ranges = data::toggle(&p.expanded, row);
        self.grid_set(
            id,
            "row_expanded",
            Fixed::Bytes(data::encode_ranges(&ranges)),
        );
    }

    /// Committed text on a focused grid: jumps to the next loaded row whose first cell
    /// starts with the typed text (spec 21.5). True when a row matched.
    pub(super) fn grid_text(&mut self, id: u32, text: &str) -> bool {
        let Some(p) = self.grid_params(id) else {
            return false;
        };
        let now = self.now_ms();
        let Some(g) = self.instances.grids.get_mut(&id) else {
            return false;
        };
        if now - g.typed.1 > TYPE_AHEAD_MS {
            g.typed.0.clear();
        }
        // the Space that toggled a row also commits a space: no search of its own
        if g.typed.0.is_empty() && text.trim().is_empty() {
            return false;
        }
        if g.typed.0.chars().count() + text.chars().count() > MAX_TYPED {
            return false;
        }
        g.typed.0.push_str(text);
        g.typed.1 = now;
        let wanted = g.typed.0.to_lowercase();
        let rows = self.grid_loaded_rows(id, &p);
        if rows.is_empty() {
            return false;
        }
        // a new search starts after the focused row; a longer one may stay on it
        let start = rows
            .iter()
            .position(|(r, _)| *r == p.focused)
            .map_or(0, |i| if wanted.chars().count() > 1 { i } else { i + 1 });
        let found = (0..rows.len())
            .map(|k| &rows[(start + k) % rows.len()])
            .find(|(_, first)| first.to_lowercase().starts_with(&wanted))
            .map(|(r, _)| *r);
        if let Some(row) = found {
            self.grid_go(id, &p, row, Pick::Only);
            return true;
        }
        false
    }

    /// The loaded rows with the text of their first cell.
    fn grid_loaded_rows(&self, id: u32, p: &Params) -> Vec<(u32, String)> {
        let Some(body) = self
            .slot_node(id, 0)
            .and_then(|b| self.nodes.slot(NodeId(b)))
        else {
            return Vec::new();
        };
        self.nodes
            .children(body)
            .enumerate()
            .map(|(k, row)| {
                let index = p.first.saturating_add(u32::try_from(k).unwrap_or(u32::MAX));
                let first = self
                    .nodes
                    .children(row)
                    .next()
                    .map(|cell| self.grid_text_of(cell))
                    .unwrap_or_default();
                (index, first)
            })
            .collect()
    }

    /// The text of the first text node at or below `slot` (depth first, bounded).
    fn grid_text_of(&self, slot: crate::nodes::Slot) -> String {
        let mut stack = vec![slot];
        let mut seen = 0;
        while let Some(s) = stack.pop() {
            seen += 1;
            if seen > 256 {
                break;
            }
            if self.nodes.node_type(s) == Some(crate::schema::NodeType::Text) {
                return self.text(s, crate::schema::prop::TEXT);
            }
            let children: Vec<_> = self.nodes.children(s).collect();
            stack.extend(children.into_iter().rev());
        }
        String::new()
    }

    /// The pointer on grids (spec 21.5): rows select and activate, the tree's expanders
    /// toggle, headers sort, resize and reorder.
    pub(super) fn grid_pointer(&mut self, input: &PointerInput, pointer: u32, path: &[u32]) {
        match input.kind {
            host_pointer_kind::DOWN => {
                let Some(&id) = path.iter().find(|n| self.is_grid(**n)) else {
                    return;
                };
                if self.nodes.slot(NodeId(id)).is_none_or(|s| self.disabled(s)) {
                    return;
                }
                if self.grid_header_down(id, input, pointer, path) {
                    return;
                }
                self.grid_row_down(id, input, path);
            }
            host_pointer_kind::MOVE => self.grid_header_move(pointer, input.position[0]),
            host_pointer_kind::UP => self.grid_header_up(pointer, input.position[0], true),
            host_pointer_kind::CANCEL => self.grid_header_up(pointer, input.position[0], false),
            _ => {}
        }
    }

    /// A press on a header cell; true when it was one.
    fn grid_header_down(
        &mut self,
        id: u32,
        input: &PointerInput,
        pointer: u32,
        path: &[u32],
    ) -> bool {
        let Some(g) = self.instances.grids.get(&id) else {
            return false;
        };
        let Some(column) = g.header.iter().position(|[cell, ..]| path.contains(cell)) else {
            return false;
        };
        let cell = g.header[column][0];
        if input.button != mouse_button::PRIMARY {
            return true;
        }
        let Some(p) = self.grid_params(id) else {
            return true;
        };
        let Some(c) = p.columns.get(column) else {
            return true;
        };
        let rect = self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.rect(cell));
        let resize = c.has(data::RESIZABLE)
            && rect.is_some_and(|r| input.position[0] >= r.x + r.width - RESIZE_EDGE);
        let width = c.width;
        if let Some(g) = self.instances.grids.get_mut(&id) {
            g.press = Some(HeaderPress {
                pointer,
                column,
                x: input.position[0],
                width,
                resize,
                moved: false,
            });
        }
        true
    }

    /// The grid a header press of `pointer` belongs to.
    fn grid_pressed(&self, pointer: u32) -> Option<(u32, HeaderPress)> {
        let mut grids: Vec<(u32, HeaderPress)> = self
            .instances
            .grids
            .iter()
            .filter_map(|(id, g)| g.press.filter(|p| p.pointer == pointer).map(|p| (*id, p)))
            .collect();
        grids.sort_unstable_by_key(|(id, _)| *id);
        grids.pop()
    }

    /// A header press moves: a resize follows the pointer, a drag is noted.
    fn grid_header_move(&mut self, pointer: u32, x: f32) {
        let Some((id, press)) = self.grid_pressed(pointer) else {
            return;
        };
        if !press.resize {
            if (x - press.x).abs() >= DRAG_DISTANCE
                && let Some(Some(pr)) = self.instances.grids.get_mut(&id).map(|g| g.press.as_mut())
            {
                pr.moved = true;
            }
            return;
        }
        let Some(p) = self.grid_params(id) else {
            return;
        };
        let mut columns = p.columns.clone();
        if let Some(c) = columns.get_mut(press.column) {
            c.width = c.clamp(press.width + x - press.x);
        }
        self.grid_set(id, "columns", Fixed::Bytes(data::encode_columns(&columns)));
    }

    /// A header press ends: a click sorts, a drag reorders.
    fn grid_header_up(&mut self, pointer: u32, x: f32, released: bool) {
        let Some((id, press)) = self.grid_pressed(pointer) else {
            return;
        };
        if let Some(g) = self.instances.grids.get_mut(&id) {
            g.press = None;
        }
        if !released || press.resize {
            return;
        }
        let Some(p) = self.grid_params(id) else {
            return;
        };
        let Some(c) = p.columns.get(press.column) else {
            return;
        };
        if press.moved {
            if c.has(data::REORDERABLE) {
                self.grid_reorder(id, &p, press.column, x);
            }
            return;
        }
        if !c.has(data::SORTABLE) {
            return;
        }
        // ascending, descending, none
        #[expect(clippy::cast_precision_loss, reason = "column indices are small")]
        let column = press.column as f32;
        let same = (p.sort[0] - column).abs() < 0.5;
        let direction = match p.sort[1] {
            d if same && d > 0.0 => -1.0_f32,
            d if same && d < 0.0 => 0.0,
            _ => 1.0,
        };
        let value = Fixed::Words([column.to_bits(), direction.to_bits(), 0, 0]);
        self.grid_set(id, "sort", value);
    }

    /// Moves column `from` to where `x` lies among the header cells.
    fn grid_reorder(&mut self, id: u32, p: &Params, from: usize, x: f32) {
        let Some(g) = self.instances.grids.get(&id) else {
            return;
        };
        let layout = self.layout.get().and_then(Option::as_ref);
        let centers: Vec<f32> = g
            .header
            .iter()
            .map(|[cell, ..]| {
                layout
                    .and_then(|l| l.rect(*cell))
                    .map_or(f32::MAX, |r| r.x + r.width / 2.0)
            })
            .collect();
        // the first shown column whose center lies right of the pointer; hidden columns
        // have no place of their own
        let shown = |i: usize| p.columns.get(i).is_some_and(|c| !c.has(data::HIDDEN));
        let to = (0..p.columns.len())
            .find(|&i| shown(i) && centers.get(i).is_some_and(|c| *c >= x))
            .unwrap_or(p.columns.len());
        let to = if to > from { to - 1 } else { to };
        if to == from {
            return;
        }
        let mut columns: Vec<Column> = p.columns.clone();
        let moved = columns.remove(from);
        columns.insert(to.min(columns.len()), moved);
        self.grid_set(id, "columns", Fixed::Bytes(data::encode_columns(&columns)));
    }

    /// A press on a row: the expander toggles, otherwise the selection follows the
    /// modifiers, and a second press soon after activates.
    fn grid_row_down(&mut self, id: u32, input: &PointerInput, path: &[u32]) {
        let Some(p) = self.grid_params(id) else {
            return;
        };
        let Some(body) = self.slot_node(id, 0) else {
            return;
        };
        let Some(k) = path
            .iter()
            .position(|n| *n == body)
            .and_then(|i| i.checked_sub(1))
        else {
            return;
        };
        let row_node = path[k];
        let Some(index) = self.nodes.slot(NodeId(body)).and_then(|b| {
            self.nodes
                .children(b)
                .position(|s| self.nodes.id(s).0 == row_node)
        }) else {
            return;
        };
        let row = p
            .first
            .saturating_add(u32::try_from(index).unwrap_or(u32::MAX));
        if row >= p.row_count {
            return;
        }
        if input.button == mouse_button::PRIMARY && self.grid_on_expander(&p, row_node, row, input)
        {
            self.grid_expand(id, &p, row, !data::contains(&p.expanded, row));
            return;
        }
        let primary = self.grid_primary();
        match input.button {
            mouse_button::PRIMARY => {
                let pick = if input.modifiers & modifiers::SHIFT != 0 {
                    Pick::Range
                } else if input.modifiers & primary != 0 {
                    Pick::Toggle
                } else {
                    Pick::Only
                };
                self.grid_go(id, &p, row, pick);
                let now = self.now_ms();
                // two presses on one row within the system's time are a double click
                let (double_ms, _) = self.double_click();
                let double = self
                    .instances
                    .grids
                    .get(&id)
                    .and_then(|g| g.last_click)
                    .is_some_and(|(r, t)| r == row && now - t <= double_ms);
                if let Some(g) = self.instances.grids.get_mut(&id) {
                    g.last_click = if double { None } else { Some((row, now)) };
                }
                if double {
                    self.grid_activate(id, row, activate_source::POINTER);
                }
            }
            // the context menu is for the selection: a row outside it becomes the selection
            mouse_button::SECONDARY if !data::contains(&p.selection, row) => {
                self.grid_go(id, &p, row, Pick::Only);
            }
            mouse_button::SECONDARY => self.grid_go(id, &p, row, Pick::Keep),
            _ => {}
        }
    }

    /// Whether the press lies on the expander of an expandable row in tree mode.
    fn grid_on_expander(&self, p: &Params, row_node: u32, row: u32, input: &PointerInput) -> bool {
        if !p.tree || !data::contains(&p.expandable, row) {
            return false;
        }
        let first_cell = self
            .nodes
            .slot(NodeId(row_node))
            .and_then(|s| self.nodes.children(s).next())
            .map(|s| self.nodes.id(s).0);
        let Some(rect) =
            first_cell.and_then(|c| self.layout.get().and_then(Option::as_ref)?.rect(c))
        else {
            return false;
        };
        #[expect(clippy::cast_precision_loss, reason = "tree levels are small")]
        let start = rect.x + CELL_PADDING + p.level(row) as f32 * INDENT;
        (start..start + INDENT).contains(&input.position[0])
    }
}
