use super::*;
use crate::schema::enums::{text_align, text_overflow};

fn style() -> Style {
    Style {
        families: "system-ui".into(),
        size: 20.0,
        weight: 400.0,
        italic: false,
        stretch: 1.0,
        features: Vec::new(),
        line_height: None,
        letter_spacing: 0.0,
        color: [0.0, 0.0, 0.0, 1.0],
        align: text_align::START,
        wrap: true,
        rtl: false,
        decoration: 0,
        overflow: 0,
        max_lines: 0,
        spans: Arc::default(),
    }
}

#[test]
fn measuring_is_deterministic_and_wraps() {
    let mut t = TextEngine::new(false);
    let one = t.measure(1, "Hello, Strata", &style(), None);
    assert_eq!(one.lines, 1);
    assert!(one.width > 50.0 && one.height > 20.0, "{one:?}");
    assert!(one.baseline > 0.0 && one.baseline < one.height);
    let again = TextEngine::new(false).measure(7, "Hello, Strata", &style(), None);
    assert_eq!(
        one, again,
        "the same text measures the same in every context"
    );
    let narrow = t.measure(1, "Hello, Strata", &style(), Some(one.width / 2.0));
    assert_eq!(narrow.lines, 2);
    let mut nowrap = style();
    nowrap.wrap = false;
    assert_eq!(t.measure(2, "Hello, Strata", &nowrap, Some(10.0)).lines, 1);
}

#[test]
fn min_content_is_the_longest_word() {
    let mut t = TextEngine::new(false);
    // Taffy asks for min-content with a width of 0
    let min = t.measure(1, "aa bbbbbbbb cc", &style(), Some(0.0)).width;
    let longest = t.measure(2, "bbbbbbbb", &style(), None).width;
    assert!((min - longest).abs() < 0.01, "{min} vs {longest}");
}

#[test]
fn a_width_a_rounding_error_short_does_not_wrap() {
    let mut t = TextEngine::new(false);
    let w = t.measure(1, "Hello world", &style(), None).width;
    let drawn = t.measure(1, "Hello world", &style(), Some(w - 1.0e-5));
    assert_eq!(drawn.lines, 1);
}

#[test]
fn color_changes_do_not_reshape() {
    let mut t = TextEngine::new(false);
    let runs = t.glyph_runs(1, "ab", &style(), 100.0);
    let mut red = style();
    red.color = [1.0, 0.0, 0.0, 1.0];
    let red_runs = t.glyph_runs(1, "ab", &red, 100.0);
    assert_eq!(
        red_runs[0].color.map(f32::to_bits),
        red.color.map(f32::to_bits)
    );
    assert_eq!(red_runs[0].glyphs, runs[0].glyphs);
}

#[test]
fn missing_faces_are_synthesized() {
    let mut t = TextEngine::new(false);
    let mut bold_italic = style();
    bold_italic.weight = 700.0;
    bold_italic.italic = true;
    let runs = t.glyph_runs(1, "ab", &bold_italic, 100.0);
    assert!(runs[0].embolden, "only a regular face is bundled");
    assert!(runs[0].skew.is_some());
}

#[test]
fn the_emergency_font_covers_latin_greek_and_cyrillic() {
    let mut t = TextEngine::new(false);
    for text in ["Grüße", "Ελληνικά", "Кириллица"] {
        let runs = t.glyph_runs(1, text, &style(), 1000.0);
        let glyphs: Vec<u32> = runs
            .iter()
            .flat_map(|r| r.glyphs.iter().map(|g| g.id))
            .collect();
        assert!(!glyphs.is_empty(), "{text}");
        assert!(
            !glyphs.contains(&0),
            "{text} has a missing glyph: {glyphs:?}"
        );
    }
}

#[test]
fn alignment_moves_the_glyphs() {
    let mut t = TextEngine::new(false);
    let start = t.glyph_runs(1, "ab", &style(), 200.0);
    let mut centered = style();
    centered.align = text_align::CENTER;
    let center = t.glyph_runs(2, "ab", &centered, 200.0);
    let x = |runs: &[GlyphRun]| runs[0].glyphs[0].x;
    assert!(x(&center) > x(&start) + 50.0);
}

#[test]
fn huge_text_is_cut_at_a_character_boundary() {
    let text = "é".repeat(MAX_TEXT);
    let cut = bounded(&text);
    assert!(cut.len() <= MAX_TEXT && cut.chars().all(|c| c == 'é'));
}

/// Glyph of U+2026 in the emergency font.
const ELLIPSIS_GLYPH: u32 = 526;

fn glyph_ids(runs: &[GlyphRun]) -> Vec<u32> {
    runs.iter()
        .flat_map(|r| r.glyphs.iter().map(|g| g.id))
        .collect()
}

