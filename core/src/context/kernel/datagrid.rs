//! The native component DataGrid (spec 21.5): the template `strata:DataGrid` the core
//! provides, driven here.
//!
//! The grid keeps its parameters like every template instance. Its slot `rows` is a virtual
//! `scroll` node (spec 11.9), so the app gets `VISIBLE_RANGE` and fills in one row node per
//! visible row. Before every layout the grid writes the header cells it owns and, on the
//! app's rows and cells, the widths, alignment, roles, states and tree indentation.
//! Pointer and keyboard input are in `datagrid_input.rs`.

use std::sync::Arc;

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::{Event, Payload, PayloadWriter};
use crate::parser::{Batch, DataRef};
use crate::resource::grid_data::{self as data, Column};
use crate::resource::template::Fixed;
use crate::schema::enums::{
    align_items, display, expanded, flex_direction, justify_content, role, scroll_axis,
    selection_mode, state_mask, text_align, text_wrap, unit,
};
use crate::schema::{NodeId, NodeType, PropertyId, StateMask, event_type, prop};
use crate::style::Value;

/// Indentation per tree level, and the width of the expander, in px.
pub(super) const INDENT: f32 = 16.0;
/// Inner spacing of header and body cells in px.
pub(super) const CELL_PADDING: f32 = 8.0;
/// The row height a variable-height grid estimates (`row_height` 0).
const ESTIMATE: f32 = 28.0;

/// What the kernel keeps of one grid besides its parameters.
#[derive(Clone, Debug, Default)]
pub(super) struct Grid {
    /// The header cell, its text and its sort arrow per column, in column order (internal
    /// nodes).
    pub(super) header: Vec<[u32; 3]>,
    /// The row a Shift range starts from; `None` until the user picks one (then the focused
    /// row is the anchor), and again after the app sets `focused_row` or `selection`.
    pub(super) anchor: Option<u32>,
    /// A press on a header cell: a resize, or a sort or reorder decided at release.
    pub(super) press: Option<HeaderPress>,
    /// The last row pressed and when, for double clicks.
    pub(super) last_click: Option<(u32, f64)>,
    /// Typed text for the type-ahead search, and when it was last extended.
    pub(super) typed: (String, f64),
    /// The rows got a fixed height from `row_height`, to take back when it becomes 0.
    pub(super) fixed_height: bool,
    /// What the last sync saw beyond the tree and the parameters: the focused node, the
    /// style (by identity) and the mode. A sync without changes is skipped.
    pub(super) seen: Option<(Option<u32>, usize, String)>,
}

/// A press on a header cell.
#[derive(Clone, Copy, Debug)]
pub(super) struct HeaderPress {
    /// The pointer.
    pub(super) pointer: u32,
    /// The column index.
    pub(super) column: usize,
    /// Where the pointer went down (window x).
    pub(super) x: f32,
    /// The column's width then.
    pub(super) width: f32,
    /// The press is on the resize edge.
    pub(super) resize: bool,
    /// The pointer moved far enough to be a drag.
    pub(super) moved: bool,
}

/// The parameters of a grid, decoded.
#[derive(Clone, Debug, Default)]
pub(super) struct Params {
    pub(super) columns: Vec<Column>,
    pub(super) row_count: u32,
    pub(super) row_height: f32,
    pub(super) mode: u32,
    pub(super) selection: Vec<(u32, u32)>,
    pub(super) focused: u32,
    pub(super) sort: [f32; 2],
    pub(super) tree: bool,
    pub(super) levels: Vec<u32>,
    pub(super) expandable: Vec<(u32, u32)>,
    pub(super) expanded: Vec<(u32, u32)>,
    pub(super) first: u32,
}

impl Params {
    /// The tree level of `row` (0 outside tree mode or without a level).
    pub(super) fn level(&self, row: u32) -> u32 {
        if !self.tree {
            return 0;
        }
        row.checked_sub(self.first)
            .and_then(|i| self.levels.get(i as usize))
            .copied()
            .unwrap_or(0)
    }

