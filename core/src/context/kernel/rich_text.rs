//! Rich text in the kernel (spec 12.4, 04.4 `RichText`): the stored value read into spans
//! for the text engine, and the links under the pointer.
//!
//! `SET_DATA` stores the value self-contained (`formats::rich_text_self_contained`): its
//! `DataRef`s point into the value itself.

use std::borrow::Cow;

use super::Kernel;
use super::text_pass::{MAX_LETTER_SPACING, MAX_LINE_HEIGHT, families_of, font_features};
use crate::nodes::Slot;
use crate::parser::formats::{Cursor, MAX_SPANS};
use crate::parser::{DataRef, resolve};
use crate::schema::enums::{font_style, unit};
use crate::schema::{NodeId, NodeType, prop};
use crate::text::{Color, Span, SpanLineHeight, SpanStyle, Style, resolve_spans};

/// Largest `em` factor of a span's `line_height` (rule N6: bounded numbers).
const MAX_LINE_HEIGHT_EM: f32 = 1.0e3;

/// A finite f32 from a word.
fn finite(word: u32) -> Option<f32> {
    Some(f32::from_bits(word)).filter(|v| v.is_finite())
}

/// A color value: four f32 clamped to 0..1, NaN as 0.
fn color(w: [u32; 4]) -> Color {
    w.map(|w| finite(w).map_or(0.0, |v| v.clamp(0.0, 1.0)))
}

/// The bytes a `DataRef` in `value` points to.
fn data_in(value: &[u8], offset: u32, length: u32) -> Option<&[u8]> {
    resolve(value, DataRef { offset, length }).ok()
}

/// Adds one span property (20 bytes, spec 04.4) to `style`. Paragraph properties
/// (`text_align`, `text_wrap`, `hyphens`) and `selection_color` have no per-span effect.
fn apply(style: &mut SpanStyle, entry: &[u8], value: &[u8]) {
    let mut c = Cursor::new(entry);
    let (Ok(head), Ok(w0), Ok(w1), Ok(w2), Ok(w3)) = (c.u32(), c.u32(), c.u32(), c.u32(), c.u32())
    else {
        return;
    };
    let words = [w0, w1, w2, w3];
    let (id, by_ref) = ((head & 0xFFFF) as u16, head >> 16 == 1);
    let data = || by_ref.then(|| data_in(value, w0, w1)).flatten();
    match id {
        prop::FONT_FAMILY => style.families = data().map(families_of),
        prop::FONT_FEATURES => style.features = data().map(font_features),
        // spec 12.4: an empty target is no link
        prop::SPAN_LINK => style.link = data().is_some_and(|d| !d.is_empty()),
        _ if by_ref => {}
        prop::FONT_SIZE => style.size = finite(w0).map(|v| v.clamp(0.0, 4096.0)),
        prop::FONT_WEIGHT => style.weight = finite(w0).map(|v| v.clamp(1.0, 1000.0)),
        prop::FONT_STYLE => style.italic = Some(w0 != font_style::NORMAL),
        prop::FONT_STRETCH => style.stretch = finite(w0).map(|v| v.clamp(0.5, 2.0)),
        prop::LETTER_SPACING => {
            style.letter_spacing =
                finite(w0).map(|v| v.clamp(-MAX_LETTER_SPACING, MAX_LETTER_SPACING));
        }
        prop::LINE_HEIGHT => {
            let v = finite(w0).filter(|v| *v >= 0.0);
            style.line_height = match w1 {
                unit::AUTO => Some(SpanLineHeight::Auto),
                unit::PX => v.map(|v| SpanLineHeight::Px(v.min(MAX_LINE_HEIGHT))),
                unit::EM => v.map(|v| SpanLineHeight::Em(v.min(MAX_LINE_HEIGHT_EM))),
                unit::PERCENT => v.map(|v| SpanLineHeight::Em((v / 100.0).min(MAX_LINE_HEIGHT_EM))),
                _ => None,
            };
        }
        prop::COLOR => style.color = Some(color(words)),
        prop::TEXT_DECORATION => style.decoration = Some(w0),
        prop::SPAN_BACKGROUND => style.background = Some(color(words)),
        _ => {}
    }
}

