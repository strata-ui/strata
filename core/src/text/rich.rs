//! Rich text (spec 12.4, 04.4 `RichText`): spans resolved into runs that do not overlap,
//! applied while shaping, and the geometry of span backgrounds and links.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use parley::editing::{Cursor, Selection};
use parley::layout::{Affinity, Cluster};
use parley::setting::{FontFeature, Tag};
use parley::{
    FontFeatures, FontStyle, FontWeight, FontWidth, Layout, LineHeight, RangedBuilder,
    StyleProperty,
};

use super::{Color, Decoration, EMERGENCY_FAMILY};

/// The brush of text without a span color: drawn in the node's `color`, so that changing
/// it reshapes nothing. Colors are clamped to 0..1, so no span color is negative.
pub(super) const INHERIT: Color = [-1.0, 0.0, 0.0, 0.0];

/// The color a glyph brush stands for: its own, or `fallback` for [`INHERIT`].
pub(super) fn color_of(brush: Color, fallback: Color) -> Color {
    if brush[0] < 0.0 { fallback } else { brush }
}

/// Whether two sets of floats are bit for bit the same (colors and pen positions that come
/// from the same source, not computed values to compare with a margin).
pub(super) fn same<const N: usize>(a: [f32; N], b: [f32; N]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

/// The `font_features` of a span: OpenType tags and values, shared between its pieces.
pub type SpanFeatures = Arc<[([u8; 4], u16)]>;

/// `line_height` of a span.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpanLineHeight {
    /// From the font metrics.
    Auto,
    /// In px.
    Px(f32),
    /// A multiple of the font size (`em` and `percent`).
    Em(f32),
}

/// What a span sets (spec 04.4 `RichText`); `None` keeps the value of the node.
///
/// Values of variable size are shared, so the runs a span is split into do not copy them
/// (rule N6).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpanStyle {
    /// `font_family` as a CSS family list.
    pub families: Option<Arc<str>>,
    /// `font_size` in px.
    pub size: Option<f32>,
    /// `font_weight`.
    pub weight: Option<f32>,
    /// `font_style` is italic or oblique.
    pub italic: Option<bool>,
    /// `font_stretch` as a width ratio.
    pub stretch: Option<f32>,
    /// `font_features`.
    pub features: Option<SpanFeatures>,
    /// `line_height`.
    pub line_height: Option<SpanLineHeight>,
    /// `letter_spacing` in px.
    pub letter_spacing: Option<f32>,
    /// `color`.
    pub color: Option<Color>,
    /// `text_decoration` flags.
    pub decoration: Option<u32>,
    /// `span_background`.
    pub background: Option<Color>,
    /// `span_link` is set: the span is a link.
    pub link: bool,
}

/// Number of properties a span can set; the last is the link.
const KINDS: usize = 12;
const LINK: usize = KINDS - 1;

impl SpanStyle {
    fn has(&self, k: usize) -> bool {
        match k {
            0 => self.families.is_some(),
            1 => self.size.is_some(),
            2 => self.weight.is_some(),
            3 => self.italic.is_some(),
            4 => self.stretch.is_some(),
            5 => self.features.is_some(),
            6 => self.line_height.is_some(),
            7 => self.letter_spacing.is_some(),
            8 => self.color.is_some(),
            9 => self.decoration.is_some(),
            10 => self.background.is_some(),
            _ => self.link,
        }
    }

    /// Takes property `k` from `other`.
    fn take(&mut self, other: &Self, k: usize) {
        match k {
            0 => self.families.clone_from(&other.families),
            1 => self.size = other.size,
            2 => self.weight = other.weight,
            3 => self.italic = other.italic,
            4 => self.stretch = other.stretch,
            5 => self.features.clone_from(&other.features),
            6 => self.line_height = other.line_height,
            7 => self.letter_spacing = other.letter_spacing,
            8 => self.color = other.color,
            9 => self.decoration = other.decoration,
            10 => self.background = other.background,
            _ => self.link = other.link,
        }
    }
}

/// A span as the app sent it: code point range (end exclusive) and what it sets.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// First code point.
    pub start: u32,
    /// Code point after the last.
    pub end: u32,
    /// The properties.
    pub style: SpanStyle,
}

/// A piece of the text with one set of span properties: byte range, the properties (per
/// property, the span listed last wins) and the index of the link span covering it.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// Byte range in the text.
    pub range: Range<usize>,
    /// What the spans over it set.
    pub style: SpanStyle,
    /// Index of the span whose link this piece belongs to.
    pub link: Option<u32>,
}

