//! Rich text in the kernel (spec 12.4, 04.4 `RichText`): the stored value read into spans
//! for the text engine, and the links under the pointer.
//!
//! `SET_DATA` stores the value self-contained (`formats::rich_text_self_contained`): its
//! `DataRef`s point into the value itself.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::Kernel;
use super::text_pass::{MAX_LETTER_SPACING, MAX_LINE_HEIGHT, families_of, font_features};
use crate::nodes::Slot;
use crate::parser::formats::{Cursor, MAX_SPANS};
use crate::parser::{DataRef, resolve};
use crate::schema::enums::{font_style, unit};
use crate::schema::{NodeId, NodeType, PropertyInfo, prop};
use crate::style::{Resolved, Value};
use crate::text::{
    Color, Run, Span, SpanFeatures, SpanLineHeight, SpanStyle, Style, link_spans, resolve_spans,
};

/// Largest `em` factor of a span's `line_height` (rule N6: bounded numbers).
const MAX_LINE_HEIGHT_EM: f32 = 1.0e3;

/// Longest `font_family` of a span as CSS text, in bytes; longer lists keep their first
/// names (rule N6: Parley parses the list once per piece of text it covers).
const MAX_SPAN_FAMILIES: usize = 1024;

/// The resolved spans per node (rule N6: a pointer move or query does not resolve them
/// again). An entry holds the value it was resolved from, so a replaced value, whose
/// allocation differs, is never taken for it.
#[derive(Debug, Default)]
pub(super) struct RichSpans(Mutex<HashMap<u32, CachedSpans>>);

/// Resolved spans of a node and the stored value they come from.
type CachedSpans = (Arc<[u8]>, Arc<[Run]>);

/// The shared values of span properties per `DataRef` of one `RichText` value: spans that
/// reference the same bytes share one copy (rule N6).
#[derive(Default)]
struct Shared {
    families: HashMap<(u32, u32), Arc<str>>,
    features: HashMap<(u32, u32), SpanFeatures>,
}