/// The spans of a stored `RichText` value. A malformed value, which `SET_DATA` rejects,
/// yields the spans read before the fault.
fn spans_of(value: &[u8]) -> Vec<Span> {
    let mut c = Cursor::new(value);
    let mut out = Vec::new();
    let (Ok(_), Ok(count)) = (c.data_ref(), c.u32()) else {
        return out;
    };
    for _ in 0..count.min(MAX_SPANS) {
        let (Ok(start), Ok(end), Ok(props), Ok(_)) = (c.u32(), c.u32(), c.u32(), c.u32()) else {
            break;
        };
        let mut style = SpanStyle::default();
        // each property takes 20 bytes, so the loop ends with the value (N6)
        for _ in 0..props {
            let Ok(entry) = c.take(20) else {
                break;
            };
            apply(&mut style, entry, value);
        }
        out.push(Span { start, end, style });
    }
    out
}

impl Kernel {
    /// The stored `rich_text` of a `text` node when it is set and not empty.
    fn rich_value(&self, slot: Slot) -> Option<&[u8]> {
        if self.nodes.node_type(slot) != Some(NodeType::Text) {
            return None;
        }
        self.data(slot, prop::RICH_TEXT).filter(|v| !v.is_empty())
    }

    /// The UTF-8 text of the `rich_text` of a `text` node (spec 12.4: it takes precedence
    /// over `text`).
    pub(super) fn rich_text_of(&self, slot: Slot) -> Option<&[u8]> {
        let value = self.rich_value(slot)?;
        let mut c = Cursor::new(value);
        let r = c.data_ref().ok()?;
        resolve(value, r).ok()
    }

    /// The text of a `text` node and its style, with the spans of its `rich_text`.
    pub(super) fn text_content(&self, slot: Slot) -> Option<(Cow<'_, str>, Style)> {
        let content = self.text_of(slot)?;
        let mut style = self.text_style(slot);
        if let Some(value) = self.rich_value(slot) {
            style.spans = resolve_spans(&content, &spans_of(value));
        }
        Some((content, style))
    }