#[test]
fn tabs_end_at_multiples_of_eight_spaces() {
    let mut t = TextEngine::new(false);
    let space = t.advance_of(" ", &style());
    let tab = 8.0 * space;
    let word = t.advance_of("abcdefghijklmnop", &style());
    let after_word = ((word / tab).floor() + 1.0) * tab;
    for (text, want) in [
        ("a\tb", tab),
        ("abcdefghijklmnop\tb", after_word),
        ("\t\tb", 2.0 * tab),
    ] {
        let runs = t.glyph_runs(1, text, &style(), 1000.0);
        let last = runs.last().and_then(|r| r.glyphs.last()).map(|g| g.x);
        assert!(
            last.is_some_and(|x| (x - want).abs() < 0.01),
            "{text:?}: b at {last:?}, want {want}"
        );
        assert!(
            !glyph_ids(&runs).contains(&0),
            "a tab draws no missing glyph"
        );
    }
    // the stop also counts for the measured width
    let m = t.measure(2, "a\t", &style(), None);
    assert!((m.width - 8.0 * space).abs() < 0.01, "{m:?}");
}

#[test]
fn max_lines_limits_lines_and_size() {
    let mut t = TextEngine::new(false);
    let text = "one two three four five six";
    let all = t.measure(1, text, &style(), Some(60.0));
    assert!(all.lines > 2, "{all:?}");
    let mut two = style();
    two.max_lines = 2;
    let cut = t.measure(1, text, &two, Some(60.0));
    assert_eq!(cut.lines, 2);
    let line = t.measure(2, "one", &style(), None).height;
    assert!((cut.height - 2.0 * line).abs() < 0.01, "{cut:?}");
    // clip shows no ellipsis
    assert!(!glyph_ids(&t.glyph_runs(1, text, &two, 60.0)).contains(&ELLIPSIS_GLYPH));
    // ellipsis ends the last visible line inside the width
    two.overflow = text_overflow::ELLIPSIS;
    let m = t.measure(1, text, &two, Some(60.0));
    assert_eq!(m.lines, 2);
    assert!(m.width <= 60.0, "{m:?}");
    let ids = glyph_ids(&t.glyph_runs(1, text, &two, 60.0));
    assert_eq!(ids.last(), Some(&ELLIPSIS_GLYPH), "{ids:?}");
    // hit tests on the shown text still answer code points of the node's text
    assert_eq!(t.hit_test(1, text, &two, 60.0, [0.0, 1.0]).0, 0);
}

#[test]
fn nowrap_ellipsis_cuts_the_line_to_the_width() {
    let mut t = TextEngine::new(false);
    let mut s = style();
    s.wrap = false;
    s.overflow = text_overflow::ELLIPSIS;
    let m = t.measure(1, "Hello wonderful world", &s, Some(70.0));
    assert_eq!(m.lines, 1);
    assert!(m.width <= 70.0 && m.width > 40.0, "{m:?}");
    let ids = glyph_ids(&t.glyph_runs(1, "Hello wonderful world", &s, 70.0));
    assert_eq!(ids.last(), Some(&ELLIPSIS_GLYPH), "{ids:?}");
    // text that fits is not cut
    let ids = glyph_ids(&t.glyph_runs(2, "Hi", &s, 70.0));
    assert!(!ids.contains(&ELLIPSIS_GLYPH));
    // right to left: the ellipsis ends the line on the left
    s.rtl = true;
    let runs = t.glyph_runs(3, "Hello wonderful world", &s, 70.0);
    let leftmost = runs
        .iter()
        .flat_map(|r| r.glyphs.iter())
        .min_by(|a, b| a.x.total_cmp(&b.x))
        .map(|g| g.id);
    assert_eq!(leftmost, Some(ELLIPSIS_GLYPH));
}

#[test]
fn the_ellipsis_keeps_the_node_style_under_a_span() {
    // a larger, red link span covers the cut: the ellipsis stays in the node style, in
    // which it was measured, and is not part of the link
    let mut t = TextEngine::new(false);
    let text = "Hello wonderful world";
    let mut s = style();
    s.wrap = false;
    s.overflow = text_overflow::ELLIPSIS;
    s.spans = Arc::from(vec![Run {
        range: 0..text.len(),
        style: SpanStyle {
            size: Some(30.0),
            color: Some([1.0, 0.0, 0.0, 1.0]),
            link: true,
            ..SpanStyle::default()
        },
        link: Some(0),
    }]);
    let runs = t.glyph_runs(1, text, &s, 100.0);
    let ellipsis = runs
        .iter()
        .find(|r| r.glyphs.iter().any(|g| g.id == ELLIPSIS_GLYPH))
        .expect("the text is cut");
    assert!((ellipsis.size - 20.0).abs() < 1e-3, "{}", ellipsis.size);
    assert!(rich::same(ellipsis.color, style().color));
    let end = runs
        .iter()
        .flat_map(|r| r.glyphs.iter().map(|g| g.x))
        .fold(0.0f32, f32::max);
    assert!(end < 100.0, "{end}");
    let x = ellipsis.glyphs[0].x + 2.0;
    assert_eq!(t.link_at(1, text, &s, 100.0, [x, 20.0]), None);
    assert_eq!(t.link_at(1, text, &s, 100.0, [5.0, 20.0]), Some(0));
}

