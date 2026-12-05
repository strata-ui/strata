//! Layout properties (spec 07, group Layout) to a Taffy style.

use std::cell::Cell;

use taffy as tf;
use tf::style_helpers::{line, span};

use super::Source;
use crate::parser::formats::{Track, track_kind, tracks};
use crate::schema::enums::{
    align_content, align_items, align_self, display, flex_direction, flex_wrap, grid_auto_flow,
    justify_content, layout_direction, overflow, position, scroll_axis, sticky, unit,
};
use crate::schema::{NodeType, prop};

/// A `length` value (spec 04.2), with `em` already turned into px.
#[derive(Clone, Copy)]
struct Len {
    value: f32,
    unit: u32,
}

impl Len {
    /// Sizes, padding and gaps are never negative (spec 11.1); NaN counts as 0 too. A negative
    /// value can come from the app or from an animation that overshoots.
    fn non_negative(self) -> Self {
        Self {
            value: if self.value > 0.0 { self.value } else { 0.0 },
            ..self
        }
    }

    fn dimension(self) -> tf::Dimension {
        match self.unit {
            unit::PX => tf::Dimension::length(self.value),
            unit::PERCENT => tf::Dimension::percent(self.value / 100.0),
            unit::MIN_CONTENT => tf::Dimension::min_content(),
            unit::MAX_CONTENT => tf::Dimension::max_content(),
            _ => tf::Dimension::auto(),
        }
    }

    fn or_auto(self) -> tf::LengthPercentageAuto {
        match self.unit {
            unit::PX => tf::LengthPercentageAuto::length(self.value),
            unit::PERCENT => tf::LengthPercentageAuto::percent(self.value / 100.0),
            _ => tf::LengthPercentageAuto::auto(),
        }
    }

    fn or_zero(self) -> tf::LengthPercentage {
        match self.unit {
            unit::PERCENT => tf::LengthPercentage::percent(self.value / 100.0),
            unit::PX => tf::LengthPercentage::length(self.value),
            _ => tf::LengthPercentage::length(0.0),
        }
    }
}

struct Reader<'a, S> {
    src: &'a S,
    id: u32,
    /// The font size, read at the first `em` length.
    em: Cell<Option<f32>>,
}

impl<'a, S: Source> Reader<'a, S> {
    fn new(src: &'a S, id: u32) -> Self {
        Self {
            src,
            id,
            em: Cell::new(None),
        }
    }

    /// The font size `em` lengths refer to (spec 04.2); inherited, so read once.
    fn em(&self) -> f32 {
        if let Some(em) = self.em.get() {
            return em;
        }
        let size = self.f(prop::FONT_SIZE);
        let em = if size.is_finite() { size } else { 0.0 };
        self.em.set(Some(em));
        em
    }

    fn u(&self, p: u16) -> u32 {
        self.src.fixed(self.id, p)[0]
    }

    fn f(&self, p: u16) -> f32 {
        f32::from_bits(self.u(p))
    }

    fn len(&self, p: u16) -> Len {
        let w = self.src.fixed(self.id, p);
        let value = f32::from_bits(w[0]);
        if w[1] == unit::EM {
            Len {
                value: value * self.em(),
                unit: unit::PX,
            }
        } else {
            Len { value, unit: w[1] }
        }
    }

    /// [`Self::len`] for sizes, padding and gaps, which are never negative.
    fn size(&self, p: u16) -> Len {
        self.len(p).non_negative()
    }

    /// One side of a grid track (spec 04.4 `TrackList`), with `em` turned into px; an `em`
    /// size that overflows f32 becomes `auto`.
    fn breadth(&self, (value, u): (f32, u32)) -> Len {
        if u == unit::EM {
            let px = value * self.em();
            Len {
                value: if px.is_finite() { px } else { 0.0 },
                unit: if px.is_finite() { unit::PX } else { unit::AUTO },
            }
        } else {
            Len { value, unit: u }
        }
    }

    /// The minimum of a track: a length, a percentage or a keyword; anything else is `auto`.
    fn track_min(&self, side: (f32, u32)) -> tf::MinTrackSizingFunction {
        let len = self.breadth(side);
        match len.unit {
            unit::PX => tf::MinTrackSizingFunction::length(len.value),
            unit::PERCENT => tf::MinTrackSizingFunction::percent(len.value / 100.0),
            unit::MIN_CONTENT => tf::MinTrackSizingFunction::min_content(),
            unit::MAX_CONTENT => tf::MinTrackSizingFunction::max_content(),
            _ => tf::MinTrackSizingFunction::auto(),
        }
    }

