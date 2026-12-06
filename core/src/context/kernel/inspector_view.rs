//! The Inspector's lines (spec 27.4): the frame times, the node tree, the properties of the
//! selected node with their origin, its layout box and semantics.

use std::fmt::Write as _;

use super::Kernel;
use crate::schema::{EnumInfo, NodeId, NodeType, PropertyInfo, StateMask, ValueType};
use crate::style::Value;

/// Tree lines at most, so a huge tree stays usable (rule N6).
const MAX_TREE: usize = 2000;
/// Characters of a text node shown in its tree line.
const PREVIEW: usize = 24;

/// A property value as text.
pub(super) fn format_value(info: &PropertyInfo, value: &Value) -> String {
    let w = match value {
        Value::Data(d) => {
            return match info.ty {
                ValueType::String => format!("{:?}", String::from_utf8_lossy(d)),
                _ => format!("<{} bytes>", d.len()),
            };
        }
        Value::Fixed(w) => *w,
    };
    let f = |i: usize| f32::from_bits(w[i]);
    match info.ty {
        ValueType::F32 => format!("{}", f(0)),
        ValueType::I32 => format!("{}", i32::from_ne_bytes(w[0].to_ne_bytes())),
        ValueType::U32 | ValueType::Resource | ValueType::Node => format!("{}", w[0]),
        ValueType::Bool => format!("{}", w[0] != 0),
        ValueType::Enum(e) => e
            .info()
            .and_then(|e| enum_name(e, w[0]))
            .map_or_else(|| w[0].to_string(), str::to_owned),
        ValueType::Flags(e) => e
            .info()
            .map_or_else(|| format!("{:#x}", w[0]), |e| flag_names(e, w[0])),
        ValueType::Color => format!("rgba({:.3}, {:.3}, {:.3}, {:.3})", f(0), f(1), f(2), f(3)),
        ValueType::Length => {
            let unit = EnumInfo::by_name("Unit")
                .and_then(|u| enum_name(u, w[1]))
                .unwrap_or("?");
            format!("{} {unit}", f(0))
        }
        ValueType::Vec2 => format!("{}, {}", f(0), f(1)),
        ValueType::Vec4 | ValueType::Rect => format!("{}, {}, {}, {}", f(0), f(1), f(2), f(3)),
        _ => format!("{:#x} {:#x} {:#x} {:#x}", w[0], w[1], w[2], w[3]),
    }
}

fn enum_name(e: &EnumInfo, v: u32) -> Option<&'static str> {
    let i = usize::try_from(v.checked_sub(e.start)?).ok()?;
    e.names.get(i).copied()
}

fn flag_names(e: &EnumInfo, v: u32) -> String {
    let names: Vec<&str> = e
        .names
        .iter()
        .enumerate()
        .filter(|(i, _)| u32::try_from(*i).is_ok_and(|i| i < 32 && v & (1 << i) != 0))
        .map(|(_, n)| *n)
        .collect();
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(" | ")
    }
}

impl Kernel {
    /// The frame times per stage, one line.
    pub(super) fn inspector_times(&self) -> String {
        if self.debug.stages.is_empty() {
            return "frame: no times yet".to_owned();
        }
        let mut s = String::from("frame:");
        for (name, ms) in &self.debug.stages {
            let _ = write!(s, "  {name} {ms:.2} ms");
        }
        s
    }

    /// The app's windows and their nodes in pre-order: depth, node and its line.
    pub(super) fn inspector_tree(&self) -> Vec<(usize, u32, String)> {
        let mut windows: Vec<u32> = self
            .windows
            .keys()
            .copied()
            .filter(|w| *w != self.inspector.window)
            .collect();
        windows.sort_unstable();
        let mut out = Vec::new();
        for window in windows {
            let mut stack = vec![(window, 0usize)];
            while let Some((id, depth)) = stack.pop() {
                if out.len() >= MAX_TREE {
                    out.push((0, 0, format!("… more than {MAX_TREE} nodes")));
                    return out;
                }
                let Some(slot) = self.nodes.slot(NodeId(id)) else {
                    continue;
                };
                out.push((depth, id, self.inspector_label(id)));
                let kids: Vec<u32> = self
                    .nodes
                    .children(slot)
                    .map(|c| self.nodes.id(c).0)
                    .collect();
                stack.extend(kids.into_iter().rev().map(|c| (c, depth + 1)));
                if depth == 0 {
                    let mut overlays = self.overlays_of(id);
                    overlays.reverse();
                    stack.extend(overlays.into_iter().map(|o| (o, 1)));
                }
            }
        }
        out
    }