/// Resolves `spans` over `text` into runs in text order that do not overlap (spec 04.4:
/// spans listed later take precedence). Pieces no span sets anything on are left out.
///
/// One sweep over the span edges with a set of covering spans per property, so the work
/// stays O(n log n) for any overlap (rule N6).
pub fn resolve(text: &str, spans: &[Span]) -> Vec<Run> {
    // (code point, starts, span index)
    let mut edges: Vec<(u32, bool, usize)> = spans
        .iter()
        .enumerate()
        .filter(|(_, s)| s.start < s.end && s.style != SpanStyle::default())
        .flat_map(|(i, s)| [(s.start, true, i), (s.end, false, i)])
        .collect();
    edges.sort_unstable_by_key(|e| e.0);
    let bytes = byte_offsets(text, edges.iter().map(|e| e.0));
    let byte = |at: u32| {
        bytes
            .binary_search_by_key(&at, |b| b.0)
            .map_or(text.len(), |i| bytes[i].1)
    };
    let mut covering: [BTreeSet<usize>; KINDS] = Default::default();
    let mut out: Vec<Run> = Vec::new();
    let mut i = 0;
    while let Some(&(at, _, _)) = edges.get(i) {
        while let Some(&(_, starts, s)) = edges.get(i).filter(|e| e.0 == at) {
            for (k, set) in covering.iter_mut().enumerate() {
                if spans[s].style.has(k) {
                    if starts {
                        set.insert(s);
                    } else {
                        set.remove(&s);
                    }
                }
            }
            i += 1;
        }
        let Some(&(next, _, _)) = edges.get(i) else {
            break;
        };
        let mut style = SpanStyle::default();
        for (k, set) in covering.iter().enumerate() {
            if let Some(&s) = set.last() {
                style.take(&spans[s].style, k);
            }
        }
        if style == SpanStyle::default() {
            continue;
        }
        let link = covering[LINK]
            .last()
            .map(|&s| u32::try_from(s).unwrap_or(u32::MAX));
        let range = byte(at)..byte(next);
        match out.last_mut() {
            Some(last)
                if last.range.end == range.start && last.style == style && last.link == link =>
            {
                last.range.end = range.end;
            }
            _ => out.push(Run { range, style, link }),
        }
    }
    out
}

/// Byte offsets of the sorted code point indices `points` in `text`; points past the end
/// map to its length.
fn byte_offsets(text: &str, points: impl Iterator<Item = u32>) -> Vec<(u32, usize)> {
    let mut out: Vec<(u32, usize)> = Vec::new();
    let mut chars = text
        .char_indices()
        .map(|(b, _)| b)
        .chain(std::iter::once(text.len()));
    let (mut index, mut at) = (0u32, chars.next().unwrap_or(0));
    for point in points {
        if out.last().is_some_and(|p| p.0 == point) {
            continue;
        }
        while index < point {
            match chars.next() {
                Some(b) => at = b,
                None => break,
            }
            index += 1;
        }
        let at = if index < point { text.len() } else { at };
        out.push((point, at));
    }
    out
}