    /// The height rows are laid out with.
    pub(super) fn step(&self) -> f32 {
        if self.row_height > 0.0 && self.row_height.is_finite() {
            self.row_height
        } else {
            ESTIMATE
        }
    }
}

fn bytes_of(v: &Fixed) -> &[u8] {
    match v {
        Fixed::Bytes(b) => b,
        _ => &[],
    }
}

fn word_of(v: &Fixed, i: usize) -> u32 {
    match v {
        Fixed::Words(w) => w[i],
        _ => 0,
    }
}

fn px(v: f32) -> Value {
    Value::Fixed([v.to_bits(), unit::PX, 0, 0])
}

fn word(v: u32) -> Value {
    Value::Fixed([v, 0, 0, 0])
}

impl Kernel {
    /// Whether `id` is a DataGrid.
    pub(super) fn is_grid(&self, id: u32) -> bool {
        self.instances.grids.contains_key(&id)
    }

    /// The grid's parameters.
    pub(super) fn grid_params(&self, id: u32) -> Option<Params> {
        let facts = self.instance_facts(id)?;
        let mut p = Params::default();
        for (param, value) in &facts.params {
            let ranges = || data::parse_ranges(bytes_of(value)).unwrap_or_default();
            match param.name.as_str() {
                "columns" => p.columns = data::stored_columns(bytes_of(value)),
                // the virtual list keeps at most MAX_ROWS rows (spec 05.7)
                "row_count" => {
                    p.row_count = word_of(value, 0).min(crate::layout::virtual_list::MAX_ROWS);
                }
                "row_height" => {
                    let h = f32::from_bits(word_of(value, 0));
                    p.row_height = if h.is_finite() && h > 0.0 { h } else { 0.0 };
                }
                "selection_mode" => p.mode = word_of(value, 0),
                "selection" => p.selection = ranges(),
                "focused_row" => p.focused = word_of(value, 0),
                "sort" => {
                    p.sort = [0, 1].map(|i| f32::from_bits(word_of(value, i)));
                }
                "tree" => p.tree = word_of(value, 0) != 0,
                "row_levels" => p.levels = data::parse_u32s(bytes_of(value)).unwrap_or_default(),
                "row_expandable" => p.expandable = ranges(),
                "row_expanded" => p.expanded = ranges(),
                "first_index" => p.first = word_of(value, 0),
                _ => {}
            }
        }
        Some(p)
    }

    /// A grid was built: it starts with its header and rows in place.
    pub(super) fn grid_built(&mut self, id: u32) {
        self.instances.grids.insert(id, Grid::default());
        self.grid_sync(id);
    }