    /// The maximum of a track: [`Reader::track_min`] plus `fr`.
    fn track_max(&self, side: (f32, u32)) -> tf::MaxTrackSizingFunction {
        let len = self.breadth(side);
        match len.unit {
            unit::PX => tf::MaxTrackSizingFunction::length(len.value),
            unit::PERCENT => tf::MaxTrackSizingFunction::percent(len.value / 100.0),
            unit::MIN_CONTENT => tf::MaxTrackSizingFunction::min_content(),
            unit::MAX_CONTENT => tf::MaxTrackSizingFunction::max_content(),
            unit::FR => tf::MaxTrackSizingFunction::fr(len.value),
            _ => tf::MaxTrackSizingFunction::auto(),
        }
    }

    /// The sizing function of one entry; an automatic repetition gives its repeated track.
    fn track(&self, t: Track) -> tf::TrackSizingFunction {
        match t.kind {
            // CSS: a single `fr` track is `minmax(auto, fr)`
            track_kind::SINGLE if t.min.1 == unit::FR => tf::TrackSizingFunction {
                min: tf::MinTrackSizingFunction::auto(),
                max: self.track_max(t.min),
            },
            track_kind::SINGLE => tf::TrackSizingFunction {
                min: self.track_min(t.min),
                max: self.track_max(t.min),
            },
            track_kind::FIT_CONTENT => {
                let limit = self.breadth(t.max);
                tf::TrackSizingFunction {
                    min: tf::MinTrackSizingFunction::auto(),
                    max: if limit.unit == unit::PERCENT {
                        tf::MaxTrackSizingFunction::fit_content_percent(limit.value / 100.0)
                    } else {
                        tf::MaxTrackSizingFunction::fit_content_px(limit.value)
                    },
                }
            }
            _ => tf::TrackSizingFunction {
                min: self.track_min(t.min),
                max: self.track_max(t.max),
            },
        }
    }

    /// The entries of a `TrackList` property, at most [`MAX_GRID_LINE`] of them; a list that
    /// breaks the rules of spec 04.4 (data that did not pass `SET_DATA`) counts as empty.
    fn tracks(&self, p: u16) -> Vec<Track> {
        let mut list = tracks(&self.src.data(self.id, p));
        list.truncate(MAX_GRID_LINE.unsigned_abs() as usize);
        list
    }

    /// `grid_template_columns` or `grid_template_rows` (spec 11.2).
    fn template<T: tf::CheapCloneStr>(&self, p: u16) -> Vec<tf::GridTemplateComponent<T>> {
        self.tracks(p)
            .into_iter()
            .map(|t| match t.kind {
                track_kind::AUTO_FILL | track_kind::AUTO_FIT => {
                    tf::GridTemplateComponent::Repeat(tf::GridTemplateRepetition {
                        count: if t.kind == track_kind::AUTO_FILL {
                            tf::RepetitionCount::AutoFill
                        } else {
                            tf::RepetitionCount::AutoFit
                        },
                        tracks: vec![self.track(t)],
                        line_names: Vec::new(),
                    })
                }
                _ => tf::GridTemplateComponent::Single(self.track(t)),
            })
            .collect()
    }

    /// `grid_auto_columns` or `grid_auto_rows`; a repetition is not allowed there (the kernel
    /// rejects it) and is skipped.
    fn auto_tracks(&self, p: u16) -> Vec<tf::TrackSizingFunction> {
        self.tracks(p)
            .into_iter()
            .filter(|t| t.kind < track_kind::AUTO_FILL)
            .map(|t| self.track(t))
            .collect()
    }

    fn rect<T>(&self, props: [u16; 4], map: impl Fn(Len) -> T) -> tf::Rect<T> {
        let [top, right, bottom, left] = props.map(|p| map(self.len(p)));
        tf::Rect {
            left,
            right,
            top,
            bottom,
        }
    }
}

// `start` and `end` map to CSS flex-start and flex-end: the default `start` then behaves like
// the CSS initial value `normal` with reversed directions (docs/implementation-status.md).
// In grid layout flex-start equals start.
fn align(value: u32) -> tf::AlignItems {
    match value {
        align_items::START => tf::AlignItems::FLEX_START,
        align_items::END => tf::AlignItems::FLEX_END,
        align_items::CENTER => tf::AlignItems::CENTER,
        align_items::BASELINE => tf::AlignItems::BASELINE,
        _ => tf::AlignItems::STRETCH,
    }
}