    /// `type #id`, a text's beginning, `(internal)` for template nodes.
    fn inspector_label(&self, id: u32) -> String {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return format!("#{id}");
        };
        let ty = self.nodes.node_type(slot).map_or("?", NodeType::name);
        let mut s = format!("{ty} #{id}");
        if super::instance::is_internal(id) {
            s.push_str(" (internal)");
        }
        if self.nodes.node_type(slot) == Some(NodeType::Text)
            && let Some(t) = self.text_of(slot)
        {
            let preview: String = t.chars().take(PREVIEW).collect();
            let _ = write!(s, " {preview:?}");
        }
        if self.inspector.selected == Some(id) {
            s.insert_str(0, "▶ ");
        }
        s
    }

    /// The selected node: its box, its own properties with their origin, its semantics.
    pub(super) fn inspector_details(&self) -> Vec<String> {
        let Some(id) = self.inspector.selected else {
            return vec!["Select a node in the tree.".to_owned()];
        };
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return vec![format!("#{id} no longer exists")];
        };
        let mut out = vec![self.inspector_label(id)];
        match self
            .layout
            .get()
            .and_then(Option::as_ref)
            .and_then(|l| l.rect(id))
        {
            Some(r) => out.push(format!("box: {} {} {} x {}", r.x, r.y, r.width, r.height)),
            None => out.push("box: not laid out".to_owned()),
        }
        out.push(format!("state: {}", self.inspector_states(slot)));
        out.push("properties (origin):".to_owned());
        let internal = super::instance::is_internal(id);
        for (p, mask, value) in self.store.entries(slot) {
            let Some(info) = PropertyInfo::get(p.0) else {
                continue;
            };
            // spec 27.4: app, template, state variant or animation
            let mut origin = if internal || self.instance_owns(id, p.0) {
                "template"
            } else {
                "app"
            }
            .to_owned();
            let mut name = info.name.to_owned();
            if mask != StateMask::BASE {
                let states = EnumInfo::by_name("StateMask")
                    .map_or_else(String::new, |e| flag_names(e, mask.0));
                let _ = write!(name, "[{states}]");
                origin = format!("state variant, {origin}");
            }
            let mut line = format!("  {name} = {} ({origin})", format_value(info, value));
            if mask == StateMask::BASE
                && let Some(shown) = self.shown(slot, p.0)
            {
                let _ = write!(line, " → {} (animation)", format_value(info, shown));
            }
            out.push(line);
        }
        out.push("semantics:".to_owned());
        let tree = self.semantics_of(id);
        let mut depth: crate::nodes::IdMap<u64, usize> = crate::nodes::IdMap::default();
        for n in &tree.nodes {
            let d = depth.get(&n.key()).copied().unwrap_or(0);
            for c in &n.children {
                depth.insert(*c, d + 1);
            }
            let role = EnumInfo::by_name("Role")
                .and_then(|e| enum_name(e, n.role))
                .unwrap_or("?");
            out.push(format!(
                "{}{role} {:?} #{}",
                "  ".repeat(d + 1),
                n.name,
                n.id
            ));
            if out.len() > 400 {
                break;
            }
        }
        out
    }

    fn inspector_states(&self, slot: crate::nodes::Slot) -> String {
        let s = self.state(slot).0;
        EnumInfo::by_name("StateMask").map_or_else(|| format!("{s:#x}"), |e| flag_names(e, s))
    }
}

#[cfg(test)]
mod tests {
    use super::format_value;
    use crate::schema::{PropertyInfo, prop};
    use crate::style::Value;

    #[test]
    fn values_read_as_their_types() {
        let info = |p| PropertyInfo::get(p).unwrap_or_else(|| panic!("{p}"));
        let fixed = |w: [u32; 4]| Value::Fixed(w);
        assert_eq!(
            format_value(info(prop::WIDTH), &fixed([40.0f32.to_bits(), 0, 0, 0])),
            "40 px"
        );
        assert_eq!(format_value(info(prop::VISIBLE), &fixed([0; 4])), "false");
        assert_eq!(
            format_value(info(prop::FLEX_DIRECTION), &fixed([1, 0, 0, 0])),
            "column"
        );
        assert_eq!(
            format_value(
                info(prop::TEXT),
                &Value::Data(std::sync::Arc::from(&b"hi"[..]))
            ),
            "\"hi\""
        );
    }
}
