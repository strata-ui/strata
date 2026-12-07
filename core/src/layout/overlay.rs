//! Placement of overlays inside their window (spec 16.5, steps 1 to 4).

use super::Rect;
use crate::schema::enums::placement;

/// What an overlay is placed against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    /// A node's border box from this pass (spec 16.5 step 1: `anchor`).
    Node(u32),
    /// A rectangle in window coordinates (`anchor_rect`, the pointer for `cursor`, or the
    /// window itself for dialogs).
    Rect(Rect),
}

/// An open overlay laid out as a layer of its window (spec 16.5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayRoot {
    /// The overlay node.
    pub root: u32,
    /// The owner window's scale factor.
    pub scale: f32,
    /// What it is placed against.
    pub anchor: Anchor,
    /// `Placement`.
    pub placement: u32,
    /// `placement_offset` as main and cross axis offsets (the property holds cross, main).
    pub offset: [f32; 2],
    /// `flip`: the opposite side when space is short, then shifted into the area.
    pub flip: bool,
    /// `match_anchor_width`.
    pub match_width: bool,
    /// The available area: the owner window's content area.
    pub area: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Bottom,
    Top,
    Left,
    Right,
}

#[derive(Clone, Copy)]
enum Align {
    Start,
    Center,
    End,
}

impl Side {
    fn opposite(self) -> Self {
        match self {
            Self::Bottom => Self::Top,
            Self::Top => Self::Bottom,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// The top left corner of an overlay of `size` placed at `anchor` (spec 16.5 steps 2 and 3).
pub fn place(
    anchor: Rect,
    size: [f32; 2],
    which: u32,
    offset: [f32; 2],
    flip: bool,
    area: Rect,
) -> [f32; 2] {
    let [w, h] = size;
    let clamp = |at: [f32; 2]| {
        [
            at[0].clamp(area.x, (area.x + area.width - w).max(area.x)),
            at[1].clamp(area.y, (area.y + area.height - h).max(area.y)),
        ]
    };
    let (side, align) = match which {
        placement::BOTTOM => (Side::Bottom, Align::Center),
        placement::BOTTOM_END => (Side::Bottom, Align::End),
        placement::TOP_START => (Side::Top, Align::Start),
        placement::TOP => (Side::Top, Align::Center),
        placement::TOP_END => (Side::Top, Align::End),
        placement::LEFT_START => (Side::Left, Align::Start),
        placement::LEFT => (Side::Left, Align::Center),
        placement::LEFT_END => (Side::Left, Align::End),
        placement::RIGHT_START => (Side::Right, Align::Start),
        placement::RIGHT => (Side::Right, Align::Center),
        placement::RIGHT_END => (Side::Right, Align::End),
        // centered has no axis to offset along
        placement::CENTER => {
            let at = [
                anchor.x + (anchor.width - w) / 2.0,
                anchor.y + (anchor.height - h) / 2.0,
            ];
            return if flip { clamp(at) } else { at };
        }
        // `bottom_start`; `cursor` places below the pointer, whose point is the anchor
        _ => (Side::Bottom, Align::Start),
    };
    let main = |s: Side| match s {
        Side::Bottom => anchor.y + anchor.height + offset[0],
        Side::Top => anchor.y - h - offset[0],
        Side::Right => anchor.x + anchor.width + offset[0],
        Side::Left => anchor.x - w - offset[0],
    };
    let fits = |s: Side, v: f32| match s {
        Side::Bottom => v + h <= area.y + area.height,
        Side::Top => v >= area.y,
        Side::Right => v + w <= area.x + area.width,
        Side::Left => v >= area.x,
    };
    let mut side = side;
    let mut along = main(side);
    if flip && !fits(side, along) {
        let other = side.opposite();
        let there = main(other);
        if fits(other, there) {
            side = other;
            along = there;
        }
    }
    let vertical = matches!(side, Side::Bottom | Side::Top);
    let (start, length, own) = if vertical {
        (anchor.x, anchor.width, w)
    } else {
        (anchor.y, anchor.height, h)
    };
    let cross = offset[1]
        + match align {
            Align::Start => start,
            Align::Center => start + (length - own) / 2.0,
            Align::End => start + length - own,
        };
    let at = if vertical {
        [cross, along]
    } else {
        [along, cross]
    };
    // step 3: shifted into the area; step 4 (shrinking) is the size limit of the layout
    if flip { clamp(at) } else { at }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 200.0,
        height: 100.0,
    };

    fn bits(p: [f32; 2]) -> [u32; 2] {
        p.map(f32::to_bits)
    }

    fn at(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn below_the_anchor_at_its_start() {
        let a = at(10.0, 10.0, 40.0, 20.0);
        assert_eq!(
            bits(place(
                a,
                [50.0, 30.0],
                placement::BOTTOM_START,
                [4.0, 0.0],
                true,
                AREA
            )),
            bits([10.0, 34.0])
        );
        assert_eq!(
            bits(place(
                a,
                [50.0, 30.0],
                placement::BOTTOM_END,
                [0.0, 0.0],
                false,
                AREA
            )),
            bits([0.0, 30.0])
        );
        assert_eq!(
            bits(place(
                a,
                [20.0, 10.0],
                placement::RIGHT,
                [2.0, 0.0],
                true,
                AREA
            )),
            bits([52.0, 15.0])
        );
    }

    #[test]
    fn flips_when_short_of_space_then_shifts_into_the_area() {
        // 60 px below the anchor's bottom at 80 do not fit into 100; above does
        let a = at(180.0, 60.0, 20.0, 20.0);
        assert_eq!(
            bits(place(
                a,
                [50.0, 40.0],
                placement::BOTTOM_START,
                [4.0, 0.0],
                true,
                AREA
            )),
            bits([150.0, 16.0])
        );
        // without flip it stays where it was asked to be
        assert_eq!(
            bits(place(
                a,
                [50.0, 40.0],
                placement::BOTTOM_START,
                [4.0, 0.0],
                false,
                AREA
            )),
            bits([180.0, 84.0])
        );
        // fits neither side: shifted into the area
        assert_eq!(
            bits(place(
                a,
                [50.0, 90.0],
                placement::BOTTOM_START,
                [4.0, 0.0],
                true,
                AREA
            )),
            bits([150.0, 10.0])
        );
    }

    #[test]
    fn centered_in_the_anchor() {
        assert_eq!(
            bits(place(
                AREA,
                [50.0, 30.0],
                placement::CENTER,
                [0.0, 0.0],
                true,
                AREA
            )),
            bits([75.0, 35.0])
        );
    }
}
