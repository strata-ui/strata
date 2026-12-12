//! Text in the kernel (spec 12): resolves the text properties of a node into a
//! [`text::Style`] and serves the layout and scene stages.

use std::borrow::Cow;

use super::Kernel;
use crate::nodes::Slot;
use crate::parser::formats::{Cursor, string_list};
use crate::schema::enums::{font_style, input_kind, layout_direction, text_wrap, unit};
use crate::schema::{DefaultValue, NodeId, NodeType, PropertyInfo, prop};
use crate::style::{Resolved, Value};
use crate::text::{Decoration, GlyphRun, Metrics, Style};

/// Largest `line_height` in px; larger values are clamped (rule N6).
const MAX_LINE_HEIGHT: f32 = 1.0e5;

/// Largest `letter_spacing` in px, either way.
const MAX_LETTER_SPACING: f32 = 1.0e4;

/// Most OpenType features a node applies (rule N6: bounded work per shaping).
const MAX_FEATURES: usize = 64;

/// Width of an `input` without a set width (spec 11.3).
const INPUT_WIDTH: f32 = 200.0;

/// Generic family names of spec 12.1; everything else is quoted as a family name.
const GENERIC: [&str; 5] = ["system-ui", "sans-serif", "serif", "monospace", "emoji"];

/// A family list as CSS `font-family` text.
fn css_families<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for name in names {
        if !out.is_empty() {
            out.push_str(", ");
        }
        if name.is_empty() {
            continue;
        }
        if GENERIC.contains(&name) {
            out.push_str(name);
        } else {
            // quotes and backslashes cannot end the quoted name early
            out.push('"');
            out.extend(name.chars().filter(|c| *c != '"' && *c != '\\'));
            out.push('"');
        }
    }
    if out.is_empty() {
        out.push_str("system-ui");
    }
    out
}

/// A `FontFeatures` value (spec 04.4) as tags and values; values above `u16::MAX` are
/// clamped. Malformed data, which `SET_DATA` already rejects, yields no features.
fn font_features(bytes: &[u8]) -> Vec<([u8; 4], u16)> {
    let mut cursor = Cursor::new(bytes);
    let Ok(count) = cursor.count(8) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for _ in 0..count.min(u32::try_from(MAX_FEATURES).unwrap_or(u32::MAX)) {
        let (Ok(tag), Ok(value)) = (cursor.u32(), cursor.u32()) else {
            break;
        };
        out.push((tag.to_le_bytes(), u16::try_from(value).unwrap_or(u16::MAX)));
    }
    out
}

fn f32_of(w: [u32; 4]) -> f32 {
    f32::from_bits(w[0])
}

fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

impl Kernel {
    /// The bytes of a data or string property, borrowed from the store.
    pub(super) fn data(&self, slot: Slot, id: u16) -> Option<&[u8]> {
        match PropertyInfo::get(id).map(|info| self.effective(slot, info)) {
            Some(Resolved::Set(Value::Data(d))) => Some(d),
            Some(Resolved::Default(DefaultValue::Text(t))) => Some(t.as_bytes()),
            _ => None,
        }
    }

