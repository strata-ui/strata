//! Work on broken lines (spec 12.3, 07 `text_decoration`): tab stops, truncation with
//! `max_lines` and `text_overflow`, and decoration lines.

use parley::{AlignmentOptions, Layout, Line, PositionedLayoutItem};

use super::{Color, Decoration, Shown, Style, TAB_PASSES, TAB_SPACES, TextEngine, alignment, rich};
use crate::schema::enums::{text_decoration, text_overflow};

/// The ellipsis that ends a truncated line (spec 12.3).
pub(super) const ELLIPSIS: char = '\u{2026}';

impl TextEngine {
    /// Advance of `text` on one line in `style`, trailing spaces included.
    pub(super) fn advance_of(&mut self, text: &str, style: &Style) -> f32 {
        let mut layout = self.shape(text, style, &[], &[]);
        layout.break_all_lines(None);
        layout.lines().next().map_or(0.0, |l| l.metrics().advance)
    }

    /// Breaks the lines of `layout` (shaped from `text`, already bounded) at `width`, then
    /// places tab stops and truncates (spec 12.3). Returns what is shown instead of `layout`
    /// when either changed it.
    pub(super) fn finish(
        &mut self,
        layout: &mut Layout<Color>,
        text: &str,
        style: &Style,
        width: Option<f32>,
    ) -> Option<Shown> {
        let break_at = |layout: &mut Layout<Color>| {
            // the alignment is applied while the lines are broken
            layout.set_alignment(alignment(style.align), AlignmentOptions::default());
            layout.break_all_lines(width);
        };
        break_at(layout);
        let mut tabs = Vec::new();
        let mut tabbed: Option<Layout<Color>> = None;
        if text.contains('\t') {
            let stop = TAB_SPACES * self.advance_of(" ", style);
            // moved stops can move line breaks and with them later stops; a few passes settle
            for _ in 0..TAB_PASSES {
                if !(stop.is_finite() && stop > 0.0) {
                    break;
                }
                let next = tab_stops(tabbed.as_ref().unwrap_or(layout), text, stop, &tabs);
                // the space width is rebuilt from a sum of advances, so an exact compare
                // would miss the fixpoint by an ulp and always run every pass
                let settled = next.len() == tabs.len()
                    && next
                        .iter()
                        .zip(&tabs)
                        .all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 1e-3);
                if settled {
                    break;
                }
                tabs = next;
                let mut again = self.shape(text, style, &style.spans, &tabs);
                break_at(&mut again);
                tabbed = Some(again);
            }
        }
        let shown = truncated(
            tabbed.as_ref().unwrap_or(layout),
            text,
            style,
            width,
            || self.advance_of(&ELLIPSIS.to_string(), style),
        );
        match shown {
            Some(shown) => {
                tabs.retain(|t| t.0 < shown.len());
                // the ellipsis was measured in the node style and keeps it
                let runs = rich::clip(&style.spans, spans_end(text, &shown, style));
                let mut cut = self.shape(&shown, style, &runs, &tabs);
                break_at(&mut cut);
                Some((cut, Some(shown)))
            }
            None => tabbed.map(|l| (l, None)),
        }
    }
}

/// Byte end of the part of `shown`, the shown form of `text`, that rich text spans style:
/// the ellipsis of a truncated text keeps the node style (it was measured in it).
pub(super) fn spans_end(text: &str, shown: &str, style: &Style) -> usize {
    if style.overflow == text_overflow::ELLIPSIS && shown != text {
        shown.len().saturating_sub(ELLIPSIS.len_utf8())
    } else {
        shown.len()
    }
}

/// Clusters of a line in logical order: byte range start and end, and advance.
fn clusters(line: &Line<'_, Color>) -> Vec<(usize, usize, f32)> {
    let mut out: Vec<(usize, usize, f32)> = line
        .runs()
        .flat_map(|run| {
            run.clusters()
                .map(|c| (c.text_range().start, c.text_range().end, c.advance()))
                .collect::<Vec<_>>()
        })
        .collect();
    out.sort_by_key(|c| c.0);
    out
}

/// Extra space per tab (byte index, px) that moves the end of every tab to the next multiple
/// of `stop` from the start of its line (spec 12.3). `current` is the extra space `layout`
/// was shaped with; tabs are shaped as spaces.
///
/// The advances include the stretch of `text_align justify`, which also widens tabs, so
/// in justified text tabs do not end on the stops.
pub(super) fn tab_stops(
    layout: &Layout<Color>,
    text: &str,
    stop: f32,
    current: &[(usize, f32)],
) -> Vec<(usize, f32)> {
    let mut out = Vec::new();
    for line in layout.lines() {
        // the pen position along the line with the new tab widths
        let mut x = 0.0f32;
        for (start, _, advance) in clusters(&line) {
            if text.as_bytes().get(start) != Some(&b'\t') {
                x += advance;
                continue;
            }
            let old = current
                .binary_search_by_key(&start, |t| t.0)
                .map_or(0.0, |i| current[i].1);
            let space = advance - old;
            // a stop closer than half a space is skipped, as in CSS
            let mut end = ((x / stop).floor() + 1.0) * stop;
            if end - x < space / 2.0 {
                end += stop;
            }
            let extra = end - x - space;
            out.push((start, extra));
            x = end;
        }
    }
    out
}

