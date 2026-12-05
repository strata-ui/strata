//! Text editing of `input` nodes (spec 12.7) on Parley's plain editor: caret and selection
//! by grapheme, word, line and document, hit testing, and what an input draws. Positions
//! leave this module as code point indices (spec 06, `INPUT_SET_SELECTION`).

use parley::editing::{Cursor, Selection};
use parley::setting::{FontFeature, Tag};
use parley::{
    Affinity, FontFeatures, FontStyle, FontWeight, FontWidth, LineHeight, PlainEditor,
    PositionedLayoutItem, StyleProperty, TextWrapMode,
};

use super::{
    Color, Decoration, EMERGENCY_FAMILY, GlyphRun, Style, TextEngine, bounded, glyph_run, lines,
};

/// How the caret moves (spec 12.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// One grapheme back, in visual order.
    Left,
    /// One grapheme on.
    Right,
    /// To the previous word start.
    WordLeft,
    /// To the next word end.
    WordRight,
    /// To the start of the visual line.
    LineStart,
    /// To the end of the visual line.
    LineEnd,
    /// To the start of the text.
    TextStart,
    /// To the end of the text.
    TextEnd,
    /// One line up.
    Up,
    /// One line down.
    Down,
}

/// One editing operation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit<'a> {
    /// Inserts text at the caret, replacing the selection.
    Insert(&'a str),
    /// Deletes the selection or the grapheme before the caret.
    Backspace,
    /// Deletes the selection or the grapheme after the caret.
    Delete,
    /// Deletes the selection or back to the word start.
    BackspaceWord,
    /// Deletes the selection or on to the word end.
    DeleteWord,
    /// Deletes the selection or back to the start of the line.
    DeleteToLineStart,
    /// Deletes the selection or on to the end of the line.
    DeleteToLineEnd,
    /// Deletes the selection; nothing without one.
    DeleteSelection,
    /// Moves the caret; `true` extends the selection.
    Move(Motion, bool),
    /// Selects everything.
    SelectAll,
    /// Selects code points `anchor..focus` (clamped).
    Select(u32, u32),
    /// Puts the caret at a point of the content box.
    Place([f32; 2]),
    /// Extends the selection to a point.
    ExtendTo([f32; 2]),
    /// Selects the word at a point.
    WordAt([f32; 2]),
    /// Selects the line at a point.
    LineAt([f32; 2]),
    /// Shows IME preedit text at the caret (replacing the selection when it starts), with
    /// the IME's caret or selection inside it in code points; `None` hides the caret.
    Compose(&'a str, Option<(u32, u32)>),
    /// Removes the preedit text.
    ClearCompose,
}

/// What an input draws, relative to its content box (before its horizontal scroll).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditView {
    /// The text.
    pub runs: Vec<GlyphRun>,
    /// Decoration lines of the text (`text_decoration`).
    pub decorations: Vec<Decoration>,
    /// The caret: x, y, width, height.
    pub caret: Option<[f32; 4]>,
    /// Where the selection's moving end is, drawn or not; the input scrolls to keep it in
    /// view (spec 12.7).
    pub focus: Option<[f32; 4]>,
    /// The selection as rectangles.
    pub selection: Vec<[f32; 4]>,
    /// The IME preedit text as rectangles; it is drawn underlined.
    pub compose: Vec<[f32; 4]>,
    /// Width and height of the text.
    pub size: [f32; 2],
}

/// The editors of all inputs, saved for a `STRICT` batch (spec 03.2).
#[derive(Clone, Default)]
pub struct Editors(std::collections::HashMap<u32, Editor>);

impl std::fmt::Debug for Editors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Editors")
            .field("inputs", &self.0.len())
            .finish()
    }
}

/// The editor of one input.
#[derive(Clone)]
pub(super) struct Editor {
    inner: PlainEditor<Color>,
    style: Style,
    multiline: bool,
    width: Option<u32>,
}

