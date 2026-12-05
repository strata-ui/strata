//! The semantics tree (spec 18.1 to 18.3): which nodes assistive technology sees, with their
//! role, name, description, states, value and actions. Built from the node tree through
//! [`Source`]; the platform module turns it into AccessKit updates, the `a11y_snapshot` query
//! into JSON. Knows nothing about AccessKit itself (architecture.md: building blocks stay
//! behind interfaces).

use std::fmt::Write as _;

pub mod lint;

use crate::layout::Rect;
use crate::schema::enums::{
    checked, expanded, live_region, overflow, overlay_kind, role, state_mask,
};
use crate::schema::{EnumInfo, NodeType, prop};

/// Nodes deeper than this are not described (the tree's own depth limit, spec 05.7).
const MAX_DEPTH: usize = 512;

/// Text gathered for a name at most (bytes).
const MAX_NAME: usize = 4096;

/// What the semantics tree reads from the node tree; implemented by the context.
pub trait Source {
    /// The node's type; `None` when it does not exist.
    fn node_type(&self, id: u32) -> Option<NodeType>;
    /// Children in tree order.
    fn children(&self, id: u32) -> Vec<u32>;
    /// The node a node hangs from for clipping: its parent, for an overlay its window.
    fn parent(&self, id: u32) -> Option<u32>;
    /// Effective value of a fixed-size property.
    fn fixed(&self, id: u32, prop: u16) -> [u32; 4];
    /// Effective value of a string property.
    fn text(&self, id: u32, prop: u16) -> String;
    /// The text a node shows: a `text` node's text, an `input`'s content (`None` for
    /// passwords).
    fn content(&self, id: u32) -> Option<String>;
    /// The border box in window coordinates; `None` when not laid out (display none, not
    /// attached to a window).
    fn rect(&self, id: u32) -> Option<Rect>;
    /// The node's states (`StateMask` bits).
    fn states(&self, id: u32) -> u32;
    /// Whether the node can take focus.
    fn focusable(&self, id: u32) -> bool;
    /// The node's `focusable` mode as the kernel uses it (an `input` is `tab` unless set).
    fn focus_mode(&self, id: u32) -> u32 {
        self.fixed(id, prop::FOCUSABLE)[0]
    }
    /// Whether the app set `live_region` on the node (a toast's default yields to it).
    fn live_set(&self, _id: u32) -> bool {
        false
    }

    /// The role a template instance has from its template; `None` for other nodes.
    fn template_role(&self, id: u32) -> Option<u32>;
    /// Whether the node is internal to a template (not exposed, spec 18.1).
    fn internal(&self, id: u32) -> bool;
}

/// One node of the semantics tree.
#[derive(Clone, Debug, PartialEq)]
pub struct SemNode {
    /// The node it describes.
    pub id: u32,
    /// Enum `Role`.
    pub role: u32,
    /// Accessible name (18.2).
    pub name: String,
    /// Description (18.2).
    pub description: String,
    /// `StateMask` bits that matter here (disabled, selected, checked, expanded, invalid,
    /// `read_only`, focus).
    pub states: u32,
    /// `checked` as enum `Checked` (mixed included).
    pub checked: u32,
    /// `expanded` as enum `Expanded`.
    pub expanded: u32,
    /// `value_text`, or an input's content.
    pub value: String,
    /// `value_now`, `value_min`, `value_max`; NaN = none.
    pub range: [f32; 3],
    /// Border box in window coordinates.
    pub bounds: Rect,
    /// `A11yActions` bits it offers.
    pub actions: u32,
    /// `heading_level`.
    pub level: u32,
    /// `live_region` (enum `LiveRegion`).
    pub live: u32,
    /// Outside the visible part of every enclosing scroll area and clipping node, and of the
    /// window (spec 18.3: visibility within the scroll area).
    pub offscreen: bool,
    /// Whether the node cuts its descendants at its border box (a `scroll` node or `overflow
    /// clip`), so the platform can tell what is scrolled away.
    pub clips: bool,
    /// `labelled_by`, when that node is in the tree (spec 18.3 relations).
    pub labelled_by: Option<u32>,
    /// `described_by`, when that node is in the tree.
    pub described_by: Option<u32>,
    /// `controls`, when that node is in the tree.
    pub controls: Option<u32>,
    /// The effective `lang` (BCP 47), empty when none is set on the node or above it.
    pub lang: String,
    /// Children in the semantics tree.
    pub children: Vec<u32>,
}

