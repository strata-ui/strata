//! Selection in static text (spec 12.5): the caret motions and point picks of an input
//! (spec 12.7) on the layout a `text` node is drawn with. Positions leave this module as code
//! point indices of the shown text.

use parley::editing::{Cursor, Selection};
use parley::layout::Affinity;

use super::{Motion, Style, TextEngine};

/// The selection of one text node. It keeps how it was made (by character, word or line),
/// so dragging after a double click extends by words.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextSelection(Selection);

/// How the selection of a text node changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    /// Collapses at a point of the content box.
    Place([f32; 2]),
    /// Moves the moving end to a point; the other end stays.
    ExtendTo([f32; 2]),
    /// Selects the word at a point.
    WordAt([f32; 2]),
    /// Selects the paragraph (between hard line breaks) at a point.
    ParagraphAt([f32; 2]),
    /// Moves the moving end by a caret motion; the other end stays.
    Extend(Motion),
    /// Selects nothing.
    Clear,
}

/// Code point index of byte `byte` in `text`; a byte inside a character counts as that
/// character's start.
fn cp_at(text: &str, byte: usize) -> u32 {
    let count = text
        .char_indices()
        .take_while(|(i, c)| *i + c.len_utf8() <= byte)
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

impl TextEngine {
    /// Applies `pick` to the selection `current` of `node`, whose `text` is laid out at
    /// `width`: the new selection and its anchor and focus in code points.
    pub fn text_select(
        &mut self,
        node: u32,
        text: &str,
        style: &Style,
        width: f32,
        current: TextSelection,
        pick: Pick,
    ) -> (TextSelection, (u32, u32)) {
        let (layout, shown) = self.layout(node, text, style, Some(width));
        // the text may have changed since the selection was made
        let current = current.0.refresh(layout);
        let next = match pick {
            Pick::Place([x, y]) => Selection::from_point(layout, x, y),
            Pick::ExtendTo([x, y]) => current.extend_to_point(layout, x, y),
            Pick::WordAt([x, y]) => Selection::word_from_point(layout, x, y),
            Pick::ParagraphAt([x, y]) => Selection::hard_line_from_point(layout, x, y),
            Pick::Extend(motion) => match motion {
                Motion::Left => current.previous_visual(layout, true),
                Motion::Right => current.next_visual(layout, true),
                Motion::WordLeft => current.previous_visual_word(layout, true),
                Motion::WordRight => current.next_visual_word(layout, true),
                Motion::LineStart => current.line_start(layout, true),
                Motion::LineEnd => current.line_end(layout, true),
                Motion::TextStart => {
                    current.extend(Cursor::from_byte_index(layout, 0, Affinity::Downstream))
                }
                Motion::TextEnd => current.extend(Cursor::from_byte_index(
                    layout,
                    usize::MAX,
                    Affinity::Downstream,
                )),
                Motion::Up => current.previous_line(layout, true),
                Motion::Down => current.next_line(layout, true),
            },
            Pick::Clear => Selection::default(),
        };
        let range = (
            cp_at(shown, next.anchor().index()),
            cp_at(shown, next.focus().index()),
        );
        (TextSelection(next), range)
    }

    /// The selection `selection` of `node`, whose `text` is laid out at `width`, as
    /// rectangles relative to the content box (x, y, width, height).
    pub fn text_selection_rects(
        &mut self,
        node: u32,
        text: &str,
        style: &Style,
        width: f32,
        selection: TextSelection,
    ) -> Vec<[f32; 4]> {
        let (layout, _) = self.layout(node, text, style, Some(width));
        let selection = selection.0.refresh(layout);
        if selection.is_collapsed() {
            return Vec::new();
        }
        selection
            .geometry(layout)
            .into_iter()
            .map(|(b, _)| {
                #[expect(clippy::cast_possible_truncation, reason = "text geometry fits f32")]
                let rect = [
                    b.x0 as f32,
                    b.y0 as f32,
                    (b.x1 - b.x0) as f32,
                    (b.y1 - b.y0) as f32,
                ];
                rect
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> Style {
        Style {
            families: "sans-serif".into(),
            size: 16.0,
            weight: 400.0,
            italic: false,
            stretch: 1.0,
            features: Vec::new(),
            line_height: None,
            letter_spacing: 0.0,
            color: [0.0, 0.0, 0.0, 1.0],
            align: 0,
            wrap: true,
            rtl: false,
            decoration: 0,
            overflow: 0,
            max_lines: 0,
        }
    }

    #[test]
    fn picks_select_words_paragraphs_and_extend() {
        let mut t = TextEngine::new(false);
        let s = style();
        let text = "hello world\nnext line";
        let none = TextSelection::default();
        let mut pick = |sel, p| t.text_select(1, text, &s, 500.0, sel, p);
        // a double click in "hello" selects the word
        let (word, range) = pick(none, Pick::WordAt([5.0, 5.0]));
        assert_eq!(range, (0, 5));
        // a triple click selects the paragraph up to its line break
        let (_, range) = pick(none, Pick::ParagraphAt([5.0, 5.0]));
        assert_eq!(range, (0, 11));
        // Shift+Right extends by a character, Shift+End to the line end
        let (sel, range) = pick(word, Pick::Extend(Motion::Right));
        assert_eq!(range, (0, 6));
        let (sel, range) = pick(sel, Pick::Extend(Motion::LineEnd));
        assert_eq!(range.0, 0);
        assert!(range.1 >= 11, "{range:?}");
        let (_, range) = pick(sel, Pick::Extend(Motion::TextEnd));
        assert_eq!(range, (0, 21));
        let (placed, range) = pick(word, Pick::Place([0.0, 5.0]));
        assert_eq!(range, (0, 0));
        assert!(
            t.text_selection_rects(1, text, &s, 500.0, placed)
                .is_empty()
        );
        assert!(!t.text_selection_rects(1, text, &s, 500.0, word).is_empty());
        let (_, range) = t.text_select(1, text, &s, 500.0, word, Pick::Clear);
        assert_eq!(range, (0, 0));
    }

    #[test]
    fn a_shorter_text_keeps_the_selection_inside() {
        let mut t = TextEngine::new(false);
        let s = style();
        let (all, _) = t.text_select(
            1,
            "héllo world",
            &s,
            500.0,
            TextSelection::default(),
            Pick::Extend(Motion::TextEnd),
        );
        let (_, range) = t.text_select(1, "hé", &s, 500.0, all, Pick::Extend(Motion::Left));
        assert_eq!(range, (0, 1));
        assert!(!t.text_selection_rects(1, "hé", &s, 500.0, all).is_empty());
        assert_eq!(cp_at("hé", 2), 1);
        assert_eq!(cp_at("hé", 3), 2);
    }
}