/// `range` cut to `text` and moved to character boundaries; `None` when nothing is left.
fn clamp(text: &str, range: &Range<usize>) -> Option<Range<usize>> {
    let fit = |at: usize| {
        let mut at = at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let range = fit(range.start)..fit(range.end);
    (range.start < range.end).then_some(range)
}

/// The runs before byte `end`, the last one cut there.
pub(super) fn clip(runs: &[Run], end: usize) -> Vec<Run> {
    runs.iter()
        .filter(|r| r.range.start < end)
        .map(|r| Run {
            range: r.range.start..r.range.end.min(end),
            ..r.clone()
        })
        .collect()
}

/// Applies the runs to the shaping of `text`.
pub(super) fn push_runs(builder: &mut RangedBuilder<'_, Color>, text: &str, runs: &[Run]) {
    // a family list is parsed on every push: neighbouring runs with the same list push it
    // once
    let mut families: Option<(Arc<str>, Range<usize>)> = None;
    let push_families = |builder: &mut RangedBuilder<'_, Color>,
                         pending: Option<(Arc<str>, Range<usize>)>| {
        if let Some((list, range)) = pending {
            let list = format!("{list}, \"{EMERGENCY_FAMILY}\"");
            builder.push(
                StyleProperty::FontFamily(parley::FontFamily::Source(list.as_str().into())),
                range,
            );
        }
    };
    for run in runs {
        let Some(range) = clamp(text, &run.range) else {
            continue;
        };
        let s = &run.style;
        match (&mut families, &s.families) {
            (Some((list, r)), Some(next)) if Arc::ptr_eq(list, next) && r.end == range.start => {
                r.end = range.end;
            }
            (_, next) => {
                let next = next.as_ref().map(|n| (Arc::clone(n), range.clone()));
                push_families(builder, std::mem::replace(&mut families, next));
            }
        }
        let mut push = |p: StyleProperty<'_, Color>| builder.push(p, range.clone());
        if let Some(size) = s.size {
            push(StyleProperty::FontSize(size));
        }
        if let Some(weight) = s.weight {
            push(StyleProperty::FontWeight(FontWeight::new(weight)));
        }
        if let Some(italic) = s.italic {
            push(StyleProperty::FontStyle(if italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            }));
        }
        if let Some(stretch) = s.stretch {
            push(StyleProperty::FontWidth(FontWidth::from_ratio(stretch)));
        }
        if let Some(features) = &s.features {
            let list: Vec<FontFeature> = features
                .iter()
                .map(|(tag, value)| FontFeature::new(Tag::new(tag), *value))
                .collect();
            push(StyleProperty::FontFeatures(FontFeatures::List(Cow::Owned(
                list,
            ))));
        }
        if let Some(height) = s.line_height {
            push(StyleProperty::LineHeight(match height {
                SpanLineHeight::Auto => LineHeight::NORMAL,
                SpanLineHeight::Px(px) => LineHeight::Absolute(px),
                SpanLineHeight::Em(em) => LineHeight::FontSizeRelative(em),
            }));
        }
        if let Some(spacing) = s.letter_spacing {
            push(StyleProperty::LetterSpacing(spacing));
        }
        if let Some(color) = s.color {
            push(StyleProperty::Brush(color));
        }
    }
    push_families(builder, families);
}

/// The span properties at byte `at`, if a span covers it.
pub(super) fn at(runs: &[Run], at: usize) -> Option<&Run> {
    let i = runs.partition_point(|r| r.range.end <= at);
    runs.get(i).filter(|r| r.range.start <= at)
}

/// The boxes of the text in `range` of `layout`: x, y, width and height per line.
fn boxes(layout: &Layout<Color>, range: Range<usize>) -> Vec<[f32; 4]> {
    let selection = Selection::new(
        Cursor::from_byte_index(layout, range.start, Affinity::Downstream),
        Cursor::from_byte_index(layout, range.end, Affinity::Upstream),
    );
    #[expect(clippy::cast_possible_truncation, reason = "text geometry fits f32")]
    let boxes = selection
        .geometry(layout)
        .into_iter()
        .map(|(b, _)| {
            [
                b.x0 as f32,
                b.y0 as f32,
                (b.x1 - b.x0) as f32,
                (b.y1 - b.y0) as f32,
            ]
        })
        .collect();
    boxes
}

/// `span_background` (spec 07): rectangles behind the glyph boxes of each span with a
/// visible background, relative to the content box; neighbouring pieces with the same
/// color are one rectangle per line, so a translucent color does not overlap itself.
pub(super) fn backgrounds(layout: &Layout<Color>, text: &str, runs: &[Run]) -> Vec<Decoration> {
    let mut out = Vec::new();
    let mut emit = |range: Range<usize>, color: Color| {
        out.extend(boxes(layout, range).into_iter().map(|rect| Decoration {
            rect,
            color,
            above_text: false,
        }));
    };
    let mut pending: Option<(Range<usize>, Color)> = None;
    for run in runs {
        let (Some(color), Some(range)) = (
            run.style.background.filter(|c| c[3] > 0.0),
            clamp(text, &run.range),
        ) else {
            continue;
        };
        match &mut pending {
            Some((r, c)) if r.end == range.start && same(*c, color) => r.end = range.end,
            _ => {
                if let Some((r, c)) = pending.take() {
                    emit(r, c);
                }
                pending = Some((range, color));
            }
        }
    }
    if let Some((r, c)) = pending {
        emit(r, c);
    }
    out
}

/// The index of the link span (spec 12.4) whose glyph boxes contain `point`, relative to
/// the content box.
pub(super) fn link_at(
    layout: &Layout<Color>,
    text: &str,
    runs: &[Run],
    point: [f32; 2],
) -> Option<u32> {
    let (cluster, _) = Cluster::from_point(layout, point[0], point[1])?;
    let run = at(runs, cluster.text_range().start)?;
    let link = run.link?;
    // the nearest cluster is found for any point; the point must lie on the text
    let range = clamp(text, &run.range)?;
    let [x, y] = point;
    boxes(layout, range)
        .into_iter()
        .any(|[bx, by, w, h]| x >= bx && x < bx + w && y >= by && y < by + h)
        .then_some(link)
}