/// The semantics tree of a window or subtree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SemTree {
    /// Its root.
    pub root: u32,
    /// Its nodes in pre-order.
    pub nodes: Vec<SemNode>,
    /// The focused node, when it is in the tree.
    pub focus: Option<u32>,
    /// The window's scale factor, for platforms that need physical px (host surfaces).
    pub scale: f32,
}

/// Roles whose name comes from their descendants' text (spec 18.2 step 3).
fn named_by_content(r: u32) -> bool {
    matches!(
        r,
        role::BUTTON
            | role::TOGGLE_BUTTON
            | role::LINK
            | role::CHECKBOX
            | role::RADIO
            | role::SWITCH
            | role::TAB
            | role::MENU_ITEM
            | role::MENU_ITEM_CHECKBOX
            | role::MENU_ITEM_RADIO
            | role::OPTION
            | role::TREE_ITEM
            | role::LIST_ITEM
            | role::CELL
            | role::COLUMN_HEADER
            | role::ROW_HEADER
            | role::HEADING
            | role::TOOLTIP
    )
}

/// The text of a subtree, for names (spec 18.2).
fn subtree_text(src: &dyn Source, id: u32, out: &mut String, depth: usize) {
    if depth > MAX_DEPTH || out.len() >= MAX_NAME {
        return;
    }
    if src.fixed(id, prop::A11Y_HIDDEN)[0] != 0 {
        return;
    }
    if src.node_type(id) == Some(NodeType::Text)
        && let Some(t) = src.content(id)
    {
        if !out.is_empty() && !t.is_empty() {
            out.push(' ');
        }
        out.push_str(&t);
    }
    for c in src.children(id) {
        subtree_text(src, c, out, depth + 1);
    }
    if out.len() > MAX_NAME {
        let mut end = MAX_NAME;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
    }
}

fn text_of_node(src: &dyn Source, id: u32) -> String {
    let mut s = String::new();
    subtree_text(src, id, &mut s, 0);
    s
}

/// Builds the semantics tree below `root` (spec 18.1).
pub fn build(src: &dyn Source, root: u32, focused: Option<u32>) -> SemTree {
    let mut tree = SemTree {
        root,
        nodes: Vec::new(),
        focus: None,
        scale: 1.0,
    };
    // (node, the included ancestor it hangs from, depth, the visible area around it)
    let mut stack = vec![(root, None::<usize>, 0usize, visible_above(src, root))];
    while let Some((id, parent, depth, visible)) = stack.pop() {
        if depth > MAX_DEPTH || src.node_type(id).is_none() {
            continue;
        }
        // hidden: not visible, not laid out, or hidden for assistive technology with its subtree
        if src.fixed(id, prop::A11Y_HIDDEN)[0] != 0
            || src.fixed(id, prop::VISIBLE)[0] == 0
            || src.rect(id).is_none()
        {
            continue;
        }
        let included = id == root || (!src.internal(id) && include(src, id));
        let rect = src.rect(id).unwrap_or_default();
        let me = if included {
            let mut node = describe(src, id);
            node.offscreen = visible.is_some_and(|v| outside(rect, v));
            if Some(id) == focused {
                tree.focus = Some(id);
            }
            tree.nodes.push(node);
            let index = tree.nodes.len() - 1;
            if let Some(p) = parent {
                tree.nodes[p].children.push(id);
            }
            Some(index)
        } else {
            parent
        };
        // a window bounds what is visible; a scroll node and `overflow clip` cut their
        // descendants
        let cuts = src.node_type(id) == Some(NodeType::Window) || clips(src, id);
        let inner = if cuts {
            Some(visible.map_or(rect, |v| intersect(v, rect)))
        } else {
            visible
        };
        let kids = src.children(id);
        stack.extend(kids.into_iter().rev().map(|c| (c, me, depth + 1, inner)));
    }
    // relations name only nodes the platform knows (spec 18.3)
    let present: std::collections::HashSet<u32> = tree.nodes.iter().map(|n| n.id).collect();
    for n in &mut tree.nodes {
        for r in [&mut n.labelled_by, &mut n.described_by, &mut n.controls] {
            if r.is_some_and(|t| t == n.id || !present.contains(&t)) {
                *r = None;
            }
        }
    }
    tree
}

