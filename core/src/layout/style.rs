//! Layout properties (spec 07, group Layout) to a Taffy style.

use taffy as tf;
use tf::style_helpers::{line, span};

use super::Source;
use crate::schema::enums::{
    align_content, align_items, align_self, display, flex_direction, flex_wrap, grid_auto_flow,
    justify_content, layout_direction, overflow, position, scroll_axis, unit,
};
use crate::schema::{NodeType, prop};

/// A `length` value (spec 04.2), with `em` already turned into px.
#[derive(Clone, Copy)]
struct Len {
    value: f32,
    unit: u32,
}

impl Len {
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
    em: f32,
}

impl<S: Source> Reader<'_, S> {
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
                value: value * self.em,
                unit: unit::PX,
            }
        } else {
            Len { value, unit: w[1] }
        }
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

fn align(value: u32) -> tf::AlignItems {
    match value {
        align_items::START => tf::AlignItems::START,
        align_items::END => tf::AlignItems::END,
        align_items::CENTER => tf::AlignItems::CENTER,
        align_items::BASELINE => tf::AlignItems::BASELINE,
        _ => tf::AlignItems::STRETCH,
    }
}

fn align_self_of(value: u32) -> Option<tf::AlignSelf> {
    match value {
        align_self::STRETCH => Some(tf::AlignSelf::STRETCH),
        align_self::START => Some(tf::AlignSelf::START),
        align_self::END => Some(tf::AlignSelf::END),
        align_self::CENTER => Some(tf::AlignSelf::CENTER),
        align_self::BASELINE => Some(tf::AlignSelf::BASELINE),
        _ => None,
    }
}

fn justify(value: u32) -> tf::JustifyContent {
    match value {
        justify_content::END => tf::JustifyContent::END,
        justify_content::CENTER => tf::JustifyContent::CENTER,
        justify_content::SPACE_BETWEEN => tf::JustifyContent::SPACE_BETWEEN,
        justify_content::SPACE_AROUND => tf::JustifyContent::SPACE_AROUND,
        justify_content::SPACE_EVENLY => tf::JustifyContent::SPACE_EVENLY,
        justify_content::STRETCH => tf::JustifyContent::STRETCH,
        _ => tf::JustifyContent::START,
    }
}

fn align_lines(value: u32) -> tf::AlignContent {
    match value {
        align_content::START => tf::AlignContent::START,
        align_content::END => tf::AlignContent::END,
        align_content::CENTER => tf::AlignContent::CENTER,
        align_content::SPACE_BETWEEN => tf::AlignContent::SPACE_BETWEEN,
        align_content::SPACE_AROUND => tf::AlignContent::SPACE_AROUND,
        align_content::SPACE_EVENLY => tf::AlignContent::SPACE_EVENLY,
        _ => tf::AlignContent::STRETCH,
    }
}