/// The text a node shows (spec 12.3) when `max_lines` hides lines, or when with
/// `text_overflow ellipsis` its last visible line is wider than `width`: the visible lines,
/// with the last cut and ended by "…" for `ellipsis`. `None` when everything is shown.
/// `ellipsis_width` measures "…" in the style.
///
/// The cut keeps whole clusters in logical order, so the "…" lands at the logical end of the
/// line and the bidi algorithm puts it on the side the line ends (left in right-to-left text).
pub(super) fn truncated(
    layout: &Layout<Color>,
    text: &str,
    style: &Style,
    width: Option<f32>,
    ellipsis_width: impl FnOnce() -> f32,
) -> Option<String> {
    let count = layout.len();
    let limit = match usize::try_from(style.max_lines) {
        Ok(0) | Err(_) => count,
        Ok(max) => count.min(max),
    };
    let hidden = limit < count;
    let last = layout.get(limit.checked_sub(1)?)?;
    let range = last.text_range();
    let before = text.get(..range.start)?;
    if style.overflow != text_overflow::ELLIPSIS {
        return hidden.then(|| text.get(..range.end).unwrap_or(text).trim_end().to_owned());
    }
    let m = last.metrics();
    // a wrapping text is cut for its width only by `max_lines` (spec 12.3)
    let overflows = !style.wrap && width.is_some_and(|w| m.advance - m.hanging_advance > w);
    if !hidden && !overflows {
        return None;
    }
    let budget = width.map_or(f32::INFINITY, |w| w - ellipsis_width());
    let (mut used, mut cut) = (0.0f32, range.start);
    for (_, end, advance) in clusters(&last) {
        if used + advance > budget {
            break;
        }
        used += advance;
        cut = end;
    }
    let kept = text
        .get(range.start..cut.min(range.end))
        .unwrap_or_default();
    let mut shown = String::with_capacity(range.start + kept.len() + 3);
    shown.push_str(before);
    shown.push_str(kept.trim_end());
    shown.push(ELLIPSIS);
    Some(shown)
}

/// Decoration lines (spec 07 `text_decoration`) of every glyph run, relative to the content
/// box, in the text color. Position and thickness come from the font (`post` and `OS/2`
/// tables); the overline lies at the ascent with the underline thickness. Edges are rounded
/// to whole px and lines are at least 1 px thick, so they stay crisp. Rich text spans
/// (spec 04.4) set their own decoration and color per piece of a run before byte
/// `spans_end`.
pub(super) fn decorations(
    layout: &Layout<Color>,
    style: &Style,
    spans_end: usize,
) -> Vec<Decoration> {
    let mut out = Vec::new();
    for line in layout.lines() {
        // whitespace at the logical end of the line is not decorated (CSS); it hangs or,
        // in a run of the other direction, lies on either side of the glyphs
        let mut ends: Vec<(usize, bool)> = line
            .runs()
            .flat_map(|run| {
                run.clusters()
                    .map(|c| {
                        let blank = c.is_space_or_nbsp() || c.is_hard_line_break();
                        (c.text_range().start, blank)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        ends.sort_unstable_by_key(|c| c.0);
        let trim_from = ends
            .iter()
            .rev()
            .take_while(|c| c.1)
            .last()
            .map_or(usize::MAX, |c| c.0);
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            let metrics = run.run().font_metrics();
            let base = run.baseline();
            // pieces of the run with one decoration and color: x range, flags, color
            let mut pieces: Vec<([f32; 2], u32, Color)> = Vec::new();
            let mut pen = run.offset();
            for c in run.run().visual_clusters() {
                let (lo, hi) = (pen, pen + c.advance());
                pen = hi;
                if c.text_range().start >= trim_from {
                    continue;
                }
                let start = c.text_range().start;
                let span = (start < spans_end)
                    .then(|| rich::at(&style.spans, start))
                    .flatten()
                    .map(|r| &r.style);
                let flags = span.and_then(|s| s.decoration).unwrap_or(style.decoration);
                let color = span.and_then(|s| s.color).unwrap_or(style.color);
                match pieces.last_mut() {
                    Some((x, f, k))
                        if *f == flags && rich::same(*k, color) && rich::same([x[1]], [lo]) =>
                    {
                        x[1] = hi;
                    }
                    _ => pieces.push(([lo, hi], flags, color)),
                }
            }
            for ([lo, hi], flags, color) in pieces {
                if flags == 0 || lo >= hi {
                    continue;
                }
                let (x, w) = (lo, hi - lo);
                let mut push = |top: f32, size: f32, above_text: bool| {
                    out.push(Decoration {
                        rect: [x, top.round(), w, size.round().max(1.0)],
                        color,
                        above_text,
                    });
                };
                // font offsets point up from the baseline; layout y points down
                if flags & text_decoration::UNDERLINE != 0 {
                    push(
                        base - metrics.underline_offset,
                        metrics.underline_size,
                        false,
                    );
                }
                if flags & text_decoration::OVERLINE != 0 {
                    push(base - metrics.ascent, metrics.underline_size, false);
                }
                if flags & text_decoration::LINE_THROUGH != 0 {
                    push(
                        base - metrics.strikethrough_offset,
                        metrics.strikethrough_size,
                        true,
                    );
                }
            }
        }
    }
    out
}