/// The visible area around `root` that its ancestors leave: the clipping ones up to and
/// including its window, so a subtree reports `offscreen` as the window's tree does.
fn visible_above(src: &dyn Source, root: u32) -> Option<Rect> {
    let mut visible = None;
    let mut cur = src.parent(root);
    let mut depth = 0;
    while let Some(id) = cur {
        if depth > MAX_DEPTH {
            break;
        }
        let window = src.node_type(id) == Some(NodeType::Window);
        if (window || clips(src, id))
            && let Some(r) = src.rect(id)
        {
            visible = Some(visible.map_or(r, |v| intersect(v, r)));
        }
        if window {
            break;
        }
        cur = src.parent(id);
        depth += 1;
    }
    visible
}

/// Whether a node cuts its descendants (spec 14.1 step 9: `overflow clip`; a scroll node
/// always clips its content).
fn clips(src: &dyn Source, id: u32) -> bool {
    src.node_type(id) == Some(NodeType::Scroll)
        || src.fixed(id, prop::OVERFLOW)[0] == overflow::CLIP
}

/// The common part of two rectangles; empty (zero size) when they do not overlap.
fn intersect(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    Rect {
        x,
        y,
        width: (right - x).max(0.0),
        height: (bottom - y).max(0.0),
    }
}

/// Whether `r` lies wholly outside `area`; touching an edge is outside, a box without extent
/// on an axis is inside while it lies within the area on that axis.
fn outside(r: Rect, area: Rect) -> bool {
    let axis = |lo: f32, len: f32, alo: f32, alen: f32| {
        if len > 0.0 {
            lo >= alo + alen || lo + len <= alo
        } else {
            lo > alo + alen || lo < alo
        }
    };
    axis(r.x, r.width, area.x, area.width) || axis(r.y, r.height, area.y, area.height)
}

fn effective_role(src: &dyn Source, id: u32) -> u32 {
    let own = src.fixed(id, prop::ROLE)[0];
    if own != role::GENERIC {
        return own;
    }
    if let Some(r) = src.template_role(id) {
        return r;
    }
    match src.node_type(id) {
        Some(NodeType::Window) => role::WINDOW,
        Some(NodeType::Text) => role::LABEL,
        Some(NodeType::Image) => role::IMAGE,
        Some(NodeType::Scroll) => role::SCROLL_VIEW,
        Some(NodeType::Canvas) => role::CANVAS,
        Some(NodeType::Input) => role::TEXT_INPUT,
        // spec 16.5: the role of each overlay kind
        Some(NodeType::Overlay) => match src.fixed(id, prop::OVERLAY_KIND)[0] {
            overlay_kind::MENU => role::MENU,
            overlay_kind::TOOLTIP => role::TOOLTIP,
            overlay_kind::DIALOG | overlay_kind::SHEET => role::DIALOG,
            overlay_kind::TOAST => role::STATUS,
            _ => role::GROUP,
        },
        _ => role::GENERIC,
    }
}

/// Whether a node appears (spec 18.1).
fn include(src: &dyn Source, id: u32) -> bool {
    let r = src.fixed(id, prop::ROLE)[0];
    if r == role::NONE {
        return false;
    }
    let nt = src.node_type(id);
    effective_role(src, id) != role::GENERIC
        || !name_of(src, id).is_empty()
        || src.focusable(id)
        || src.fixed(id, prop::ACTIVATABLE)[0] != 0
        || matches!(
            nt,
            Some(NodeType::Window | NodeType::Overlay | NodeType::Input | NodeType::Scroll)
        )
        || (nt == Some(NodeType::Text) && src.content(id).is_some_and(|t| !t.is_empty()))
}