/// Byte index of code point `cp` in `text` (clamped to the end).
fn byte_of(text: &str, cp: u32) -> usize {
    text.char_indices()
        .nth(cp as usize)
        .map_or(text.len(), |(i, _)| i)
}

/// Code point index of byte `byte` in `text`.
fn cp_of(text: &str, byte: usize) -> u32 {
    u32::try_from(text[..byte.min(text.len())].chars().count()).unwrap_or(u32::MAX)
}

fn styled(editor: &mut PlainEditor<Color>, style: &Style, multiline: bool) {
    let styles = editor.edit_styles();
    let families = format!("{}, \"{EMERGENCY_FAMILY}\"", style.families);
    styles.insert(StyleProperty::FontFamily(parley::FontFamily::Source(
        families.into(),
    )));
    styles.insert(StyleProperty::FontSize(style.size));
    styles.insert(StyleProperty::FontWeight(FontWeight::new(style.weight)));
    styles.insert(StyleProperty::FontStyle(if style.italic {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    }));
    styles.insert(StyleProperty::FontWidth(FontWidth::from_ratio(
        style.stretch,
    )));
    styles.insert(StyleProperty::FontFeatures(FontFeatures::List(
        style
            .features
            .iter()
            .map(|(tag, value)| FontFeature::new(Tag::new(tag), *value))
            .collect(),
    )));
    styles.insert(StyleProperty::LetterSpacing(style.letter_spacing));
    styles.insert(StyleProperty::LineHeight(match style.line_height {
        Some(px) => LineHeight::Absolute(px),
        None => LineHeight::NORMAL,
    }));
    styles.insert(StyleProperty::Brush(style.color));
    styles.insert(StyleProperty::TextWrapMode(if multiline {
        TextWrapMode::Wrap
    } else {
        TextWrapMode::NoWrap
    }));
    editor.set_base_direction(if style.rtl {
        parley::BaseDirection::Rtl
    } else {
        parley::BaseDirection::Ltr
    });
}

impl TextEngine {
    /// The editor of `node`, made or updated for this style, mode and width.
    fn editor(&mut self, node: u32, style: &Style, multiline: bool, width: f32) -> &mut Editor {
        let width = multiline
            .then_some(width.max(0.0))
            .filter(|w| w.is_finite());
        let editor = self.editors.entry(node).or_insert_with(|| {
            let mut editor = PlainEditor::new(style.size);
            // positions stay exact; the renderer rounds baselines (spec 11.7)
            editor.set_quantize(false);
            styled(&mut editor, style, multiline);
            Editor {
                inner: editor,
                style: style.clone(),
                multiline,
                width: None,
            }
        });
        if editor.style != *style || editor.multiline != multiline {
            styled(&mut editor.inner, style, multiline);
            editor.style = style.clone();
            editor.multiline = multiline;
        }
        let key = width.map(f32::to_bits);
        if editor.width != key {
            editor.inner.set_width(width);
            editor.width = key;
        }
        editor
    }

    /// The editors of all inputs, for a `STRICT` snapshot.
    pub fn editors_snapshot(&self) -> Editors {
        Editors(self.editors.clone())
    }

    /// Restores a `STRICT` snapshot.
    pub fn editors_restore(&mut self, saved: Editors) {
        self.editors = saved.0;
    }

    /// Whether an input shows IME preedit text.
    pub fn edit_composing(&self, node: u32) -> bool {
        self.editors
            .get(&node)
            .is_some_and(|e| e.inner.is_composing())
    }

    /// The selection of an input as `(anchor, focus)` in code points, without copying its text.
    pub fn edit_selection(&self, node: u32) -> Option<(u32, u32)> {
        let e = self.editors.get(&node)?;
        let text = e.inner.raw_text();
        let sel = e.inner.raw_selection();
        Some((
            cp_of(text, sel.anchor().index()),
            cp_of(text, sel.focus().index()),
        ))
    }