fn align_self_of(value: u32) -> Option<tf::AlignSelf> {
    match value {
        align_self::STRETCH => Some(tf::AlignSelf::STRETCH),
        align_self::START => Some(tf::AlignSelf::FLEX_START),
        align_self::END => Some(tf::AlignSelf::FLEX_END),
        align_self::CENTER => Some(tf::AlignSelf::CENTER),
        align_self::BASELINE => Some(tf::AlignSelf::BASELINE),
        _ => None,
    }
}

fn justify(value: u32) -> tf::JustifyContent {
    match value {
        justify_content::END => tf::JustifyContent::FLEX_END,
        justify_content::CENTER => tf::JustifyContent::CENTER,
        justify_content::SPACE_BETWEEN => tf::JustifyContent::SPACE_BETWEEN,
        justify_content::SPACE_AROUND => tf::JustifyContent::SPACE_AROUND,
        justify_content::SPACE_EVENLY => tf::JustifyContent::SPACE_EVENLY,
        justify_content::STRETCH => tf::JustifyContent::STRETCH,
        _ => tf::JustifyContent::FLEX_START,
    }
}

fn align_lines(value: u32) -> tf::AlignContent {
    match value {
        align_content::START => tf::AlignContent::FLEX_START,
        align_content::END => tf::AlignContent::FLEX_END,
        align_content::CENTER => tf::AlignContent::CENTER,
        align_content::SPACE_BETWEEN => tf::AlignContent::SPACE_BETWEEN,
        align_content::SPACE_AROUND => tf::AlignContent::SPACE_AROUND,
        align_content::SPACE_EVENLY => tf::AlignContent::SPACE_EVENLY,
        _ => tf::AlignContent::STRETCH,
    }
}

/// Grid lines and spans beyond this are clamped, as are the entries of a track list; Taffy
/// creates one implicit track per line (rule N6: bounded work for any input).
const MAX_GRID_LINE: i32 = 1000;

/// spec 04.1 `gridline`: start line, end line, span; 0 = auto, a span wins over the end line.
fn placement(w: [u32; 4]) -> tf::Line<tf::GridPlacement> {
    let line_of = |word: u32| {
        let index = i32::from_ne_bytes(word.to_ne_bytes()).clamp(-MAX_GRID_LINE, MAX_GRID_LINE);
        match i16::try_from(index) {
            Ok(0) | Err(_) => tf::GridPlacement::Auto,
            Ok(index) => line(index),
        }
    };
    let end = if w[2] > 0 {
        span(u16::try_from(w[2].min(MAX_GRID_LINE.unsigned_abs())).unwrap_or(1))
    } else {
        line_of(w[1])
    };
    tf::Line {
        start: line_of(w[0]),
        end,
    }
}

/// The Taffy style of node `id`.
pub(super) fn of(src: &impl Source, id: u32) -> tf::Style {
    let r = Reader::new(src, id);
    let mut style = tf::Style {
        display: match r.u(prop::DISPLAY) {
            display::GRID => tf::Display::Grid,
            display::BLOCK => tf::Display::Block,
            display::NONE => tf::Display::None,
            _ => tf::Display::Flex,
        },
        // spec 11.1: border box only
        box_sizing: tf::BoxSizing::BorderBox,
        direction: if r.u(prop::LAYOUT_DIRECTION) == layout_direction::RTL {
            tf::Direction::Rtl
        } else {
            tf::Direction::Ltr
        },
        ..tf::Style::default()
    };
    position(&r, &mut style);
    box_model(&r, &mut style);
    flex_and_grid(&r, &mut style);
    overflow_of(&r, src.node_type(id), &mut style);
    style
}