/// The accessible name (spec 18.2).
fn name_of(src: &dyn Source, id: u32) -> String {
    let by = src.fixed(id, prop::LABELLED_BY)[0];
    if by != 0 && src.node_type(by).is_some() {
        let t = text_of_node(src, by);
        if !t.is_empty() {
            return t;
        }
    }
    let label = src.text(id, prop::LABEL);
    if !label.is_empty() {
        return label;
    }
    if named_by_content(effective_role(src, id)) {
        let t = text_of_node(src, id);
        if !t.is_empty() {
            return t;
        }
    }
    match src.node_type(id) {
        Some(NodeType::Input) => src.text(id, prop::PLACEHOLDER),
        Some(NodeType::Window) => src.text(id, prop::TITLE),
        Some(NodeType::Text) => src.content(id).unwrap_or_default(),
        _ => String::new(),
    }
}

fn f32_of(w: [u32; 4]) -> f32 {
    f32::from_bits(w[0])
}

/// A relation property's node, when it is set and exists.
fn relation(src: &dyn Source, id: u32, p: u16) -> Option<u32> {
    let to = src.fixed(id, p)[0];
    (to != 0 && src.node_type(to).is_some()).then_some(to)
}

fn describe(src: &dyn Source, id: u32) -> SemNode {
    let by = src.fixed(id, prop::DESCRIBED_BY)[0];
    let description = if by != 0 && src.node_type(by).is_some() {
        text_of_node(src, by)
    } else {
        src.text(id, prop::DESCRIPTION)
    };
    let states = src.states(id)
        & (state_mask::DISABLED
            | state_mask::SELECTED
            | state_mask::CHECKED
            | state_mask::EXPANDED
            | state_mask::INVALID
            | state_mask::READ_ONLY
            | state_mask::FOCUS);
    // `checked` and `expanded` come from properties or, for templates, from the states
    let mut checked_v = src.fixed(id, prop::CHECKED)[0];
    if checked_v == checked::FALSE && states & state_mask::CHECKED != 0 {
        checked_v = checked::TRUE;
    }
    let mut expanded_v = src.fixed(id, prop::EXPANDED)[0];
    if expanded_v == expanded::NONE && states & state_mask::EXPANDED != 0 {
        expanded_v = expanded::EXPANDED;
    }
    let mut value = src.text(id, prop::VALUE_TEXT);
    if value.is_empty() && src.node_type(id) == Some(NodeType::Input) {
        value = src.content(id).unwrap_or_default();
    }
    let mut actions = src.fixed(id, prop::A11Y_ACTIONS)[0];
    let bit = |name: &str| {
        EnumInfo::by_name("A11yActions")
            .and_then(|e| e.value(name))
            .unwrap_or(0)
    };
    if src.fixed(id, prop::ACTIVATABLE)[0] != 0 {
        actions |= bit("click");
    }
    if src.focusable(id) {
        actions |= bit("focus");
    }
    actions |= bit("scroll_into_view");
    SemNode {
        id,
        role: effective_role(src, id),
        name: name_of(src, id),
        description,
        states,
        checked: checked_v,
        expanded: expanded_v,
        value,
        range: [
            f32_of(src.fixed(id, prop::VALUE_NOW)),
            f32_of(src.fixed(id, prop::VALUE_MIN)),
            f32_of(src.fixed(id, prop::VALUE_MAX)),
        ],
        bounds: src.rect(id).unwrap_or_default(),
        actions,
        level: src.fixed(id, prop::HEADING_LEVEL)[0],
        // spec 16.5: a toast is a polite live region unless it says otherwise
        live: match src.fixed(id, prop::LIVE_REGION)[0] {
            live_region::OFF
                if !src.live_set(id)
                    && src.node_type(id) == Some(NodeType::Overlay)
                    && src.fixed(id, prop::OVERLAY_KIND)[0] == overlay_kind::TOAST =>
            {
                live_region::POLITE
            }
            live => live,
        },
        offscreen: false,
        clips: clips(src, id),
        labelled_by: relation(src, id, prop::LABELLED_BY),
        described_by: relation(src, id, prop::DESCRIBED_BY),
        controls: relation(src, id, prop::CONTROLS),
        lang: src.text(id, prop::LANG),
        children: Vec::new(),
    }
}