    /// The content of an input and its selection as `(anchor, focus)` in code points.
    /// Preedit text of an IME is no content: it is left out, and the selection sits where it
    /// starts.
    pub fn edit_content(&self, node: u32) -> Option<(String, (u32, u32))> {
        let e = self.editors.get(&node)?;
        let raw = e.inner.raw_text();
        if let Some(r) = e.inner.raw_compose() {
            let mut text = String::with_capacity(raw.len() - r.len());
            text.push_str(&raw[..r.start]);
            text.push_str(&raw[r.end..]);
            let at = cp_of(raw, r.start);
            return Some((text, (at, at)));
        }
        let text = raw.to_owned();
        let sel = e.inner.raw_selection();
        let anchor = cp_of(&text, sel.anchor().index());
        let focus = cp_of(&text, sel.focus().index());
        Some((text, (anchor, focus)))
    }

    /// Replaces the content of an input; the caret keeps its code point position, limited to
    /// the new length (spec 12.7, setting `value`).
    pub fn edit_set_text(
        &mut self,
        node: u32,
        style: &Style,
        multiline: bool,
        width: f32,
        text: &str,
    ) {
        let text = bounded(text);
        let caret = self.edit_content(node).map_or(0, |(_, (_, focus))| focus);
        let (fonts, layouts) = (&mut self.fonts, &mut self.layouts);
        let e = self.editors.entry(node).or_insert_with(|| Editor {
            inner: PlainEditor::new(style.size),
            style: style.clone(),
            multiline,
            width: None,
        });
        if e.inner.raw_text() == text {
            return;
        }
        e.inner.set_text(text);
        let byte = byte_of(text, caret);
        e.inner.driver(fonts, layouts).move_to_byte(byte);
        let _ = self.editor(node, style, multiline, width);
    }

    /// Applies one editing operation to an input.
    pub fn edit(&mut self, node: u32, style: &Style, multiline: bool, width: f32, op: Edit<'_>) {
        let _ = self.editor(node, style, multiline, width);
        let (fonts, layouts) = (&mut self.fonts, &mut self.layouts);
        let Some(e) = self.editors.get_mut(&node) else {
            return;
        };
        // byte positions are needed only to select
        let select = match op {
            Edit::Select(anchor, focus) => {
                let text = e.inner.raw_text();
                Some((byte_of(text, anchor), byte_of(text, focus)))
            }
            _ => None,
        };
        // the selection being replaced makes room too; so does a preedit being replaced
        let sel = e.inner.raw_selection().text_range();
        let used = e.inner.raw_text().len() - sel.len();
        let preedit = e
            .inner
            .raw_compose()
            .as_ref()
            .map_or(0, std::ops::Range::len);
        let used_composing = e.inner.raw_text().len() - preedit;
        let mut d = e.inner.driver(fonts, layouts);
        match op {
            Edit::Insert(s) => {
                let room = super::MAX_TEXT.saturating_sub(used);
                d.insert_or_replace_selection(bounded_to(s, room));
            }
            Edit::DeleteToLineStart => {
                if d.editor.raw_selection().is_collapsed() {
                    d.select_to_line_start();
                }
                d.delete_selection();
            }
            Edit::DeleteToLineEnd => {
                if d.editor.raw_selection().is_collapsed() {
                    d.select_to_line_end();
                }
                d.delete_selection();
            }
            Edit::DeleteSelection => d.delete_selection(),
            Edit::Backspace => d.backdelete(),
            Edit::Delete => d.delete(),
            Edit::BackspaceWord => d.backdelete_word(),
            Edit::DeleteWord => d.delete_word(),
            Edit::Move(m, extend) => match (m, extend) {
                (Motion::Left, false) => d.move_left(),
                (Motion::Left, true) => d.select_left(),
                (Motion::Right, false) => d.move_right(),
                (Motion::Right, true) => d.select_right(),
                (Motion::WordLeft, false) => d.move_word_left(),
                (Motion::WordLeft, true) => d.select_word_left(),
                (Motion::WordRight, false) => d.move_word_right(),
                (Motion::WordRight, true) => d.select_word_right(),
                (Motion::LineStart, false) => d.move_to_line_start(),
                (Motion::LineStart, true) => d.select_to_line_start(),
                (Motion::LineEnd, false) => d.move_to_line_end(),
                (Motion::LineEnd, true) => d.select_to_line_end(),
                (Motion::TextStart, false) => d.move_to_text_start(),
                (Motion::TextStart, true) => d.select_to_text_start(),
                (Motion::TextEnd, false) => d.move_to_text_end(),
                (Motion::TextEnd, true) => d.select_to_text_end(),
                (Motion::Up, false) => d.move_up(),
                (Motion::Up, true) => d.select_up(),
                (Motion::Down, false) => d.move_down(),
                (Motion::Down, true) => d.select_down(),
            },
            Edit::SelectAll => d.select_all(),
            Edit::Select(..) => {
                if let Some((a, f)) = select {
                    d.select_byte_range(a, f);
                }
            }
            Edit::Place([x, y]) => d.move_to_point(x, y),
            Edit::ExtendTo([x, y]) => d.extend_selection_to_point(x, y),
            Edit::WordAt([x, y]) => d.select_word_at_point(x, y),
            Edit::LineAt([x, y]) => d.select_line_at_point(x, y),
            Edit::Compose(text, cursor) => {
                let room = if preedit > 0 { used_composing } else { used };
                let text = bounded_to(text, super::MAX_TEXT.saturating_sub(room));
                // a full input has no room for preedit text either
                if text.is_empty() {
                    d.clear_compose();
                } else {
                    let cursor = cursor.map(|(a, b)| (byte_of(text, a), byte_of(text, b)));
                    d.set_compose(text, cursor);
                }
            }
            Edit::ClearCompose => d.clear_compose(),
        }
    }