    /// The text properties of a node, resolved with inheritance (spec 07.1).
    pub(super) fn text_style(&self, slot: Slot) -> Style {
        let families = match self.data(slot, prop::FONT_FAMILY) {
            Some(bytes) => {
                let mut cursor = Cursor::new(bytes);
                match string_list(&mut cursor) {
                    Ok(names) => css_families(names.into_iter()),
                    // the schema default is plain text, not a StringList
                    Err(_) => css_families(std::str::from_utf8(bytes).ok().into_iter()),
                }
            }
            None => css_families(std::iter::empty()),
        };
        let size =
            finite_or(f32_of(self.scaled_words(slot, prop::FONT_SIZE)), 14.0).clamp(0.0, 4096.0);
        let line_height = self.words(slot, prop::LINE_HEIGHT);
        let line_height = match line_height[1] {
            unit::PX => Some(f32::from_bits(line_height[0])),
            unit::EM => Some(f32::from_bits(line_height[0]) * size),
            unit::PERCENT => Some(f32::from_bits(line_height[0]) / 100.0 * size),
            _ => None,
        }
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v.min(MAX_LINE_HEIGHT));
        let color = self.words(slot, prop::COLOR).map(|w| {
            let v = f32::from_bits(w);
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        Style {
            families,
            size,
            weight: finite_or(f32_of(self.words(slot, prop::FONT_WEIGHT)), 400.0)
                .clamp(1.0, 1000.0),
            italic: self.words(slot, prop::FONT_STYLE)[0] != font_style::NORMAL,
            stretch: finite_or(f32_of(self.words(slot, prop::FONT_STRETCH)), 1.0).clamp(0.5, 2.0),
            features: self
                .data(slot, prop::FONT_FEATURES)
                .map_or_else(Vec::new, font_features),
            line_height,
            letter_spacing: finite_or(f32_of(self.words(slot, prop::LETTER_SPACING)), 0.0)
                .clamp(-MAX_LETTER_SPACING, MAX_LETTER_SPACING),
            color,
            align: self.words(slot, prop::TEXT_ALIGN)[0],
            wrap: self.words(slot, prop::TEXT_WRAP)[0] != text_wrap::NOWRAP,
            rtl: self.words(slot, prop::LAYOUT_DIRECTION)[0] == layout_direction::RTL,
            decoration: self.words(slot, prop::TEXT_DECORATION)[0],
            overflow: self.words(slot, prop::TEXT_OVERFLOW)[0],
            max_lines: self.words(slot, prop::MAX_LINES)[0],
        }
    }

    /// The plain text of a `text` node, borrowed; `rich_text` comes later (spec 12.4).
    pub(super) fn text_of(&self, slot: Slot) -> Option<Cow<'_, str>> {
        if self.nodes.node_type(slot) != Some(NodeType::Text) {
            return None;
        }
        // SET_DATA checked the UTF-8; the lossy view never copies valid text
        Some(String::from_utf8_lossy(
            self.data(slot, prop::TEXT).unwrap_or_default(),
        ))
    }

    /// Content size of a text node for layout (spec 11.3).
    pub(super) fn measure_text(&self, id: u32, width: Option<f32>) -> Option<[f32; 2]> {
        let slot = self.nodes.slot(NodeId(id))?;
        // spec 11.3: an image has its natural size, 0 x 0 before loading
        if self.nodes.node_type(slot) == Some(NodeType::Image) {
            #[expect(clippy::cast_precision_loss, reason = "image edges are at most 16384")]
            let size = self
                .image_of(slot)
                .map_or([0.0; 2], |img| [img.width as f32, img.height as f32]);
            return Some(size);
        }
        // spec 11.3: a path has the size of its `view_box`, otherwise of its bounds
        if self.nodes.node_type(slot) == Some(NodeType::Path) {
            let [_, _, w, h] = self.words(slot, prop::VIEW_BOX).map(f32::from_bits);
            if w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite() {
                return Some([w, h]);
            }
            let data = self.text(slot, prop::PATH_DATA);
            return Some(crate::render::path_size(&data).unwrap_or([0.0; 2]));
        }
        // spec 11.3: an input is 200 px wide and one line high, three with `multiline`
        if self.nodes.node_type(slot) == Some(NodeType::Input) {
            let style = self.text_style(slot);
            let lines = if self.words(slot, prop::INPUT_KIND)[0] == input_kind::MULTILINE {
                3.0
            } else {
                1.0
            };
            let line = self
                .text
                .get()?
                .borrow_mut()
                .measure_free(" ", &style, None)
                .height;
            return Some([INPUT_WIDTH, line * lines]);
        }
        let content = self.text_of(slot)?;
        let style = self.text_style(slot);
        let engine = self.text.get()?;
        let m = engine.borrow_mut().measure(id, &content, &style, width);
        Some([m.width, m.height])
    }

