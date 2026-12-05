//! Text (spec 12): shaping, line breaking and measuring with Parley, behind this module's own
//! types (architecture.md). Glyph runs carry the font as [`Font`], which only the renderer
//! opens.
//!
//! Fonts: the bundled emergency font (Noto Sans, OFL, `core/fonts/`) is always registered.
//! Headless contexts use only bundled fonts, so text renders the same on every machine
//! (spec 12.1, 27.1); native contexts also find system fonts.

use std::collections::HashMap;
use std::sync::Arc;

mod editor;

pub use editor::{Edit, EditView, Editors, Motion};

use parley::editing::Cursor;
use parley::fontique::{Blob, Collection, CollectionOptions, GenericFamily, SourceCache};
use parley::layout::{Affinity, Cluster, ClusterSide};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontStyle, FontWeight, Layout, LayoutContext,
    LineHeight, PositionedLayoutItem, StyleProperty, TextWrapMode,
};

/// The emergency font of spec 12.1.
static EMERGENCY_FONT: &[u8] = include_bytes!("../../fonts/NotoSans-Regular.ttf");

/// Family name of the emergency font, appended to every family list.
const EMERGENCY_FAMILY: &str = "Noto Sans";

/// Slack added to a width before lines are broken. The width a node is drawn at is computed
/// again from its box and can lie a rounding error below the width it was measured at; the
/// last word must not wrap because of that.
const BREAK_SLACK: f32 = 1.0e-3;

/// Longest text a node shapes (rule N6: bounded work); longer text is cut at a character
/// boundary.
const MAX_TEXT: usize = 1 << 20;

/// A straight-alpha sRGB color.
pub type Color = [f32; 4];

/// The text properties of a node (spec 07, group Text), already resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    /// `font_family` as a CSS family list.
    pub families: String,
    /// `font_size` in px.
    pub size: f32,
    /// `font_weight` 1..1000.
    pub weight: f32,
    /// `font_style` is italic or oblique.
    pub italic: bool,
    /// `line_height` in px; `None` = from the font metrics.
    pub line_height: Option<f32>,
    /// `letter_spacing` in px.
    pub letter_spacing: f32,
    /// `color`.
    pub color: Color,
    /// `text_align` (enum `TextAlign`).
    pub align: u32,
    /// `text_wrap` is not `nowrap`.
    pub wrap: bool,
    /// `layout_direction` is right to left.
    pub rtl: bool,
}

/// A font a glyph run uses. Opaque outside the text and render modules.
#[derive(Clone, Debug)]
pub struct Font(pub(crate) parley::FontData);

/// Two fonts are the same when they are the same face of the same file.
impl PartialEq for Font {
    fn eq(&self, other: &Self) -> bool {
        self.0.data.id() == other.0.data.id() && self.0.index == other.0.index
    }
}

/// One positioned glyph, in px relative to the content box of its node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    /// Glyph ID in the font.
    pub id: u32,
    /// Pen position x.
    pub x: f32,
    /// Baseline y.
    pub y: f32,
}

/// Glyphs of one font, size and color.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRun {
    /// The font.
    pub font: Font,
    /// Size in px.
    pub size: f32,
    /// Synthetic italic: skew angle in degrees, when the family has no italic face.
    pub skew: Option<f32>,
    /// Synthetic bold, when the family has no face that heavy.
    pub embolden: bool,
    /// Fill color.
    pub color: Color,
    /// The glyphs.
    pub glyphs: Vec<Glyph>,
}

/// Size of a text: width and height of the lines, first baseline and line count.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Metrics {
    /// Width of the widest line.
    pub width: f32,
    /// Height of all lines.
    pub height: f32,
    /// Baseline of the first line from the top.
    pub baseline: f32,
    /// Number of lines.
    pub lines: u32,
}

/// A shaped text of one node; line breaking is redone per width.
struct Shaped {
    text: String,
    style: Style,
    layout: Layout<Color>,
    /// Width the lines were last broken for (bits of `f32`, `u32::MAX` = no limit).
    broken_for: Option<u32>,
}