/// Re-reads `props` of node `id` into `style`, the node's current style. False if one of them
/// needs the whole style read again ([`of`]); `style` is then partly patched.
pub(super) fn patch(src: &impl Source, id: u32, style: &mut tf::Style, props: &[u16]) -> bool {
    let r = Reader::new(src, id);
    let absolute = style.position == tf::Position::Absolute;
    for &p in props {
        match p {
            // spec 11.4: insets only act with position absolute
            prop::INSET_TOP | prop::INSET_RIGHT | prop::INSET_BOTTOM | prop::INSET_LEFT => {
                if absolute {
                    let v = r.len(p).or_auto();
                    match p {
                        prop::INSET_TOP => style.inset.top = v,
                        prop::INSET_RIGHT => style.inset.right = v,
                        prop::INSET_BOTTOM => style.inset.bottom = v,
                        _ => style.inset.left = v,
                    }
                }
            }
            prop::WIDTH => style.size.width = r.size(p).dimension(),
            prop::HEIGHT => style.size.height = r.size(p).dimension(),
            prop::MIN_WIDTH => style.min_size.width = r.size(p).or_auto(),
            prop::MIN_HEIGHT => style.min_size.height = r.size(p).or_auto(),
            prop::MAX_WIDTH => style.max_size.width = r.size(p).or_auto(),
            prop::MAX_HEIGHT => style.max_size.height = r.size(p).or_auto(),
            prop::MARGIN_TOP => style.margin.top = r.len(p).or_auto(),
            prop::MARGIN_RIGHT => style.margin.right = r.len(p).or_auto(),
            prop::MARGIN_BOTTOM => style.margin.bottom = r.len(p).or_auto(),
            prop::MARGIN_LEFT => style.margin.left = r.len(p).or_auto(),
            prop::PADDING_TOP => style.padding.top = r.size(p).or_zero(),
            prop::PADDING_RIGHT => style.padding.right = r.size(p).or_zero(),
            prop::PADDING_BOTTOM => style.padding.bottom = r.size(p).or_zero(),
            prop::PADDING_LEFT => style.padding.left = r.size(p).or_zero(),
            prop::GAP_COLUMN => style.gap.width = r.size(p).or_zero(),
            prop::GAP_ROW => style.gap.height = r.size(p).or_zero(),
            prop::FLEX_BASIS => style.flex_basis = r.size(p).dimension(),
            prop::FLEX_GROW => style.flex_grow = r.f(p).max(0.0),
            prop::FLEX_SHRINK => style.flex_shrink = r.f(p).max(0.0),
            _ => return false,
        }
    }
    true
}

/// spec 11.4: every node is the containing block of its absolute children, and `inset_*` only
/// act with position absolute.
fn position<S: Source>(r: &Reader<'_, S>, style: &mut tf::Style) {
    if r.u(prop::POSITION) == position::ABSOLUTE {
        style.position = tf::Position::Absolute;
        style.inset = r.rect(
            [
                prop::INSET_TOP,
                prop::INSET_RIGHT,
                prop::INSET_BOTTOM,
                prop::INSET_LEFT,
            ],
            Len::or_auto,
        );
    } else {
        style.position = tf::Position::Relative;
    }
}

fn box_model<S: Source>(r: &Reader<'_, S>, style: &mut tf::Style) {
    style.size = tf::Size {
        width: r.size(prop::WIDTH).dimension(),
        height: r.size(prop::HEIGHT).dimension(),
    };
    style.min_size = tf::Size {
        width: r.size(prop::MIN_WIDTH).or_auto(),
        height: r.size(prop::MIN_HEIGHT).or_auto(),
    };
    // `none` is auto in Taffy
    style.max_size = tf::Size {
        width: r.size(prop::MAX_WIDTH).or_auto(),
        height: r.size(prop::MAX_HEIGHT).or_auto(),
    };
    style.aspect_ratio = Some(r.f(prop::ASPECT_RATIO)).filter(|a| a.is_finite() && *a > 0.0);
    style.margin = r.rect(
        [
            prop::MARGIN_TOP,
            prop::MARGIN_RIGHT,
            prop::MARGIN_BOTTOM,
            prop::MARGIN_LEFT,
        ],
        Len::or_auto,
    );
    style.padding = r.rect(
        [
            prop::PADDING_TOP,
            prop::PADDING_RIGHT,
            prop::PADDING_BOTTOM,
            prop::PADDING_LEFT,
        ],
        |l| l.non_negative().or_zero(),
    );
    // `border_width` is a vec4 top, right, bottom, left in px
    let w = r.src.fixed(r.id, prop::BORDER_WIDTH).map(f32::from_bits);
    let px = |v: f32| tf::LengthPercentage::length(if v.is_finite() { v.max(0.0) } else { 0.0 });
    style.border = tf::Rect {
        top: px(w[0]),
        right: px(w[1]),
        bottom: px(w[2]),
        left: px(w[3]),
    };
}