    /// `text_hit_test` on an input (spec 09.3): code point and side at `point`, relative to
    /// the editor's text.
    pub fn edit_hit(
        &mut self,
        node: u32,
        style: &Style,
        multiline: bool,
        width: f32,
        point: [f32; 2],
    ) -> Option<(u32, u32)> {
        let _ = self.editor(node, style, multiline, width);
        let (fonts, layouts) = (&mut self.fonts, &mut self.layouts);
        let e = self.editors.get_mut(&node)?;
        e.inner.refresh_layout(fonts, layouts);
        let layout = e.inner.try_layout()?;
        Some(super::hit_of(layout, e.inner.raw_text(), point))
    }

    /// `text_caret_rect` on an input (spec 09.3): the caret before code point `index`,
    /// relative to the editor's text.
    pub fn edit_caret_rect(
        &mut self,
        node: u32,
        style: &Style,
        multiline: bool,
        width: f32,
        index: u32,
    ) -> Option<[f32; 4]> {
        let _ = self.editor(node, style, multiline, width);
        let (fonts, layouts) = (&mut self.fonts, &mut self.layouts);
        let e = self.editors.get_mut(&node)?;
        e.inner.refresh_layout(fonts, layouts);
        let layout = e.inner.try_layout()?;
        Some(super::caret_of(layout, e.inner.raw_text(), index))
    }

