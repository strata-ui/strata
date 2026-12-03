use super::*;
use crate::schema::enums::text_align;

fn style() -> Style {
    Style {
        families: "system-ui".into(),
        size: 20.0,
        weight: 400.0,
        italic: false,
        line_height: None,
        letter_spacing: 0.0,
        color: [0.0, 0.0, 0.0, 1.0],
        align: text_align::START,
        wrap: true,
        rtl: false,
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