/// Shaping state of one context.
pub struct TextEngine {
    fonts: FontContext,
    layouts: LayoutContext<Color>,
    shaped: HashMap<u32, Shaped>,
    /// Faces registered per font resource, to remove them on `RESOURCE_DESTROY`.
    registered: HashMap<u32, Vec<RegisteredFace>>,
    /// The editors of `input` nodes (spec 12.7).
    editors: HashMap<u32, editor::Editor>,
}

/// A face of a registered font: family and the attributes that identify it.
type RegisteredFace = (
    parley::fontique::FamilyId,
    parley::fontique::FontWidth,
    FontStyle,
    FontWeight,
);

impl std::fmt::Debug for TextEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextEngine")
            .field("nodes", &self.shaped.len())
            .finish_non_exhaustive()
    }
}

/// `text` cut to [`MAX_TEXT`] bytes at a character boundary.
fn bounded(text: &str) -> &str {
    if text.len() <= MAX_TEXT {
        return text;
    }
    let mut end = MAX_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `text_hit_test` (spec 09.3): the code point of the cluster at `point` in `layout` of
/// `text`, and 1 when the point lies on its trailing half (after it), else 0.
fn hit_of<B: parley::Brush>(layout: &Layout<B>, text: &str, point: [f32; 2]) -> (u32, u32) {
    let code_point = |byte: usize| {
        let before = text
            .get(..byte.min(text.len()))
            .map_or(0, |t| t.chars().count());
        u32::try_from(before).unwrap_or(u32::MAX)
    };
    match Cluster::from_point(layout, point[0], point[1]) {
        Some((cluster, side)) => {
            // the trailing half is the right one in left-to-right text, the left in RTL
            let after = (side == ClusterSide::Right) != cluster.is_rtl();
            (code_point(cluster.text_range().start), u32::from(after))
        }
        // no text: before the (absent) first character
        None => (code_point(text.len()), 0),
    }
}

/// `text_caret_rect` (spec 09.3): the caret before code point `index` of `text` in `layout`,
/// as x, y, width and height; past the end, after the last character.
fn caret_of<B: parley::Brush>(layout: &Layout<B>, text: &str, index: u32) -> [f32; 4] {
    let byte = text
        .char_indices()
        .nth(index as usize)
        .map_or(text.len(), |(i, _)| i);
    let b = Cursor::from_byte_index(layout, byte, Affinity::Downstream).geometry(layout, 1.0);
    #[expect(clippy::cast_possible_truncation, reason = "text geometry fits f32")]
    let rect = [
        b.x0 as f32,
        b.y0 as f32,
        (b.x1 - b.x0) as f32,
        (b.y1 - b.y0) as f32,
    ];
    rect
}

impl TextEngine {
    /// A text engine; `system_fonts` adds installed fonts (never in headless mode).
    pub fn new(system_fonts: bool) -> Self {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts,
        });
        let families = collection.register_fonts(Blob::new(Arc::new(EMERGENCY_FONT)), None);
        if !system_fonts {
            // without system fonts every generic family is the emergency font
            for generic in GenericFamily::all() {
                collection.set_generic_families(*generic, families.iter().map(|(id, _)| *id));
            }
        }
        Self {
            fonts: FontContext {
                collection,
                source_cache: SourceCache::default(),
            },
            layouts: LayoutContext::new(),
            shaped: HashMap::new(),
            registered: HashMap::new(),
            editors: HashMap::new(),
        }
    }

    /// Adds a font registered by the app (`RESOURCE_CREATE` kind `font`) under `resource`;
    /// false when no face could be read. All shaped text is dropped, because family
    /// resolution may change.
    pub fn register_font(&mut self, resource: u32, data: Arc<[u8]>) -> bool {
        let families = self
            .fonts
            .collection
            .register_fonts(Blob::new(Arc::new(data)), None);
        let faces: Vec<_> = families
            .into_iter()
            .flat_map(|(family, infos)| {
                infos
                    .into_iter()
                    .map(move |i| (family, i.width(), i.style(), i.weight()))
            })
            .collect();
        let any = !faces.is_empty();
        self.registered.insert(resource, faces);
        self.shaped.clear();
        any
    }

    /// Removes the faces of a destroyed font resource (spec 05.6 step 5).
    pub fn unregister_font(&mut self, resource: u32) {
        for (family, width, style, weight) in self.registered.remove(&resource).unwrap_or_default()
        {
            self.fonts
                .collection
                .unregister_font(family, width, style, weight);
        }
        self.shaped.clear();
    }

    /// Forgets the shaped text of a node (destroyed, or its text or style changed).
    pub fn forget(&mut self, node: u32) {
        self.shaped.remove(&node);
        self.editors.remove(&node);
    }

    fn shape(&mut self, text: &str, style: &Style) -> Layout<Color> {
        let families = format!("{}, \"{EMERGENCY_FAMILY}\"", style.families);
        let mut builder = self
            .layouts
            // no quantizing: layout keeps exact sizes, the renderer rounds baselines (spec 11.7)
            .ranged_builder(&mut self.fonts, bounded(text), 1.0, false);
        builder.push_default(StyleProperty::FontFamily(parley::FontFamily::Source(
            families.as_str().into(),
        )));
        // spec 12.2: the paragraph direction comes from layout_direction
        builder.set_base_direction(if style.rtl {
            parley::BaseDirection::Rtl
        } else {
            parley::BaseDirection::Ltr
        });
        builder.push_default(StyleProperty::FontSize(style.size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(style.weight)));
        builder.push_default(StyleProperty::FontStyle(if style.italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        }));
        builder.push_default(StyleProperty::LetterSpacing(style.letter_spacing));
        builder.push_default(StyleProperty::LineHeight(match style.line_height {
            Some(px) => LineHeight::Absolute(px),
            // spec 12.3: auto uses ascent, descent and line gap of the font
            None => LineHeight::NORMAL,
        }));
        builder.push_default(StyleProperty::TextWrapMode(if style.wrap {
            TextWrapMode::Wrap
        } else {
            TextWrapMode::NoWrap
        }));
        builder.build(bounded(text))
    }

    /// The shaped text of `node`, shaped again when text or style changed, with lines broken
    /// for `width` (`None` = no limit).
    fn layout(
        &mut self,
        node: u32,
        text: &str,
        style: &Style,
        width: Option<f32>,
    ) -> &Layout<Color> {
        let fresh = self
            .shaped
            .get(&node)
            .is_none_or(|s| s.text != text || !same_shape(&s.style, style));
        if fresh {
            let layout = self.shape(text, style);
            self.shaped.insert(
                node,
                Shaped {
                    text: text.to_owned(),
                    style: style.clone(),
                    layout,
                    broken_for: None,
                },
            );
        }
        let width = width
            .filter(|w| w.is_finite())
            .map(|w| w.max(0.0) + BREAK_SLACK);
        let key = width.map_or(u32::MAX, f32::to_bits);
        let shaped = self.shaped.entry(node).or_insert_with(|| Shaped {
            text: String::new(),
            style: style.clone(),
            layout: Layout::new(),
            broken_for: None,
        });
        if shaped.broken_for != Some(key) {
            // the alignment is applied while the lines are broken
            shaped
                .layout
                .set_alignment(alignment(style.align), AlignmentOptions::default());
            shaped.layout.break_all_lines(width);
            shaped.broken_for = Some(key);
        }
        &shaped.layout
    }

    /// `text_hit_test` (spec 09.3): the code point at `point` (relative to the content box)
    /// in the text of `node` laid out at `width`, and whether the point lies after it (1) or
    /// before it (0).
    pub fn hit_test(
        &mut self,
        node: u32,
        text: &str,
        style: &Style,
        width: f32,
        point: [f32; 2],
    ) -> (u32, u32) {
        let layout = self.layout(node, text, style, Some(width));
        hit_of(layout, bounded(text), point)
    }

    /// `text_caret_rect` (spec 09.3): the caret before code point `index` of the text of
    /// `node` laid out at `width`, as x, y, width and height relative to the content box.
    pub fn caret_rect(
        &mut self,
        node: u32,
        text: &str,
        style: &Style,
        width: f32,
        index: u32,
    ) -> [f32; 4] {
        let layout = self.layout(node, text, style, Some(width));
        caret_of(layout, bounded(text), index)
    }

    /// `font_families` (spec 09.3): every family the text engine knows, sorted, once each.
    pub fn family_names(&mut self) -> Vec<String> {
        let mut names: Vec<String> = self
            .fonts
            .collection
            .family_names()
            .map(str::to_owned)
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Size of the text of `node` with lines broken at `width`.
    pub fn measure(&mut self, node: u32, text: &str, style: &Style, width: Option<f32>) -> Metrics {
        let layout = self.layout(node, text, style, width);
        metrics(layout)
    }

    /// The glyph runs of `node` laid out at `width`, relative to its content box.
    pub fn glyph_runs(
        &mut self,
        node: u32,
        text: &str,
        style: &Style,
        width: f32,
    ) -> Vec<GlyphRun> {
        let layout = self.layout(node, text, style, Some(width));
        runs_of(layout, style.color)
    }

    /// Glyph runs of a text that belongs to no node on one line, not cached: the start at
    /// x = 0 and the first baseline at y = 0 (canvas `TEXT`, spec 14.7).
    pub fn line_runs(&mut self, text: &str, style: &Style) -> Vec<GlyphRun> {
        let mut layout = self.shape(text, style);
        layout.break_all_lines(None);
        let baseline = layout.lines().next().map_or(0.0, |l| l.metrics().baseline);
        let mut runs = runs_of(&layout, style.color);
        for g in runs.iter_mut().flat_map(|r| r.glyphs.iter_mut()) {
            g.y -= baseline;
        }
        runs
    }

    /// Measures a text that belongs to no node (query `text_measure`, spec 09.3).
    pub fn measure_free(&mut self, text: &str, style: &Style, width: Option<f32>) -> Metrics {
        let mut layout = self.shape(text, style);
        layout.break_all_lines(
            width
                .filter(|w| w.is_finite())
                .map(|w| w.max(0.0) + BREAK_SLACK),
        );
        metrics(&layout)
    }
}