    /// The index of the link span (spec 12.4) of `node` under the window point `p`.
    pub(super) fn link_at(&self, node: u32, p: [f32; 2]) -> Option<u32> {
        let slot = self.nodes.slot(NodeId(node))?;
        self.rich_value(slot)?;
        let (content, style) = self.text_content(slot)?;
        let layout = self.layout.get().and_then(Option::as_ref)?;
        let (inner, rect) = (layout.content(node)?, layout.rect(node)?);
        let local = self.local(node, p);
        let point = [local[0] - (inner.x - rect.x), local[1] - (inner.y - rect.y)];
        let engine = self.text.get()?;
        engine
            .borrow_mut()
            .link_at(node, &content, &style, inner.width, point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(ws: &[u32]) -> Vec<u8> {
        ws.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn span_properties_decode_and_clamp() {
        let entry = |id: u16, kind: u32, w: [u32; 4]| {
            let mut out = words(&[u32::from(id) | (kind << 16)]);
            out.extend(words(&w));
            out
        };
        let mut s = SpanStyle::default();
        apply(
            &mut s,
            &entry(prop::FONT_SIZE, 0, [1.0e9f32.to_bits(), 0, 0, 0]),
            &[],
        );
        apply(
            &mut s,
            &entry(prop::FONT_WEIGHT, 0, [f32::NAN.to_bits(), 0, 0, 0]),
            &[],
        );
        apply(
            &mut s,
            &entry(
                prop::LINE_HEIGHT,
                0,
                [150f32.to_bits(), unit::PERCENT, 0, 0],
            ),
            &[],
        );
        apply(
            &mut s,
            &entry(prop::COLOR, 0, [2f32.to_bits(), 0, 0, 1f32.to_bits()]),
            &[],
        );
        // a reference outside the value, and a fixed value where data belongs, set nothing
        apply(&mut s, &entry(prop::SPAN_LINK, 1, [64, 4, 0, 0]), &[0; 8]);
        apply(&mut s, &entry(prop::FONT_FAMILY, 0, [0; 4]), &[]);
        assert_eq!(s.size, Some(4096.0));
        assert_eq!(s.weight, None);
        assert_eq!(s.line_height, Some(SpanLineHeight::Em(1.5)));
        assert_eq!(s.color, Some([1.0, 0.0, 0.0, 1.0]));
        assert!(!s.link);
        assert_eq!(s.families, None);
        // a link target inside the value
        let value = words(&[0, 0, 0, 0, 0, 0, 0x6B6E_696C]);
        apply(&mut s, &entry(prop::SPAN_LINK, 1, [24, 4, 0, 0]), &value);
        assert!(s.link);
    }

    #[test]
    fn spans_of_a_cut_value_stop_at_the_cut() {
        // two spans announced, one complete with a size, the second cut off
        let mut value = words(&[0, 0, 2, 0, 1, 1, 0]);
        value.extend(words(&[
            u32::from(prop::FONT_SIZE),
            20f32.to_bits(),
            0,
            0,
            0,
        ]));
        value.extend(words(&[1, 2]));
        let spans = spans_of(&value);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].style.size, Some(20.0));
        assert!(spans_of(&words(&[0, 0, u32::MAX])).is_empty());
    }

    #[test]
    fn a_link_shows_the_pointer_cursor() {
        use crate::parser::Batch;
        use crate::platform::{WindowOp, WindowRequest};
        use crate::schema::enums::{cursor, host_pointer_kind, node_type as nt, pointer_type};
        use crate::schema::opcode;
        use crate::testing::Buf;
        let mut k = Kernel::new(
            crate::platform::headless().info(),
            crate::schema::enums::renderer::SOFTWARE,
        );
        let mut b = Buf::new(1);
        b.create(1, nt::WINDOW).create(2, nt::TEXT).append(1, 2);
        b.set(
            1,
            prop::WINDOW_SIZE,
            0,
            [100f32.to_bits(), 100f32.to_bits(), 0, 0],
        );
        b.set(
            1,
            prop::ALIGN_ITEMS,
            0,
            [crate::schema::enums::align_items::START, 0, 0, 0],
        );
        b.set_f32(2, prop::FONT_SIZE, 20.0);
        // "HH HH" with the second HH (x 34.8 to 64.4) a link
        let [to, tl] = b.data(b"HH HH");
        let [lo, ll] = b.data(b"x");
        let mut value = words(&[to, tl, 1, 3, 5, 1, 0]);
        value.extend(words(&[
            u32::from(prop::SPAN_LINK) | (1 << 16),
            lo,
            ll,
            0,
            0,
        ]));
        let [vo, vl] = b.data(&value);
        b.rec(opcode::SET_DATA, prop::RICH_TEXT, 2, 0, 0, [vo, vl, 0, 0]);
        k.apply(&Batch::new(&b.bytes()).unwrap());
        k.layout();
        let _ = k.take_platform_ops();
        let mut moves = Buf::new(2);
        for x in [10.0f32, 50.0, 52.0, 90.0] {
            moves.rec(
                opcode::HOST_POINTER,
                0,
                1,
                host_pointer_kind::MOVE,
                pointer_type::MOUSE << 8,
                [x.to_bits(), 12f32.to_bits(), 0, 0],
            );
        }
        k.apply(&Batch::new(&moves.bytes()).unwrap());
        let cursors: Vec<u32> = k
            .take_platform_ops()
            .into_iter()
            .filter_map(|op| match op {
                WindowOp::Request(1, WindowRequest::SetCursor(c)) => Some(c),
                _ => None,
            })
            .collect();
        // over the first HH nothing changes; the link shows the pointer once; off the text
        // the default comes back
        assert_eq!(cursors, [cursor::POINTER, cursor::DEFAULT]);
    }
}