/// `families` cut to [`MAX_SPAN_FAMILIES`] after a whole name.
fn bounded_families(mut families: String) -> String {
    if families.len() > MAX_SPAN_FAMILIES {
        let mut end = MAX_SPAN_FAMILIES;
        while !families.is_char_boundary(end) {
            end -= 1;
        }
        let end = families[..end].rfind(", ").unwrap_or(0);
        families.truncate(end);
        if families.is_empty() {
            families.push_str("system-ui");
        }
    }
    families
}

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
fn apply(style: &mut SpanStyle, entry: &[u8], value: &[u8], shared: &mut Shared) {
    let mut c = Cursor::new(entry);
    let (Ok(head), Ok(w0), Ok(w1), Ok(w2), Ok(w3)) = (c.u32(), c.u32(), c.u32(), c.u32(), c.u32())
    else {
        return;
    };
    let words = [w0, w1, w2, w3];
    let (id, by_ref) = ((head & 0xFFFF) as u16, head >> 16 == 1);
    let data = || by_ref.then(|| data_in(value, w0, w1)).flatten();
    match id {
        prop::FONT_FAMILY => {
            style.families = data().map(|d| {
                let make = || Arc::from(bounded_families(families_of(d)));
                Arc::clone(shared.families.entry((w0, w1)).or_insert_with(make))
            });
        }
        prop::FONT_FEATURES => {
            style.features = data().map(|d| {
                let make = || Arc::from(font_features(d));
                Arc::clone(shared.features.entry((w0, w1)).or_insert_with(make))
            });
        }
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
    let mut shared = Shared::default();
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
            apply(&mut style, entry, value, &mut shared);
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
            style.spans = self.rich_spans(slot, value, &content);
        }
        Some((content, style))
    }

    /// The resolved spans of the `rich_text` `value` of `slot` over `content`, from the
    /// cache while the stored value is the same.
    fn rich_spans(&self, slot: Slot, value: &[u8], content: &str) -> Arc<[Run]> {
        let resolved = || Arc::from(resolve_spans(content, &spans_of(value)));
        let stored =
            PropertyInfo::get(prop::RICH_TEXT).and_then(|info| match self.effective(slot, info) {
                Resolved::Set(Value::Data(d)) => Some(Arc::clone(d)),
                _ => None,
            });
        let (Some(stored), Ok(mut cache)) = (stored, self.rich_spans.0.lock()) else {
            return resolved();
        };
        let node = self.nodes.id(slot).0;
        match cache.get(&node) {
            Some((from, spans)) if Arc::ptr_eq(from, &stored) => Arc::clone(spans),
            _ => {
                let spans = resolved();
                cache.insert(node, (stored, Arc::clone(&spans)));
                spans
            }
        }
    }

    /// Forgets the resolved spans of a destroyed node.
    pub(super) fn rich_spans_removed(&self, node: u32) {
        if let Ok(mut cache) = self.rich_spans.0.lock() {
            cache.remove(&node);
        }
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

    /// The link spans of a `text` node in text order (spec 12.4: its focus stops inside the
    /// node).
    pub(super) fn links_of(&self, node: u32) -> Vec<u32> {
        let Some(slot) = self.nodes.slot(NodeId(node)) else {
            return Vec::new();
        };
        if self.rich_value(slot).is_none() {
            return Vec::new();
        }
        self.text_content(slot)
            .map_or_else(Vec::new, |(_, style)| link_spans(&style.spans))
    }

    /// The text link span `span` of `node` covers (its accessible name, spec 18.2).
    pub(super) fn link_text(&self, node: u32, span: u32) -> String {
        let Some((content, style)) = self
            .nodes
            .slot(NodeId(node))
            .and_then(|slot| self.text_content(slot))
        else {
            return String::new();
        };
        style
            .spans
            .iter()
            .filter(|r| r.link == Some(span))
            .filter_map(|r| content.get(r.range.clone()))
            .collect()
    }

    /// The box around the glyphs of link span `span` of `node` in window coordinates, in
    /// `layout`; `None` when none of it is shown.
    pub(super) fn link_bounds(
        &self,
        layout: &crate::layout::Layout,
        node: u32,
        span: u32,
    ) -> Option<crate::layout::Rect> {
        let slot = self.nodes.slot(NodeId(node))?;
        let (content, style) = self.text_content(slot)?;
        let inner = layout.content(node)?;
        let engine = self.text.get()?;
        let boxes = engine
            .borrow_mut()
            .link_boxes(node, &content, &style, inner.width, span);
        let (mut x0, mut y0) = (f32::INFINITY, f32::INFINITY);
        let (mut x1, mut y1) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for [x, y, w, h] in boxes {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + w);
            y1 = y1.max(y + h);
        }
        (x0 <= x1 && y0 <= y1).then_some(crate::layout::Rect {
            x: inner.x + x0,
            y: inner.y + y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(ws: &[u32]) -> Vec<u8> {
        ws.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    /// Start, end and properties (id, kind, words) of a span.
    type TestSpan = (u32, u32, Vec<(u16, u32, [u32; 4])>);

    fn put(style: &mut SpanStyle, entry: &[u8], value: &[u8]) {
        apply(style, entry, value, &mut Shared::default());
    }

    /// A self-contained `RichText` value: `text`, then spans of (start, end, properties as
    /// id, kind, words), then `data` at the offset `data_at` returns.
    fn rich_value(text: &[u8], spans: &[TestSpan], data: &[u8]) -> Vec<u8> {
        let props: usize = spans.iter().map(|s| s.2.len()).sum();
        let head = 12 + 16 * spans.len() + 20 * props;
        let text_at = u32::try_from(head).unwrap();
        let len = |n: usize| u32::try_from(n).unwrap();
        let mut out = words(&[text_at, len(text.len()), len(spans.len())]);
        for (start, end, ps) in spans {
            out.extend(words(&[*start, *end, len(ps.len()), 0]));
            for (id, kind, w) in ps {
                out.extend(words(&[u32::from(*id) | (kind << 16)]));
                out.extend(words(w));
            }
        }
        out.extend(text);
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(data);
        out
    }

    #[test]
    fn spans_share_large_values_instead_of_copying_them() {
        // one span with a long family list over the text, and a span with an own color on
        // every code point inside it: every run shares the one bounded family list
        let n = 4_000usize;
        let text = vec![b'a'; n];
        let names: Vec<String> = (0..200).map(|i| format!("Family number {i:04}")).collect();
        let list = crate::parser::formats::encode_string_list(&names);
        let data_at = u32::try_from(12 + 16 * (n + 1) + 20 * (n + 1) + n).unwrap();
        let list_len = u32::try_from(list.len()).unwrap();
        let mut spans = vec![(
            0,
            u32::try_from(n).unwrap(),
            vec![(prop::FONT_FAMILY, 1, [data_at, list_len, 0, 0])],
        )];
        for i in 0..u32::try_from(n).unwrap() {
            let c = if i % 2 == 0 { 1f32 } else { 0.5 }.to_bits();
            spans.push((i, i + 1, vec![(prop::COLOR, 0, [c, 0, 0, c])]));
        }
        let value = rich_value(&text, &spans, &list);
        let runs = resolve_spans(std::str::from_utf8(&text).unwrap(), &spans_of(&value));
        assert_eq!(runs.len(), n);
        let first = runs[0].style.families.clone().unwrap();
        assert!(first.len() <= MAX_SPAN_FAMILIES);
        assert!(first.starts_with("\"Family number 0000\""));
        assert!(runs.iter().all(|r| {
            r.style
                .families
                .as_ref()
                .is_some_and(|f| Arc::ptr_eq(f, &first))
        }));
    }

    #[test]
    fn family_lists_are_cut_after_a_whole_name() {
        let long = (0..100)
            .map(|i| format!("\"F{i:03}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let cut = bounded_families(long);
        assert!(cut.len() <= MAX_SPAN_FAMILIES);
        assert!(cut.ends_with('"'));
        assert_eq!(bounded_families("x".repeat(2000)), "system-ui");
        assert_eq!(bounded_families("serif".into()), "serif");
    }

    #[test]
    fn span_properties_decode_and_clamp() {
        let entry = |id: u16, kind: u32, w: [u32; 4]| {
            let mut out = words(&[u32::from(id) | (kind << 16)]);
            out.extend(words(&w));
            out
        };
        let mut s = SpanStyle::default();
        put(
            &mut s,
            &entry(prop::FONT_SIZE, 0, [1.0e9f32.to_bits(), 0, 0, 0]),
            &[],
        );
        put(
            &mut s,
            &entry(prop::FONT_WEIGHT, 0, [f32::NAN.to_bits(), 0, 0, 0]),
            &[],
        );
        put(
            &mut s,
            &entry(
                prop::LINE_HEIGHT,
                0,
                [150f32.to_bits(), unit::PERCENT, 0, 0],
            ),
            &[],
        );
        put(
            &mut s,
            &entry(prop::COLOR, 0, [2f32.to_bits(), 0, 0, 1f32.to_bits()]),
            &[],
        );
        // a reference outside the value, and a fixed value where data belongs, set nothing
        put(&mut s, &entry(prop::SPAN_LINK, 1, [64, 4, 0, 0]), &[0; 8]);
        put(&mut s, &entry(prop::FONT_FAMILY, 0, [0; 4]), &[]);
        assert_eq!(s.size, Some(4096.0));
        assert_eq!(s.weight, None);
        assert_eq!(s.line_height, Some(SpanLineHeight::Em(1.5)));
        assert_eq!(s.color, Some([1.0, 0.0, 0.0, 1.0]));
        assert!(!s.link);
        assert_eq!(s.families, None);
        // a link target inside the value
        let value = words(&[0, 0, 0, 0, 0, 0, 0x6B6E_696C]);
        put(&mut s, &entry(prop::SPAN_LINK, 1, [24, 4, 0, 0]), &value);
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
        // the spans are resolved once per stored value
        let slot = k.nodes.slot(NodeId(2)).unwrap();
        let spans = |k: &Kernel| k.text_content(slot).unwrap().1.spans;
        assert!(Arc::ptr_eq(&spans(&k), &spans(&k)));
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

    /// Spec 12.4, 18.3: a link is a semantics node of its own that assistive technology
    /// triggers and focuses; a disabled text's links and spans that are no link take no
    /// action.
    #[test]
    fn assistive_technology_triggers_and_focuses_links() {
        use crate::a11y;
        use crate::parser::Batch;
        use crate::platform::{A11yRequest, PlatformEvent, WindowOp};
        use crate::schema::enums::{
            activate_source, event_mask, focus_reason, node_type as nt, role, window_action,
        };
        use crate::schema::{event_type, opcode};
        use crate::testing::{Buf, decode};
        let mut k = Kernel::new(
            crate::platform::headless().info(),
            crate::schema::enums::renderer::SOFTWARE,
        );
        let mut b = Buf::new(1);
        b.flags = crate::parser::flags::QUIET;
        b.create(1, nt::WINDOW)
            .create(2, nt::TEXT)
            .create(3, nt::TEXT)
            .append(1, 2)
            .append(1, 3);
        b.set(2, prop::EVENTS, 0, [event_mask::FOCUS, 0, 0, 0]);
        b.set(3, prop::DISABLED, 0, [1, 0, 0, 0]);
        // "HH HH" with span 0 over the second HH a link, on both texts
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
        for node in [2, 3] {
            b.rec(
                opcode::SET_DATA,
                prop::RICH_TEXT,
                node,
                0,
                0,
                [vo, vl, 0, 0],
            );
        }
        b.rec(opcode::WINDOW_ACTION, 0, 1, window_action::SHOW, 0, [0; 4]);
        k.apply(&Batch::new(&b.bytes()).unwrap());
        k.platform_event(PlatformEvent::FocusChanged(1, true));
        k.layout();
        let _ = k.scenes();
        let link = a11y::key(2, Some(0));
        let sent: Vec<WindowOp> = k
            .take_platform_ops()
            .into_iter()
            .filter(|op| matches!(op, WindowOp::Semantics(..)))
            .collect();
        let [WindowOp::Semantics(1, tree)] = sent.as_slice() else {
            panic!("{sent:?}");
        };
        let node = tree.nodes.iter().find(|n| n.key() == link).unwrap();
        assert_eq!((node.id, node.span, node.role), (2, Some(0), role::LINK));
        assert_eq!(node.name, "HH");
        let text = tree.nodes.iter().find(|n| n.key() == 2).unwrap();
        assert_eq!(text.children, [link]);
        let mut out = vec![0u8; 1 << 16];
        let _ = k.write_events(&mut out);
        for (key, request) in [
            (link, A11yRequest::Click),
            (link, A11yRequest::Focus),
            // span 1 does not exist, span 0 of the disabled text is out of reach
            (a11y::key(2, Some(1)), A11yRequest::Click),
            (a11y::key(3, Some(0)), A11yRequest::Click),
            (a11y::key(3, Some(0)), A11yRequest::Focus),
        ] {
            k.platform_event(PlatformEvent::A11yAction(1, key, request));
        }
        let w = k.write_events(&mut out).unwrap();
        let got: Vec<(u16, u32, u32, u32)> = decode(&out[..w.bytes])
            .1
            .iter()
            .map(|e| (e.ty, e.node, e.a, e.b))
            .collect();
        assert_eq!(
            got,
            [
                (event_type::ACTIVATE, 2, activate_source::A11Y, 0),
                (event_type::FOCUS, 2, focus_reason::PROGRAMMATIC, 0),
            ]
        );
        assert_eq!((k.focused_node(1), k.focused_link(1)), (Some(2), Some(0)));
        assert_eq!(k.semantics_of(1).focus, Some(link));
    }
}