/// spec 04.1 `gridline`: start line, end line, span; 0 = auto, a span wins over the end line.
fn placement(w: [u32; 4]) -> tf::Line<tf::GridPlacement> {
    let line_of = |word: u32| {
        let index = i16::try_from(i32::from_ne_bytes(word.to_ne_bytes())).unwrap_or(0);
        if index == 0 {
            tf::GridPlacement::Auto
        } else {
            line(index)
        }
    };
    let end = if w[2] > 0 {
        span(u16::try_from(w[2]).unwrap_or(u16::MAX))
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
    let font_size = f32::from_bits(src.fixed(id, prop::FONT_SIZE)[0]);
    let r = Reader {
        src,
        id,
        em: if font_size.is_finite() {
            font_size
        } else {
            0.0
        },
    };
    let node_type = src.node_type(id);
    let absolute = r.u(prop::POSITION) == position::ABSOLUTE;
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
        // spec 11.4: every node is the containing block of its absolute children, and inset_*
        // only act with position absolute
        position: if absolute {
            tf::Position::Absolute
        } else {
            tf::Position::Relative
        },
        inset: if absolute {
            r.rect(
                [
                    prop::INSET_TOP,
                    prop::INSET_RIGHT,
                    prop::INSET_BOTTOM,
                    prop::INSET_LEFT,
                ],
                Len::or_auto,
            )
        } else {
            tf::Rect {
                left: tf::LengthPercentageAuto::auto(),
                right: tf::LengthPercentageAuto::auto(),
                top: tf::LengthPercentageAuto::auto(),
                bottom: tf::LengthPercentageAuto::auto(),
            }
        },
        size: tf::Size {
            width: r.len(prop::WIDTH).dimension(),
            height: r.len(prop::HEIGHT).dimension(),
        },
        min_size: tf::Size {
            width: r.len(prop::MIN_WIDTH).or_auto(),
            height: r.len(prop::MIN_HEIGHT).or_auto(),
        },
        // `none` is auto in Taffy
        max_size: tf::Size {
            width: r.len(prop::MAX_WIDTH).or_auto(),
            height: r.len(prop::MAX_HEIGHT).or_auto(),
        },
        aspect_ratio: Some(r.f(prop::ASPECT_RATIO)).filter(|a| a.is_finite() && *a > 0.0),
        margin: r.rect(
            [
                prop::MARGIN_TOP,
                prop::MARGIN_RIGHT,
                prop::MARGIN_BOTTOM,
                prop::MARGIN_LEFT,
            ],
            Len::or_auto,
        ),
        padding: r.rect(
            [
                prop::PADDING_TOP,
                prop::PADDING_RIGHT,
                prop::PADDING_BOTTOM,
                prop::PADDING_LEFT,
            ],
            Len::or_zero,
        ),
        border: {
            // `border_width` is a vec4 top, right, bottom, left in px
            let w = src.fixed(id, prop::BORDER_WIDTH).map(f32::from_bits);
            let px =
                |v: f32| tf::LengthPercentage::length(if v.is_finite() { v.max(0.0) } else { 0.0 });
            tf::Rect {
                top: px(w[0]),
                right: px(w[1]),
                bottom: px(w[2]),
                left: px(w[3]),
            }
        },
        align_items: align(r.u(prop::ALIGN_ITEMS)),
        align_self: align_self_of(r.u(prop::ALIGN_SELF)),
        align_content: align_lines(r.u(prop::ALIGN_CONTENT)),
        justify_content: justify(r.u(prop::JUSTIFY_CONTENT)),
        gap: tf::Size {
            width: r.len(prop::GAP_COLUMN).or_zero(),
            height: r.len(prop::GAP_ROW).or_zero(),
        },
        flex_direction: match r.u(prop::FLEX_DIRECTION) {
            flex_direction::COLUMN => tf::FlexDirection::Column,
            flex_direction::ROW_REVERSE => tf::FlexDirection::RowReverse,
            flex_direction::COLUMN_REVERSE => tf::FlexDirection::ColumnReverse,
            _ => tf::FlexDirection::Row,
        },
        flex_wrap: match r.u(prop::FLEX_WRAP) {
            flex_wrap::WRAP => tf::FlexWrap::Wrap,
            flex_wrap::WRAP_REVERSE => tf::FlexWrap::WrapReverse,
            _ => tf::FlexWrap::NoWrap,
        },
        flex_basis: r.len(prop::FLEX_BASIS).dimension(),
        flex_grow: r.f(prop::FLEX_GROW).max(0.0),
        flex_shrink: r.f(prop::FLEX_SHRINK).max(0.0),
        grid_auto_flow: match r.u(prop::GRID_AUTO_FLOW) {
            grid_auto_flow::COLUMN => tf::GridAutoFlow::Column,
            grid_auto_flow::ROW_DENSE => tf::GridAutoFlow::RowDense,
            grid_auto_flow::COLUMN_DENSE => tf::GridAutoFlow::ColumnDense,
            _ => tf::GridAutoFlow::Row,
        },
        grid_column: placement(src.fixed(id, prop::GRID_COLUMN)),
        grid_row: placement(src.fixed(id, prop::GRID_ROW)),
        ..tf::Style::default()
    };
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
    }
    style
}