    /// What an input draws (spec 12.7): the text, the caret when `caret` and the selection.
    pub fn edit_view(
        &mut self,
        node: u32,
        style: &Style,
        multiline: bool,
        width: f32,
        caret: bool,
    ) -> EditView {
        let _ = self.editor(node, style, multiline, width);
        let (fonts, layouts) = (&mut self.fonts, &mut self.layouts);
        let Some(e) = self.editors.get_mut(&node) else {
            return EditView::default();
        };
        e.inner.refresh_layout(fonts, layouts);
        let rect = |b: parley::BoundingBox| {
            #[expect(clippy::cast_possible_truncation, reason = "text geometry fits f32")]
            [
                b.x0 as f32,
                b.y0 as f32,
                (b.x1 - b.x0) as f32,
                (b.y1 - b.y0) as f32,
            ]
        };
        let selection = e
            .inner
            .selection_geometry()
            .into_iter()
            .map(|(b, _)| rect(b))
            .collect();
        let focus = e.inner.cursor_geometry(1.0).map(rect);
        let caret = focus.filter(|_| caret && e.inner.raw_selection().is_collapsed());
        let compose_range = e.inner.raw_compose().clone();
        let Some(layout) = e.inner.try_layout() else {
            return EditView::default();
        };
        let compose = compose_range.map_or_else(Vec::new, |r| {
            Selection::new(
                Cursor::from_byte_index(layout, r.start, Affinity::Downstream),
                Cursor::from_byte_index(layout, r.end, Affinity::Upstream),
            )
            .geometry(layout)
            .into_iter()
            .map(|(b, _)| rect(b))
            .collect()
        });
        let mut runs = Vec::new();
        for line in layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                runs.push(glyph_run(&run, style.color));
            }
        }
        EditView {
            runs,
            decorations: lines::decorations(layout, style, usize::MAX),
            caret,
            focus,
            selection,
            compose,
            size: [layout.width(), layout.height()],
        }
    }
}

/// `s` cut to `room` bytes at a character boundary.
fn bounded_to(s: &str, room: usize) -> &str {
    if s.len() <= room {
        return s;
    }
    let mut end = room;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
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
            wrap: false,
            rtl: false,
            decoration: 0,
            overflow: 0,
            max_lines: 0,
            spans: std::sync::Arc::default(),
        }
    }

    #[test]
    fn editing_moves_and_reports_code_points() {
        let mut t = TextEngine::new(false);
        let s = style();
        t.edit_set_text(1, &s, false, 200.0, "héllo world");
        t.edit(1, &s, false, 200.0, Edit::Move(Motion::TextEnd, false));
        assert_eq!(t.edit_content(1).map(|c| c.1), Some((11, 11)));
        t.edit(1, &s, false, 200.0, Edit::Move(Motion::WordLeft, true));
        assert_eq!(t.edit_content(1).map(|c| c.1), Some((11, 6)));
        t.edit(1, &s, false, 200.0, Edit::Insert("there"));
        assert_eq!(
            t.edit_content(1),
            Some(("héllo there".to_owned(), (11, 11)))
        );
        t.edit(1, &s, false, 200.0, Edit::Select(1, 2));
        t.edit(1, &s, false, 200.0, Edit::Backspace);
        assert_eq!(
            t.edit_content(1).map(|c| c.0),
            Some("hllo there".to_owned())
        );
        t.edit(1, &s, false, 200.0, Edit::SelectAll);
        let view = t.edit_view(1, &s, false, 200.0, true);
        assert!(!view.runs.is_empty() && !view.selection.is_empty() && view.caret.is_none());
        // setting the text keeps the caret's code point position, limited to the length
        t.edit(1, &s, false, 200.0, Edit::Select(9, 9));
        t.edit_set_text(1, &s, false, 200.0, "abc");
        assert_eq!(t.edit_content(1).map(|c| c.1), Some((3, 3)));
    }

    #[test]
    fn the_view_carries_decorations() {
        let mut t = TextEngine::new(false);
        let mut s = style();
        t.edit_set_text(1, &s, false, 200.0, "HH");
        assert!(
            t.edit_view(1, &s, false, 200.0, false)
                .decorations
                .is_empty()
        );
        s.decoration = crate::schema::enums::text_decoration::UNDERLINE;
        let view = t.edit_view(1, &s, false, 200.0, false);
        assert_eq!(view.decorations.len(), 1, "{view:?}");
        assert!(!view.decorations[0].above_text && view.decorations[0].rect[2] > 20.0);
    }
}