/// Whether two styles shape the same: everything but the color counts.
fn same_shape(a: &Style, b: &Style) -> bool {
    Style {
        color: b.color,
        ..a.clone()
    } == *b
}

/// The glyph runs of a laid-out text, in `color`.
fn runs_of(layout: &Layout<Color>, color: Color) -> Vec<GlyphRun> {
    let mut runs = Vec::new();
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            let glyphs = run
                .positioned_glyphs()
                .map(|g| Glyph {
                    id: g.id,
                    x: g.x,
                    y: g.y,
                })
                .collect();
            let synthesis = run.run().synthesis();
            runs.push(GlyphRun {
                font: Font(run.run().font().clone()),
                size: run.run().font_size(),
                skew: synthesis.skew(),
                embolden: synthesis.embolden(),
                // the color is not part of the shaped text, so changing it reshapes nothing
                color,
                glyphs,
            });
        }
    }
    runs
}

fn metrics(layout: &Layout<Color>) -> Metrics {
    Metrics {
        width: layout.width(),
        height: layout.height(),
        baseline: layout.lines().next().map_or(0.0, |l| l.metrics().baseline),
        lines: u32::try_from(layout.len()).unwrap_or(u32::MAX),
    }
}

fn alignment(value: u32) -> Alignment {
    use crate::schema::enums::text_align as a;
    // start and end follow the paragraph direction; left and right are physical (spec 11.6)
    match value {
        a::END => Alignment::End,
        a::LEFT => Alignment::Left,
        a::RIGHT => Alignment::Right,
        a::CENTER => Alignment::Center,
        a::JUSTIFY => Alignment::Justify,
        _ => Alignment::Start,
    }
}

#[cfg(test)]
mod tests;