fn flex_and_grid<S: Source>(r: &Reader<'_, S>, style: &mut tf::Style) {
    style.align_items = align(r.u(prop::ALIGN_ITEMS));
    style.align_self = align_self_of(r.u(prop::ALIGN_SELF));
    style.align_content = align_lines(r.u(prop::ALIGN_CONTENT));
    style.justify_content = justify(r.u(prop::JUSTIFY_CONTENT));
    style.gap = tf::Size {
        width: r.size(prop::GAP_COLUMN).or_zero(),
        height: r.size(prop::GAP_ROW).or_zero(),
    };
    style.flex_direction = match r.u(prop::FLEX_DIRECTION) {
        flex_direction::COLUMN => tf::FlexDirection::Column,
        flex_direction::ROW_REVERSE => tf::FlexDirection::RowReverse,
        flex_direction::COLUMN_REVERSE => tf::FlexDirection::ColumnReverse,
        _ => tf::FlexDirection::Row,
    };
    style.flex_wrap = match r.u(prop::FLEX_WRAP) {
        flex_wrap::WRAP => tf::FlexWrap::Wrap,
        flex_wrap::WRAP_REVERSE => tf::FlexWrap::WrapReverse,
        _ => tf::FlexWrap::NoWrap,
    };
    style.flex_basis = r.size(prop::FLEX_BASIS).dimension();
    style.flex_grow = r.f(prop::FLEX_GROW).max(0.0);
    style.flex_shrink = r.f(prop::FLEX_SHRINK).max(0.0);
    style.grid_auto_flow = match r.u(prop::GRID_AUTO_FLOW) {
        grid_auto_flow::COLUMN => tf::GridAutoFlow::Column,
        grid_auto_flow::ROW_DENSE => tf::GridAutoFlow::RowDense,
        grid_auto_flow::COLUMN_DENSE => tf::GridAutoFlow::ColumnDense,
        _ => tf::GridAutoFlow::Row,
    };
    style.grid_column = placement(r.src.fixed(r.id, prop::GRID_COLUMN));
    style.grid_row = placement(r.src.fixed(r.id, prop::GRID_ROW));
    // spec 11.2: tracks only matter to a grid container
    if style.display == tf::Display::Grid {
        style.grid_template_columns = r.template(prop::GRID_TEMPLATE_COLUMNS);
        style.grid_template_rows = r.template(prop::GRID_TEMPLATE_ROWS);
        style.grid_auto_columns = r.auto_tracks(prop::GRID_AUTO_COLUMNS);
        style.grid_auto_rows = r.auto_tracks(prop::GRID_AUTO_ROWS);
    }
}

/// The units of `min_width`, `min_height`, `max_width` and `max_height` of node `id` when one
/// of them is `min_content` or `max_content` (spec 04.2), which Taffy does not resolve there;
/// layout measures the node and sets lengths instead.
pub(super) fn keywords(src: &impl Source, id: u32) -> Option<[u32; 4]> {
    let units = [
        prop::MIN_WIDTH,
        prop::MIN_HEIGHT,
        prop::MAX_WIDTH,
        prop::MAX_HEIGHT,
    ]
    .map(|p| src.fixed(id, p)[1]);
    units
        .iter()
        .any(|u| matches!(*u, unit::MIN_CONTENT | unit::MAX_CONTENT))
        .then_some(units)
}

/// spec 11.5: the edge node `id` sticks to and its distance, `None` when it does not stick.
pub(super) fn sticky_of(src: &impl Source, id: u32) -> Option<(u32, f32)> {
    let edge = src.fixed(id, prop::STICKY)[0];
    let offset = f32::from_bits(src.fixed(id, prop::STICKY_OFFSET)[0]);
    (edge != sticky::NONE).then_some((edge, if offset.is_finite() { offset } else { 0.0 }))
}

fn overflow_of<S: Source>(r: &Reader<'_, S>, node_type: Option<NodeType>, style: &mut tf::Style) {
    if r.u(prop::OVERFLOW) == overflow::CLIP {
        style.overflow = tf::Point {
            x: tf::Overflow::Clip,
            y: tf::Overflow::Clip,
        };
    }
    // spec 11.3: a scroll node has automatic minimum size 0 on its scroll axis
    if node_type == Some(NodeType::Scroll) {
        let axis = r.u(prop::SCROLL_AXIS);
        let base = style.overflow;
        let pick = |scrolls: bool, other: tf::Overflow| {
            if scrolls { tf::Overflow::Scroll } else { other }
        };
        style.overflow = tf::Point {
            x: pick(axis != scroll_axis::VERTICAL, base.x),
            y: pick(axis != scroll_axis::HORIZONTAL, base.y),
        };
        style.scrollbar_width = 0.0;
        // spec 11.9: a vertical virtual list stacks its rows at full width, whatever its
        // own display and flex properties say
        if axis == scroll_axis::VERTICAL && r.u(prop::VIRTUAL_COUNT) > 0 {
            style.display = tf::Display::Block;
        }
    }
}