    /// `SET_DATA` of a grid parameter (spec 21.5): the data types are checked, and a
    /// `ColumnList` is kept with its titles, which the batch's data area held.
    ///
    /// # Errors
    ///
    /// `MALFORMED_DATA` for a list that does not parse.
    pub(super) fn grid_param_data(
        &self,
        node: u32,
        prop_id: u16,
        batch: &Batch,
        bytes: &[u8],
    ) -> Result<Option<Vec<u8>>, Diagnostic> {
        if !self.is_grid(node) {
            return Ok(None);
        }
        let Some(facts) = self.instance_facts(node) else {
            return Ok(None);
        };
        let Some((param, _)) = facts.params.iter().find(|(p, _)| p.id == prop_id) else {
            return Ok(None);
        };
        let bad = |m: String| diag(D::MalformedData, node, format!("node {node}: {m}"));
        match param.name.as_str() {
            "columns" => {
                let columns = data::parse_columns(bytes, |offset, length| {
                    batch
                        .data(DataRef { offset, length })
                        .ok()
                        .map(<[u8]>::to_vec)
                })
                .map_err(bad)?;
                Ok(Some(data::encode_columns(&columns)))
            }
            "selection" | "row_expandable" | "row_expanded" => {
                data::parse_ranges(bytes).map_err(bad)?;
                Ok(None)
            }
            "row_levels" => {
                data::parse_u32s(bytes).map_err(bad)?;
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    /// Sets a grid parameter as a behavior does: `VALUE_CHANGED` when it changed.
    pub(super) fn grid_set(&mut self, id: u32, name: &str, value: Fixed) {
        // spec 04: the columns' titles travel as DataRefs into the event's data
        let payload = (name == "columns").then(|| columns_payload(bytes_of(&value)));
        self.behavior_set_with(id, name, value, payload);
    }

    /// Sets the selection (as ranges), ignoring it for `selection_mode` none.
    pub(super) fn grid_select(&mut self, id: u32, p: &Params, ranges: &[(u32, u32)]) {
        if p.mode == selection_mode::NONE {
            return;
        }
        let ranges: Vec<(u32, u32)> = ranges
            .iter()
            .map(|&(s, e)| (s, e.min(p.row_count)))
            .filter(|(s, e)| s < e)
            .collect();
        self.grid_set(id, "selection", Fixed::Bytes(data::encode_ranges(&ranges)));
    }

    /// `ACTIVATE` on a grid with the row in `b` (spec 21.5).
    pub(super) fn grid_activate(&mut self, id: u32, row: u32, source: u32) {
        let mut e = Event::new(event_type::ACTIVATE);
        e.node = id;
        e.node_bound = true;
        e.a = source;
        e.b = row;
        self.events.push(e);
    }

    /// The grid whose rows scroll node is `body`.
    pub(super) fn grid_of_body(&self, body: u32) -> Option<u32> {
        let mut grids: Vec<u32> = self.instances.grids.keys().copied().collect();
        grids.sort_unstable();
        grids
            .into_iter()
            .find(|g| self.slot_node(*g, 0) == Some(body))
    }

    /// Writes every grid's header, body settings and rows (before layout, spec 21.5).
    pub(super) fn grids_sync(&mut self) {
        let mut grids: Vec<u32> = self.instances.grids.keys().copied().collect();
        grids.sort_unstable();
        let changed_tree = self.layout_pending();
        for id in grids {
            let Some(slot) = self.nodes.slot(NodeId(id)) else {
                continue;
            };
            let window = self.window_of_slot(slot);
            let seen = (
                window.and_then(|w| self.focused_in(w)),
                Arc::as_ptr(&self.active_style()) as usize,
                self.mode_of(window),
            );
            let same = self
                .instances
                .grids
                .get(&id)
                .is_some_and(|g| g.seen.as_ref() == Some(&seen));
            if changed_tree || !same {
                self.grid_sync(id);
                if let Some(g) = self.instances.grids.get_mut(&id) {
                    g.seen = Some(seen);
                }
            }
        }
    }

    /// Writes one grid's header, body settings and rows.
    pub(super) fn grid_sync(&mut self, id: u32) {
        let Some(p) = self.grid_params(id) else {
            return;
        };
        if let Some(body) = self.slot_node(id, 0) {
            let before = self.nodes.slot(NodeId(body)).map_or(0, |s| {
                match self
                    .store
                    .exact(s, PropertyId(prop::VIRTUAL_COUNT), StateMask::BASE)
                {
                    Some(Value::Fixed(w)) => w[0],
                    _ => 0,
                }
            });
            if before != 0 && p.row_count == 0 {
                self.virtual_reset(body);
            }
            self.grid_put(body, prop::SCROLL_AXIS, word(scroll_axis::VERTICAL));
            self.grid_put(body, prop::VIRTUAL_COUNT, word(p.row_count));
            self.grid_put(body, prop::VIRTUAL_FIRST_INDEX, word(p.first));
            self.grid_put(body, prop::VIRTUAL_ESTIMATED_SIZE, word(p.step().to_bits()));
        }
        let tree_role = if p.tree { role::TREE } else { role::GRID };
        self.grid_put(id, prop::ROLE, word(tree_role));
        self.grid_header(id, &p);
        self.grid_rows(id, &p);
    }

    /// Sets a property the grid owns, touching the node only when the value changes.
    pub(super) fn grid_put(&mut self, node: u32, p: u16, value: Value) {
        self.grid_put_in(node, p, StateMask::BASE, value);
    }

    fn grid_put_in(&mut self, node: u32, p: u16, mask: StateMask, value: Value) {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return;
        };
        if self.store.exact(slot, PropertyId(p), mask) == Some(&value) {
            return;
        }
        self.store.set(slot, PropertyId(p), mask, value);
        self.touch(slot, p);
        self.layout_touch(slot, Some(p));
    }

    /// The header: one internal cell with a text per column, sized like the column.
    fn grid_header(&mut self, id: u32, p: &Params) {
        let Some(header) = self.part_node(id, "header") else {
            return;
        };
        let mut cells = self
            .instances
            .grids
            .get(&id)
            .map(|g| g.header.clone())
            .unwrap_or_default();
        while cells.len() > p.columns.len() {
            if let Some([cell, ..]) = cells.pop()
                && let Some(slot) = self.nodes.slot(NodeId(cell))
            {
                self.layout_rechild(self.nodes.parent(slot));
                let gone = self.nodes.destroy(slot);
                self.forget(&gone);
            }
        }
        while cells.len() < p.columns.len() {
            let Some(made) = self.grid_header_cell(header) else {
                break;
            };
            cells.push(made);
        }
        if let Some(g) = self.instances.grids.get_mut(&id) {
            g.header.clone_from(&cells);
        }
        let window = self
            .nodes
            .slot(NodeId(header))
            .and_then(|s| self.window_of_slot(s));
        let mode = self.mode_of(window);
        let ink = self
            .active_style()
            .color("text/secondary", &mode)
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let ink = Value::Fixed(ink.map(f32::to_bits));
        let sorted = p.sort[0];
        for (i, ([cell, text, arrow], c)) in cells.iter().zip(&p.columns).enumerate() {
            let shown = if c.has(data::HIDDEN) {
                display::NONE
            } else {
                display::FLEX
            };
            self.grid_put(*cell, prop::DISPLAY, word(shown));
            self.grid_put(*cell, prop::WIDTH, px(c.width));
            self.grid_put(*cell, prop::HEIGHT, px(p.step()));
            self.grid_put(*cell, prop::TEXT_ALIGN, word(align(c.align)));
            let title = Value::Data(Arc::from(c.title.as_bytes()));
            self.grid_put(*text, prop::TEXT, title);
            // the sort direction as a triangle: up ascending, down descending
            #[expect(clippy::cast_precision_loss, reason = "column indices are small")]
            let here = (sorted - i as f32).abs() < 0.5;
            let shape = match p.sort[1] {
                d if here && d > 0.0 => Some("M0 6 L4 2 L8 6 Z"),
                d if here && d < 0.0 => Some("M0 2 L4 6 L8 2 Z"),
                _ => None,
            };
            let shown = if shape.is_some() {
                display::FLEX
            } else {
                display::NONE
            };
            self.grid_put(*arrow, prop::DISPLAY, word(shown));
            if let Some(shape) = shape {
                self.grid_put(
                    *arrow,
                    prop::PATH_DATA,
                    Value::Data(Arc::from(shape.as_bytes())),
                );
            }
            self.grid_put(*arrow, prop::FILL_COLOR, ink.clone());
        }
    }

    /// Creates one header cell (a box with a text and a sort arrow) under `header`.
    fn grid_header_cell(&mut self, header: u32) -> Option<[u32; 3]> {
        let parent = self.nodes.slot(NodeId(header))?;
        let cell = self.alloc_internal()?;
        let text = self.alloc_internal()?;
        let arrow = self.alloc_internal()?;
        let cell_slot = self.new_node(cell, NodeType::Box).ok()?;
        let text_slot = self.new_node(text, NodeType::Text).ok()?;
        let arrow_slot = self.new_node(arrow, NodeType::Path).ok()?;
        self.nodes.append(parent, cell_slot, 0).ok()?;
        self.nodes.append(cell_slot, text_slot, 0).ok()?;
        self.nodes.append(cell_slot, arrow_slot, 0).ok()?;
        self.layout_rechild(Some(parent));
        self.layout_rechild(Some(cell_slot));
        self.grid_put(arrow, prop::WIDTH, px(8.0));
        self.grid_put(arrow, prop::HEIGHT, px(8.0));
        self.grid_put(arrow, prop::FLEX_SHRINK, word(0.0_f32.to_bits()));
        self.grid_put(arrow, prop::ROLE, word(role::NONE));
        self.grid_put(cell, prop::ROLE, word(role::COLUMN_HEADER));
        self.grid_put(cell, prop::FLEX_SHRINK, word(0.0_f32.to_bits()));
        self.grid_put(cell, prop::ALIGN_ITEMS, word(align_items::CENTER));
        self.grid_put(cell, prop::PADDING_LEFT, px(CELL_PADDING));
        self.grid_put(cell, prop::PADDING_RIGHT, px(CELL_PADDING));
        self.grid_put(cell, prop::OVERFLOW, word(1));
        self.grid_put(text, prop::FLEX_GROW, word(1.0_f32.to_bits()));
        self.grid_put(text, prop::TEXT_WRAP, word(text_wrap::NOWRAP));
        self.grid_put(text, prop::FONT_WEIGHT, word(600.0_f32.to_bits()));
        Some([cell, text, arrow])
    }

    /// The app's rows and cells: sizes, alignment, roles, states, indentation.
    fn grid_rows(&mut self, id: u32, p: &Params) {
        let Some(body) = self
            .slot_node(id, 0)
            .and_then(|b| self.nodes.slot(NodeId(b)))
        else {
            return;
        };
        let rows: Vec<u32> = self
            .nodes
            .children(body)
            .map(|s| self.nodes.id(s).0)
            .collect();
        let focused = self.grid_has_focus(id);
        let window = self.window_of_slot(body);
        let mode = self.mode_of(window);
        let style = self.active_style();
        let color = |name: &str| {
            Value::Fixed(
                style
                    .color(name, &mode)
                    .unwrap_or([0.0; 4])
                    .map(f32::to_bits),
            )
        };
        let (selected_bg, focused_bg) = (color("accent/subtle"), color("bg/hover"));
        let was_fixed = self
            .instances
            .grids
            .get_mut(&id)
            .is_some_and(|g| std::mem::replace(&mut g.fixed_height, p.row_height > 0.0));
        // 8: the row that holds the focused node keeps its own focus_within
        let mut holder = None;
        if let Some(f) = window.and_then(|w| self.focused_in(w)) {
            let mut cur = self.nodes.slot(NodeId(f));
            while let Some(s) = cur {
                let parent = self.nodes.parent(s);
                if parent == Some(body) {
                    holder = Some(self.nodes.id(s).0);
                    break;
                }
                cur = parent;
            }
        }
        for (k, &node) in rows.iter().enumerate() {
            let row = p.first.saturating_add(u32::try_from(k).unwrap_or(u32::MAX));
            let selected = data::contains(&p.selection, row);
            let row_role = if p.tree { role::TREE_ITEM } else { role::ROW };
            self.grid_put(node, prop::ROLE, word(row_role));
            self.grid_put(node, prop::FLEX_DIRECTION, word(flex_direction::ROW));
            self.grid_put(node, prop::FLEX_SHRINK, word(0.0_f32.to_bits()));
            self.grid_put(node, prop::ALIGN_ITEMS, word(align_items::CENTER));
            if p.row_height > 0.0 {
                self.grid_put(node, prop::HEIGHT, px(p.row_height));
            } else if was_fixed && let Some(slot) = self.nodes.slot(NodeId(node)) {
                self.store
                    .reset(slot, Some(PropertyId(prop::HEIGHT)), Some(StateMask::BASE));
                self.layout_touch(slot, Some(prop::HEIGHT));
            }
            self.grid_put(node, prop::SELECTED, word(u32::from(selected)));
            let state = if !p.tree || !data::contains(&p.expandable, row) {
                expanded::NONE
            } else if data::contains(&p.expanded, row) {
                expanded::EXPANDED
            } else {
                expanded::COLLAPSED
            };
            self.grid_put(node, prop::EXPANDED, word(state));
            let selected_mask = StateMask(state_mask::SELECTED);
            let focus_mask = StateMask(state_mask::FOCUS_WITHIN);
            let both = StateMask(state_mask::SELECTED | state_mask::FOCUS_WITHIN);
            self.grid_put_in(
                node,
                prop::BACKGROUND_COLOR,
                selected_mask,
                selected_bg.clone(),
            );
            self.grid_put_in(node, prop::BACKGROUND_COLOR, focus_mask, focused_bg.clone());
            self.grid_put_in(node, prop::BACKGROUND_COLOR, both, selected_bg.clone());
            if let Some(slot) = self.nodes.slot(NodeId(node)) {
                self.set_state(slot, state_mask::SELECTED, selected);
                let within = (focused && row == p.focused) || holder == Some(node);
                self.set_state(slot, state_mask::FOCUS_WITHIN, within);
            }
            self.grid_cells(node, row, p);
        }
    }

    /// The cells of one row: column widths and alignment, the tree indentation.
    fn grid_cells(&mut self, row_node: u32, row: u32, p: &Params) {
        let Some(slot) = self.nodes.slot(NodeId(row_node)) else {
            return;
        };
        let cells: Vec<u32> = self
            .nodes
            .children(slot)
            .map(|s| self.nodes.id(s).0)
            .collect();
        for (i, (&cell, c)) in cells.iter().zip(&p.columns).enumerate() {
            let shown = if c.has(data::HIDDEN) {
                display::NONE
            } else {
                display::FLEX
            };
            self.grid_put(cell, prop::DISPLAY, word(shown));
            self.grid_put(cell, prop::ROLE, word(role::CELL));
            self.grid_put(cell, prop::WIDTH, px(c.width));
            self.grid_put(cell, prop::FLEX_SHRINK, word(0.0_f32.to_bits()));
            self.grid_put(cell, prop::OVERFLOW, word(1));
            self.grid_put(cell, prop::TEXT_ALIGN, word(align(c.align)));
            self.grid_put(cell, prop::JUSTIFY_CONTENT, word(justify(c.align)));
            self.grid_put(cell, prop::ALIGN_ITEMS, word(align_items::CENTER));
            self.grid_put(cell, prop::PADDING_RIGHT, px(CELL_PADDING));
            // the first column holds the tree's indentation and expander
            #[expect(clippy::cast_precision_loss, reason = "tree levels are small")]
            let indent = if i == 0 && p.tree {
                p.level(row) as f32 * INDENT + INDENT
            } else {
                0.0
            };
            self.grid_put(cell, prop::PADDING_LEFT, px(CELL_PADDING + indent));
        }
        for &cell in cells.iter().skip(p.columns.len()) {
            self.grid_put(cell, prop::DISPLAY, word(display::NONE));
        }
    }

    /// Whether focus is on the grid.
    pub(super) fn grid_has_focus(&self, id: u32) -> bool {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return false;
        };
        self.window_of_slot(slot)
            .and_then(|w| self.focused_in(w))
            .is_some_and(|f| f == id || self.owning_instance(f) == Some(id))
    }

    /// Forgets a destroyed grid.
    pub(super) fn grid_removed(&mut self, id: u32) {
        self.instances.grids.remove(&id);
    }
}

/// `TextAlign` of a column alignment.
fn align(a: u32) -> u32 {
    match a {
        1 => text_align::CENTER,
        2 => text_align::END,
        _ => text_align::START,
    }
}

/// `JustifyContent` of a column alignment: places a cell's content.
fn justify(a: u32) -> u32 {
    match a {
        1 => justify_content::CENTER,
        2 => justify_content::END,
        _ => justify_content::START,
    }
}

/// `VALUE_CHANGED` data of `columns`: the list with its titles as `DataRef`s of the event.
fn columns_payload(stored: &[u8]) -> Payload {
    let columns = data::stored_columns(stored);
    let mut w = PayloadWriter::default();
    w.u32(u32::try_from(columns.len()).unwrap_or(0));
    for c in &columns {
        w.data_ref(c.title.as_bytes());
        w.f32(c.width).f32(c.min_width).f32(c.max_width);
        w.u32(c.flags).u32(c.align).u32(c.id).u32(0).u32(0);
    }
    w.finish()
}