#[test]
fn wrapping_ellipsis_without_max_lines_cuts_nothing() {
    // spec 12.3: ellipsis needs max_lines or nowrap; a long last word stays whole
    let mut t = TextEngine::new(false);
    let mut s = style();
    s.overflow = text_overflow::ELLIPSIS;
    let m = t.measure(1, "HH HHHHH", &s, Some(40.0));
    assert_eq!(m.lines, 2);
    assert!((m.width - 74.1).abs() < 0.01, "{m:?}");
    let ids = glyph_ids(&t.glyph_runs(1, "HH HHHHH", &s, 40.0));
    assert!(!ids.contains(&ELLIPSIS_GLYPH), "{ids:?}");
}

#[test]
fn decorations_skip_hanging_whitespace() {
    let mut t = TextEngine::new(false);
    let mut s = style();
    s.decoration = crate::schema::enums::text_decoration::UNDERLINE;
    for (align, rtl) in [
        (text_align::START, false),
        (text_align::END, false),
        (text_align::START, true),
    ] {
        s.align = align;
        s.rtl = rtl;
        let lines = t.decorations(1, "HH HH", &s, 40.0);
        let runs = t.glyph_runs(1, "HH HH", &s, 40.0);
        assert_eq!(lines.len(), 2, "{lines:?}");
        let first = lines[0].rect;
        assert!((first[2] - 29.64).abs() < 0.01, "{align} {rtl}: {first:?}");
        // the line covers the glyphs of its line and stays in the box
        let glyphs_x = runs[0].glyphs[0].x;
        assert!(
            (first[0] - glyphs_x).abs() < 0.01,
            "{align} {rtl}: {first:?}"
        );
        assert!(
            first[0] >= -0.01 && first[0] + first[2] <= 40.01,
            "{first:?}"
        );
    }
}

#[test]
fn font_features_change_the_shaping() {
    let mut t = TextEngine::new(false);
    let plain = t.measure(1, "1111", &style(), None).width;
    let mut proportional = style();
    proportional.features = vec![(*b"pnum", 1)];
    let narrow = t.measure(1, "1111", &proportional, None).width;
    assert!(narrow < plain - 1.0, "{narrow} vs {plain}");
    let ligature = glyph_ids(&t.glyph_runs(2, "fi", &style(), 100.0));
    let mut no_liga = style();
    no_liga.features = vec![(*b"liga", 0)];
    let apart = glyph_ids(&t.glyph_runs(2, "fi", &no_liga, 100.0));
    assert_eq!((ligature.len(), apart.len()), (1, 2));
}

#[test]
fn decorations_follow_the_font_metrics() {
    let mut t = TextEngine::new(false);
    let mut s = style();
    assert!(t.decorations(1, "HH", &s, 100.0).is_empty());
    s.decoration = crate::schema::enums::text_decoration::UNDERLINE
        | crate::schema::enums::text_decoration::LINE_THROUGH
        | crate::schema::enums::text_decoration::OVERLINE;
    let lines = t.decorations(1, "HH", &s, 100.0);
    assert_eq!(lines.len(), 3, "{lines:?}");
    let base = t.measure(1, "HH", &s, Some(100.0)).baseline;
    let [under, over, through] = [lines[0], lines[1], lines[2]];
    assert!(under.rect[1] > base && !under.above_text, "{under:?}");
    assert!(over.rect[1] < base - 10.0 && !over.above_text, "{over:?}");
    assert!(through.rect[1] < base && through.rect[1] > over.rect[1] && through.above_text);
    assert!(
        (under.rect[2] - 29.64).abs() < 0.01,
        "spans the run: {under:?}"
    );
    assert!(
        lines
            .iter()
            .all(|l| l.rect[3] >= 1.0 && l.color.map(f32::to_bits) == s.color.map(f32::to_bits))
    );
    // a decoration change does not reshape
    let runs = t.glyph_runs(1, "HH", &style(), 100.0);
    assert_eq!(runs, t.glyph_runs(1, "HH", &s, 100.0));
}

#[test]
fn stretch_reaches_font_matching() {
    let mut t = TextEngine::new(false);
    let mut condensed = style();
    condensed.stretch = 0.75;
    // the runs carry the width font matching was asked for
    let mut layout = t.shape("HH", &condensed, &[], &[]);
    layout.break_all_lines(None);
    let widths: Vec<_> = layout
        .lines()
        .flat_map(|l| l.runs().map(|r| r.font_attrs().width).collect::<Vec<_>>())
        .collect();
    assert!(!widths.is_empty());
    assert!(
        widths.iter().all(|w| *w == FontWidth::from_ratio(0.75)),
        "{widths:?}"
    );
    // only a normal-width face is bundled: the nearest width is used
    let normal = t.measure(1, "HH", &style(), None);
    assert_eq!(t.measure(2, "HH", &condensed, None), normal);
}