    /// Glyph runs of a text node laid out at `width`, relative to its content box.
    pub(super) fn glyphs_of(&self, id: u32, width: f32) -> Vec<GlyphRun> {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return Vec::new();
        };
        let Some(content) = self.text_of(slot) else {
            return Vec::new();
        };
        let style = self.text_style(slot);
        self.text.get().map_or_else(Vec::new, |engine| {
            engine.borrow_mut().glyph_runs(id, &content, &style, width)
        })
    }

    /// Decoration lines of a text node laid out at `width` (spec 07 `text_decoration`),
    /// relative to its content box.
    pub(super) fn decorations_of(&self, id: u32, width: f32) -> Vec<Decoration> {
        let Some(slot) = self.nodes.slot(NodeId(id)) else {
            return Vec::new();
        };
        let Some(content) = self.text_of(slot) else {
            return Vec::new();
        };
        let style = self.text_style(slot);
        self.text.get().map_or_else(Vec::new, |engine| {
            engine.borrow_mut().decorations(id, &content, &style, width)
        })
    }

    /// `text_hit_test` (`index` none) and `text_caret_rect` on a `text` or `input` node
    /// (spec 09.3); positions are local to the border box (spec 08). The answer as `v`.
    pub(super) fn text_query(
        &self,
        id: u32,
        local: [f32; 2],
        index: Option<u32>,
    ) -> Option<[u32; 4]> {
        let slot = self.nodes.slot(NodeId(id))?;
        if self.nodes.node_type(slot)? == NodeType::Input {
            return self.input_text_query(id, local, index);
        }
        let content = self.text_of(slot)?;
        let style = self.text_style(slot);
        let layout = self.layout.get().and_then(Option::as_ref)?;
        let (inner, rect) = (layout.content(id)?, layout.rect(id)?);
        let shift = [inner.x - rect.x, inner.y - rect.y];
        let mut engine = self.text.get()?.borrow_mut();
        Some(match index {
            None => {
                let point = [local[0] - shift[0], local[1] - shift[1]];
                let (at, side) = engine.hit_test(id, &content, &style, inner.width, point);
                [at, side, 0, 0]
            }
            Some(index) => {
                let mut r = engine.caret_rect(id, &content, &style, inner.width, index);
                r[0] += shift[0];
                r[1] += shift[1];
                r.map(f32::to_bits)
            }
        })
    }

    /// `font_families` (spec 09.3).
    pub(super) fn font_families(&self) -> Vec<String> {
        self.text
            .get()
            .map_or_else(Vec::new, |engine| engine.borrow_mut().family_names())
    }

    /// `text_measure` query (spec 09.3): `text` measured with the text style of `node`.
    pub(super) fn measure_query(&self, node: u32, content: &str, width: f32) -> Option<Metrics> {
        let slot = self.nodes.slot(NodeId(node))?;
        let style = self.text_style(slot);
        // a negative width is no room at all; infinity is no limit
        let width = width.is_finite().then_some(width.max(0.0));
        let engine = self.text.get()?;
        let m = engine.borrow_mut().measure_free(content, &style, width);
        Some(m)
    }

    /// A font resource is ready (spec 12.1: registered fonts come first): every text is
    /// shaped and laid out again.
    /// Returns false when no face of the font could be read.
    pub(super) fn text_font(&mut self, resource: u32, data: &std::sync::Arc<[u8]>) -> bool {
        let any = self.text.get().is_some_and(|engine| {
            engine
                .borrow_mut()
                .register_font(resource, std::sync::Arc::clone(data))
        });
        self.layout_restyle_all();
        any
    }

    /// A font resource was destroyed: its faces are no longer found.
    pub(super) fn text_font_removed(&mut self, resource: u32) {
        if let Some(engine) = self.text.get() {
            engine.borrow_mut().unregister_font(resource);
        }
        self.layout_restyle_all();
    }

    /// A node was destroyed: its shaped text goes.
    pub(super) fn text_removed(&mut self, id: u32) {
        if let Some(engine) = self.text.get() {
            engine.borrow_mut().forget(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_FEATURES, css_families, font_features};

    #[test]
    fn family_lists_become_css() {
        assert_eq!(
            css_families(["Inter", "system-ui", "We\"ird"].into_iter()),
            "\"Inter\", system-ui, \"Weird\""
        );
        assert_eq!(css_families(std::iter::empty()), "system-ui");
    }

    #[test]
    fn font_features_decode_bounded() {
        let entry = |tag: &[u8; 4], value: u32| {
            let mut out = tag.to_vec();
            out.extend(value.to_le_bytes());
            out
        };
        let mut bytes = 2u32.to_le_bytes().to_vec();
        bytes.extend(entry(b"tnum", 1));
        bytes.extend(entry(b"salt", 70_000));
        assert_eq!(
            font_features(&bytes),
            vec![(*b"tnum", 1), (*b"salt", u16::MAX)]
        );
        // a count the bytes cannot hold yields nothing
        assert!(font_features(&9u32.to_le_bytes()).is_empty());
        assert!(font_features(&[]).is_empty());
        let count = u32::try_from(MAX_FEATURES + 5).unwrap_or(u32::MAX);
        let mut many = count.to_le_bytes().to_vec();
        for _ in 0..count {
            many.extend(entry(b"liga", 0));
        }
        assert_eq!(font_features(&many).len(), MAX_FEATURES);
    }
}