/// The boxes of the glyphs of link span `link` (spec 12.4), relative to the content box.
pub(super) fn link_boxes(
    layout: &Layout<Color>,
    text: &str,
    runs: &[Run],
    link: u32,
) -> Vec<[f32; 4]> {
    runs.iter()
        .filter(|r| r.link == Some(link))
        .filter_map(|r| clamp(text, &r.range))
        .flat_map(|range| boxes(layout, range))
        .collect()
}

/// The link spans (spec 12.4) of `runs` in text order, each once: the order of their focus
/// stops.
pub fn links(runs: &[Run]) -> Vec<u32> {
    let mut seen = BTreeSet::new();
    runs.iter()
        .filter_map(|r| r.link)
        .filter(|&l| seen.insert(l))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u32, end: u32, style: SpanStyle) -> Span {
        Span { start, end, style }
    }

    #[test]
    fn later_spans_win_per_property() {
        let red = SpanStyle {
            color: Some([1.0, 0.0, 0.0, 1.0]),
            weight: Some(700.0),
            ..SpanStyle::default()
        };
        let blue = SpanStyle {
            color: Some([0.0, 0.0, 1.0, 1.0]),
            link: true,
            ..SpanStyle::default()
        };
        // "äbcdef": the ä takes two bytes
        let runs = resolve("äbcdef", &[span(0, 4, red), span(2, 6, blue)]);
        let got: Vec<_> = runs
            .iter()
            .map(|r| (r.range.clone(), r.style.color, r.style.weight, r.link))
            .collect();
        assert_eq!(
            got,
            [
                (0..3, Some([1.0, 0.0, 0.0, 1.0]), Some(700.0), None),
                (3..5, Some([0.0, 0.0, 1.0, 1.0]), Some(700.0), Some(1)),
                (5..7, Some([0.0, 0.0, 1.0, 1.0]), None, Some(1)),
            ]
        );
    }

    #[test]
    fn links_are_listed_once_in_text_order() {
        let link = SpanStyle {
            link: true,
            ..SpanStyle::default()
        };
        let red = SpanStyle {
            color: Some([1.0, 0.0, 0.0, 1.0]),
            ..SpanStyle::default()
        };
        // span 0 links "ef", span 1 links "abcd" and is cut in two runs by the color of
        // span 2 over "bc"
        let runs = resolve(
            "abcdef",
            &[span(4, 6, link.clone()), span(0, 4, link), span(1, 3, red)],
        );
        assert_eq!(links(&runs), [1, 0]);
        assert!(links(&resolve("abc", &[span(0, 3, SpanStyle::default())])).is_empty());
    }

    #[test]
    fn empty_and_unstyled_spans_leave_no_runs() {
        let bold = SpanStyle {
            weight: Some(700.0),
            ..SpanStyle::default()
        };
        assert!(resolve("abc", &[span(1, 1, bold.clone())]).is_empty());
        assert!(resolve("abc", &[span(0, 3, SpanStyle::default())]).is_empty());
        // neighbours that set the same merge
        let runs = resolve("abcd", &[span(0, 2, bold.clone()), span(2, 4, bold)]);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].range, 0..4);
    }

    #[test]
    fn many_nested_spans_resolve_quickly() {
        let n = 20_000u32;
        let spans: Vec<Span> = (0..n)
            .map(|i| {
                span(
                    i,
                    2 * n - i,
                    SpanStyle {
                        size: Some(10.0),
                        ..SpanStyle::default()
                    },
                )
            })
            .collect();
        let text = "a".repeat(2 * n as usize);
        let runs = resolve(&text, &spans);
        assert_eq!(runs.len(), 1, "every piece sets the same size");
        assert_eq!(runs[0].range, 0..text.len());
    }

    #[test]
    fn ranges_are_cut_to_character_boundaries() {
        assert_eq!(clamp("äb", &(1..9)), Some(0..3));
        assert_eq!(clamp("äb", &(1..2)), Some(0..2));
        assert_eq!(clamp("ä", &(2..9)), None);
        assert_eq!(
            byte_offsets("äb", [0, 1, 2, 7].into_iter()),
            [(0, 0), (1, 2), (2, 3), (7, 3)]
        );
    }
}