fn json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn enum_name(e: &str, v: u32) -> &'static str {
    EnumInfo::by_name(e)
        .and_then(|info| {
            let i = usize::try_from(v.checked_sub(info.start)?).ok()?;
            info.names.get(i).copied()
        })
        .unwrap_or("unknown")
}

fn flag_names(e: &str, bits: u32) -> Vec<&'static str> {
    EnumInfo::by_name(e).map_or_else(Vec::new, |info| {
        info.names
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                u32::try_from(*i)
                    .ok()
                    .and_then(|i| 1u32.checked_shl(i))
                    .is_some_and(|b| bits & b != 0)
            })
            .map(|(_, n)| *n)
            .collect()
    })
}

impl SemTree {
    /// The tree as JSON (the `a11y_snapshot` query, spec 09.3): one object per node with
    /// `id`, `role`, `name`, `description`, `states`, `checked`, `expanded`, `value`,
    /// `range`, `bounds`, `actions`, `level`, `offscreen`, `labelled_by`, `described_by`,
    /// `controls` (node IDs or null), `lang` and `children` (nested objects).
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        let index: std::collections::HashMap<u32, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id, i))
            .collect();
        if !self.nodes.is_empty() {
            self.node_json(0, &index, &mut out, 0);
        }
        out
    }

    fn node_json(
        &self,
        at: usize,
        index: &std::collections::HashMap<u32, usize>,
        out: &mut String,
        depth: usize,
    ) {
        let Some(n) = self.nodes.get(at) else {
            return;
        };
        let _ = write!(out, "{{\"id\":{},\"role\":", n.id);
        json_str(out, enum_name("Role", n.role));
        out.push_str(",\"name\":");
        json_str(out, &n.name);
        out.push_str(",\"description\":");
        json_str(out, &n.description);
        out.push_str(",\"states\":[");
        for (i, s) in flag_names("StateMask", n.states).iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            json_str(out, s);
        }
        out.push_str("],\"checked\":");
        json_str(out, enum_name("Checked", n.checked));
        out.push_str(",\"expanded\":");
        json_str(out, enum_name("Expanded", n.expanded));
        out.push_str(",\"value\":");
        json_str(out, &n.value);
        out.push_str(",\"range\":[");
        for (i, v) in n.range.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            if v.is_finite() {
                let _ = write!(out, "{v}");
            } else {
                out.push_str("null");
            }
        }
        let b = n.bounds;
        let _ = write!(
            out,
            "],\"bounds\":[{},{},{},{}],\"actions\":[",
            b.x, b.y, b.width, b.height
        );
        for (i, s) in flag_names("A11yActions", n.actions).iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            json_str(out, s);
        }
        let _ = write!(out, "],\"level\":{},\"offscreen\":{}", n.level, n.offscreen);
        for (key, r) in [
            ("labelled_by", n.labelled_by),
            ("described_by", n.described_by),
            ("controls", n.controls),
        ] {
            match r {
                Some(to) => {
                    let _ = write!(out, ",\"{key}\":{to}");
                }
                None => {
                    let _ = write!(out, ",\"{key}\":null");
                }
            }
        }
        out.push_str(",\"lang\":");
        json_str(out, &n.lang);
        out.push_str(",\"children\":[");
        if depth < MAX_DEPTH {
            for (i, c) in n.children.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(&ci) = index.get(c) {
                    self.node_json(ci, index, out, depth + 1);
                }
            }
        }
        out.push_str("]}");
    }
}
