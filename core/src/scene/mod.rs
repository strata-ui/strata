//! Scene (spec 14.1, 14.2, 11.8): turns the laid-out node tree of one window into a flat list
//! of drawing operations in paint order. The renderers draw this list; they never look at
//! nodes or properties.

use std::sync::Arc;

use crate::layout::Rect;
use crate::parser::draw_list::{self, DrawOp};
use crate::resource::Image;
use crate::schema::enums::{border_style, image_rendering, object_fit};
use crate::schema::enums::{layout_direction, overflow, scroll_axis, scrollbar};
use crate::schema::prop;
use crate::text::GlyphRun;

/// What the scene reads from the node tree; implemented by the context.
pub trait Source {
    /// Children in tree order.
    fn children(&self, id: u32) -> Vec<u32>;
    /// Effective value of a fixed-size property.
    fn fixed(&self, id: u32, prop: u16) -> [u32; 4];
    /// Snapped border box in window coordinates; `None` when the node is not laid out.
    fn rect(&self, id: u32) -> Option<Rect>;
    /// Content box in window coordinates, unrounded.
    fn content(&self, id: u32) -> Option<Rect>;
    /// Glyph runs of a node with text of its own, laid out at `width`, relative to the
    /// content box; empty for other nodes.
    fn glyphs(&self, id: u32, width: f32) -> Vec<GlyphRun>;
    /// The ready image an `image` node shows, if any.
    fn image(&self, id: u32) -> Option<Image>;

    /// The image of resource `id` once it is ready, for image fills of `background`.
    fn resource_image(&self, _id: u32) -> Option<Image> {
        None
    }

    /// The bytes of a data property (`box_shadow`); empty when unset.
    fn bytes(&self, _id: u32, _prop: u16) -> Vec<u8> {
        Vec::new()
    }

    /// A `path` node's `path_data` and `stroke_dash` bytes.
    fn path(&self, _id: u32) -> Option<(Arc<str>, Vec<u8>)> {
        None
    }
    /// Whether a node may have a transform; false lets the scene skip reading the five
    /// Transform properties.
    fn may_transform(&self, id: u32) -> bool {
        let _ = id;
        true
    }
    /// What an `input` node draws at content width `width`; `None` for other nodes.
    fn input(&self, id: u32, width: f32) -> Option<InputDraw> {
        let _ = (id, width);
        None
    }
    /// Debug outlines of a node (`DEBUG_SET` bits 0 and 4, spec 06): color and width each,
    /// drawn after its children within its transform and its parent's clip. `depth` counts
    /// from the scene's root.
    fn debug_outlines(&self, id: u32, depth: usize) -> Vec<(Color, f32)> {
        let _ = (id, depth);
        Vec::new()
    }
    /// How far a `scroll` node's content is pulled past its edge (overscroll bounce), in
    /// position px; zero for other nodes.
    fn stretch(&self, id: u32) -> [f32; 2] {
        let _ = id;
        [0.0; 2]
    }
    /// A `scroll` node's position and maximum; `None` for other nodes.
    fn scroll(&self, id: u32) -> Option<([f32; 2], [f32; 2])> {
        let _ = id;
        None
    }
    /// Whether a node is a `canvas` (spec 05.1).
    fn is_canvas(&self, id: u32) -> bool {
        let _ = id;
        false
    }
    /// One line of text of a canvas's `TEXT` command (spec 14.7): glyph runs with the start
    /// at x = 0 and the baseline at y = 0.
    fn text_line(&self, id: u32, line: &TextLine<'_>) -> Vec<GlyphRun> {
        let _ = (id, line);
        Vec::new()
    }
}

/// What a canvas's `TEXT` command shapes (spec 14.7).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextLine<'a> {
    /// The text.
    pub text: &'a str,
    /// Size in px.
    pub size: f32,
    /// Weight 1..1000.
    pub weight: u32,
    /// Font families, first choice first.
    pub families: &'a [String],
    /// The color.
    pub color: Color,
}

/// Scrollbar thumbs: thickness, distance from the edge and color (spec 11, `scrollbar`).
const BAR: f32 = 4.0;
/// Distance of a scrollbar from the edge of its scroll node.
pub const BAR_INSET: f32 = 2.0;
const BAR_MIN: f32 = 16.0;
const BAR_COLOR: Color = [0.5, 0.5, 0.5, 0.6];
/// Extra width of the band in which a press grabs a scrollbar.
const BAR_GRAB: f32 = 4.0;

/// A scrollbar of a scroll node in window coordinates: its axis, its track and its thumb.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    /// 0 horizontal, 1 vertical.
    pub axis: usize,
    /// The band the bar lies in, across the whole track; presses there belong to the bar.
    pub track: Rect,
    /// The thumb.
    pub thumb: Rect,
    /// How many px of scrolling one px of thumb movement is.
    pub ratio: f32,
}

/// The scrollbars of a scroll node inside its border; `pos` counts from the visual start (the
/// left also with right to left).
pub fn thumbs(
    rect: Rect,
    widths: [f32; 4],
    pos: [f32; 2],
    max: [f32; 2],
    axes: [bool; 2],
) -> Vec<Thumb> {
    let [top, right, bottom, left] = widths;
    let inner = Rect {
        x: rect.x + left,
        y: rect.y + top,
        width: (rect.width - left - right).max(0.0),
        height: (rect.height - top - bottom).max(0.0),
    };
    let mut out = Vec::new();
    // with two thumbs each leaves the corner to the other
    let both = (0..2).all(|i| axes[i] && max[i] > 0.0);
    let corner = if both { BAR + BAR_INSET } else { 0.0 };
    // the band a press grabs the bar in is wider than the bar
    let band = BAR + 2.0 * BAR_INSET + BAR_GRAB;
    for axis in 0..2 {
        if !axes[axis] || max[axis] <= 0.0 {
            continue;
        }
        let (view, cross_start, cross_len, start) = if axis == 1 {
            (inner.height, inner.x, inner.width, inner.y)
        } else {
            (inner.width, inner.y, inner.height, inner.x)
        };
        let track = view - 2.0 * BAR_INSET - corner;
        if track <= 0.0 || cross_len < BAR + BAR_INSET {
            continue;
        }
        let thumb = (track * view / (view + max[axis])).clamp(BAR_MIN.min(track), track);
        let at = start + BAR_INSET + (track - thumb) * (pos[axis] / max[axis]).clamp(0.0, 1.0);
        let across = cross_start + cross_len - BAR - BAR_INSET;
        let band_at = (cross_start + cross_len - band).max(cross_start);
        let (thumb_rect, track_rect) = if axis == 1 {
            (
                Rect {
                    x: across,
                    y: at,
                    width: BAR,
                    height: thumb,
                },
                Rect {
                    x: band_at,
                    y: start,
                    width: cross_start + cross_len - band_at,
                    height: view - corner,
                },
            )
        } else {
            (
                Rect {
                    x: at,
                    y: across,
                    width: thumb,
                    height: BAR,
                },
                Rect {
                    x: start,
                    y: band_at,
                    width: view - corner,
                    height: cross_start + cross_len - band_at,
                },
            )
        };
        let free = track - thumb;
        out.push(Thumb {
            axis,
            track: track_rect,
            thumb: thumb_rect,
            ratio: if free > 0.0 { max[axis] / free } else { 0.0 },
        });
    }
    out
}

/// The scrollbar thumbs of a scroll node inside its border.
fn scrollbars(
    rect: Rect,
    widths: [f32; 4],
    pos: [f32; 2],
    max: [f32; 2],
    axes: [bool; 2],
) -> Vec<Item> {
    thumbs(rect, widths, pos, max, axes)
        .into_iter()
        .map(|t| {
            Item::Fill(
                Shape {
                    rect: t.thumb,
                    radii: [[BAR / 2.0; 2]; 4],
                },
                BAR_COLOR,
            )
        })
        .collect()
}

/// A straight-alpha sRGB color (spec 04.3).
pub type Color = [f32; 4];

/// A 2D affine transform `[a, b, c, d, e, f]`: `x' = a x + c y + e`, `y' = b x + d y + f`.
pub type Affine = [f64; 6];

/// The transform that changes nothing.
pub const IDENTITY: Affine = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m` after `n`: applying the result equals applying `n`, then `m`.
pub fn mul(m: Affine, n: Affine) -> Affine {
    [
        m[0] * n[0] + m[2] * n[1],
        m[1] * n[0] + m[3] * n[1],
        m[0] * n[2] + m[2] * n[3],
        m[1] * n[2] + m[3] * n[3],
        m[0] * n[4] + m[2] * n[5] + m[4],
        m[1] * n[4] + m[3] * n[5] + m[5],
    ]
}

/// The inverse, `None` for a transform that collapses the plane (scale 0, skew 90 degrees).
pub fn invert(m: Affine) -> Option<Affine> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let inv = [
        m[3] / det,
        -m[1] / det,
        -m[2] / det,
        m[0] / det,
        (m[2] * m[5] - m[3] * m[4]) / det,
        (m[1] * m[4] - m[0] * m[5]) / det,
    ];
    inv.iter().all(|v| v.is_finite()).then_some(inv)
}

/// Applies `m` to a point.
pub fn apply(m: Affine, p: [f32; 2]) -> [f32; 2] {
    let (x, y) = (f64::from(p[0]), f64::from(p[1]));
    #[expect(
        clippy::cast_possible_truncation,
        reason = "positions are logical px, well inside f32"
    )]
    [
        (m[0] * x + m[2] * y + m[4]) as f32,
        (m[1] * x + m[3] * y + m[5]) as f32,
    ]
}

/// Sine and cosine of an angle in degrees, the same bits on every platform: the angle is
/// reduced to a quadrant exactly, the rest goes through fixed polynomials (no `libm`), so the
/// bit-exact renderer stays bit-exact with rotations (spec 14.8).
fn sin_cos_deg(deg: f64) -> (f64, f64) {
    let d = deg % 360.0;
    let d = if d < 0.0 { d + 360.0 } else { d };
    let quadrant = (d / 90.0).round();
    let x = (d - quadrant * 90.0) * (std::f64::consts::PI / 180.0);
    let x2 = x * x;
    let s = x
        * (1.0
            - x2 / 6.0
                * (1.0
                    - x2 / 20.0
                        * (1.0
                            - x2 / 42.0
                                * (1.0
                                    - x2 / 72.0
                                        * (1.0
                                            - x2 / 110.0
                                                * (1.0 - x2 / 156.0 * (1.0 - x2 / 210.0)))))));
    let c = 1.0
        - x2 / 2.0
            * (1.0
                - x2 / 12.0
                    * (1.0
                        - x2 / 30.0
                            * (1.0
                                - x2 / 56.0
                                    * (1.0
                                        - x2 / 90.0 * (1.0 - x2 / 132.0 * (1.0 - x2 / 182.0))))));
    // sin(a + 90) = cos(a), cos(a + 90) = -sin(a)
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the angle is reduced to 0..360, so the quadrant is 0 to 4"
    )]
    let quadrant = quadrant as u8;
    match quadrant % 4 {
        1 => (c, -s),
        2 => (-s, -c),
        3 => (-c, s),
        _ => (s, c),
    }
}

/// The transform of a node from `translate`, `rotate`, `scale` and `skew` around
/// `transform_origin` (spec 07, group Transform), in window coordinates; `None` when it
/// changes nothing. Applied in the order of CSS's individual transform properties
/// (translate, rotate, scale), then skew (docs/implementation-status.md).
pub fn transform(rect: Rect, fixed: impl Fn(u16) -> [u32; 4]) -> Option<Affine> {
    let pair = |p: u16, default: f32| {
        let w = fixed(p);
        [w[0], w[1]].map(|v| {
            let v = f32::from_bits(v);
            f64::from(if v.is_finite() { v } else { default })
        })
    };
    let [tx, ty] = pair(prop::TRANSLATE, 0.0);
    let [sx, sy] = pair(prop::SCALE, 1.0);
    let [kx, ky] = pair(prop::SKEW, 0.0);
    let rotate = {
        let v = f32::from_bits(fixed(prop::ROTATE)[0]);
        f64::from(if v.is_finite() { v } else { 0.0 })
    };
    // exact: only the defaults leave a node untransformed
    let zero = |v: f64| v.abs().to_bits() == 0;
    let one = |v: f64| v.to_bits() == 1.0f64.to_bits();
    if [tx, ty, kx, ky, rotate].into_iter().all(zero) && one(sx) && one(sy) {
        return None;
    }
    let [fx, fy] = pair(prop::TRANSFORM_ORIGIN, 0.5);
    let ox = f64::from(rect.x) + fx * f64::from(rect.width);
    let oy = f64::from(rect.y) + fy * f64::from(rect.height);
    let (sin, cos) = sin_cos_deg(rotate);
    let tan = |deg: f64| {
        let (s, c) = sin_cos_deg(deg);
        s / c
    };
    let m = mul(
        [1.0, 0.0, 0.0, 1.0, ox + tx, oy + ty],
        mul(
            // clockwise on screen, where y points down
            [cos, sin, -sin, cos, 0.0, 0.0],
            mul(
                [sx, 0.0, 0.0, sy, 0.0, 0.0],
                mul(
                    [1.0, tan(ky), tan(kx), 1.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0, 1.0, -ox, -oy],
                ),
            ),
        ),
    );
    Some(m)
}

/// A rounded rectangle: border box and corner radii top-left, top-right, bottom-right,
/// bottom-left, each horizontal and vertical (corners inside a border are elliptical).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// The rectangle.
    pub rect: Rect,
    /// Corner radii `[x, y]`, already limited to what fits (CSS corner overlap rule).
    pub radii: [[f32; 2]; 4],
}

/// One drawing operation.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// Fill a shape.
    Fill(Shape, Color),
    /// Fill the ring between a shape and the same shape inset by `widths` (top, right,
    /// bottom, left).
    Border(Shape, [f32; 4], Color),
    /// A `dashed` or `dotted` border (spec 07 `border_style`) in the same ring.
    StyledBorder {
        /// The border box shape.
        shape: Shape,
        /// Widths top, right, bottom, left.
        widths: [f32; 4],
        /// `border_color`.
        color: Color,
        /// Dots (`dotted`) instead of dashes (`dashed`).
        dotted: bool,
    },
    /// One fill of `background` (spec 04.4 `PaintList`, 14.1 step 4) inside a shape.
    Paint {
        /// The shape filled: the border box with its corner radii.
        shape: Shape,
        /// What it is filled with.
        paint: Box<Paint>,
        /// The entry's opacity 0..1.
        opacity: f32,
    },
    /// An inner shadow (spec 14.1 step 6): `clip` filled with `color` except for a rounded
    /// rectangle blurred with a Gaussian of `std_dev`.
    InsetShadow {
        /// The shape the shadow lies in: inside the border.
        clip: Shape,
        /// The hole: the inner shape moved by the offset, shrunk by the spread.
        rect: Rect,
        /// The hole's corner radius.
        radius: f32,
        /// Standard deviation of the blur (`blur / 2`, spec 04.4).
        std_dev: f32,
        /// The color.
        color: Color,
    },
    /// Start a layer: everything until the matching [`Item::Pop`] is drawn into it, clipped to
    /// `clip` and composited with `opacity` (spec 14.2).
    Push {
        /// Layer opacity 0..1.
        opacity: f32,
        /// Clip shape, if any.
        clip: Option<Shape>,
    },
    /// End the innermost layer.
    Pop,
    /// Apply a transform to everything until the matching [`Item::PopTransform`], on top of
    /// the transforms already in effect (spec 07, group Transform).
    PushTransform(Affine),
    /// End the innermost transform.
    PopTransform,
    /// Draw an image scaled into `dest`, cut to `clip` (spec 14.4).
    Image {
        /// The image pixels.
        image: Image,
        /// Where the whole image lands.
        dest: Rect,
        /// The content box; parts of `dest` outside it are not drawn.
        clip: Rect,
        /// `image_rendering smooth` (else pixelated).
        smooth: bool,
        /// `tint`: color with the image's alpha as coverage; `None` = the image's colors.
        tint: Option<Color>,
    },
    /// An outer shadow (spec 14.1 step 1): a rounded rectangle blurred with a Gaussian of
    /// `std_dev`.
    Shadow {
        /// The shadow's rectangle: the border box moved by the offset, grown by the spread.
        rect: Rect,
        /// Its corner radius.
        radius: f32,
        /// Standard deviation of the blur (`blur / 2`, spec 04.4).
        std_dev: f32,
        /// The color.
        color: Color,
    },
    /// Draw a `path` node's SVG path data (spec 05.1 `path`): `view_box` mapped into `dest`
    /// keeping its aspect ratio, centered; fill, then stroke.
    Path(Box<PathDraw>),
    /// Draw a `canvas` (spec 14.7, 14.1 step 8).
    Canvas(Box<CanvasDraw>),
    /// Draw glyph runs whose positions are relative to `origin` (spec 14.1 step 8).
    Glyphs {
        /// Top left of the content box.
        origin: [f32; 2],
        /// The runs.
        runs: Vec<GlyphRun>,
    },
}

/// What an `input` draws over its box (spec 12.7, 14.1 step 8), relative to its content box.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputDraw {
    /// Text or placeholder, caret and selection, before the horizontal scroll.
    pub view: crate::text::EditView,
    /// How far a single-line input is scrolled to keep the caret in view.
    pub scroll_x: f32,
    /// `selection_color`.
    pub selection_color: Color,
    /// `caret_color`.
    pub caret_color: Color,
    /// The text color, for the underline of IME preedit text.
    pub ink: Color,
}

/// What a `path` node draws.
#[derive(Clone, Debug, PartialEq)]
pub struct PathDraw {
    /// SVG path syntax (`path_data`).
    pub data: Arc<str>,
    /// The coordinate space of the data (`view_box`); zero size = the path's bounds.
    pub view_box: [f32; 4],
    /// The content box it is drawn into.
    pub dest: Rect,
    /// `fill_color`.
    pub fill: Color,
    /// `fill_rule evenodd`.
    pub even_odd: bool,
    /// `stroke_color`.
    pub stroke: Color,
    /// `stroke_width` in `view_box` space.
    pub width: f32,
    /// `StrokeCap`.
    pub cap: u32,
    /// `StrokeJoin`.
    pub join: u32,
    /// `stroke_dash`: offset and alternating dash and gap lengths.
    pub dash: Option<(f32, Vec<f32>)>,
}

/// What a `canvas` draws in its content box, which also clips it (spec 14.7).
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasDraw {
    /// The content box; the commands' coordinates count from its top left.
    pub content: Rect,
    /// `canvas_image` when it is ready, stretched over the content box below the commands.
    pub image: Option<Image>,
    /// The `draw_list` commands in order.
    pub ops: Vec<CanvasOp>,
}

/// One command of a canvas, with what it refers to looked up.
#[derive(Clone, Debug, PartialEq)]
pub enum CanvasOp {
    /// A command that refers to nothing outside the list.
    Draw(DrawOp),
    /// `FILL_PAINT`: the paint in the canvas's coordinates, its box the content box.
    FillPaint {
        /// The fill.
        paint: Box<Paint>,
        /// The entry's opacity 0..1.
        opacity: f32,
        /// `FillRule evenodd`.
        even_odd: bool,
    },
    /// `IMAGE` with a ready image.
    Image {
        /// The image pixels.
        image: Image,
        /// Where it lands: x, y, w, h.
        rect: [f32; 4],
        /// Opacity 0..1.
        opacity: f32,
    },
    /// `TEXT`, shaped.
    Text {
        /// Start x and baseline y.
        origin: [f32; 2],
        /// The runs, relative to `origin`.
        runs: Vec<GlyphRun>,
    },
}

/// The drawing operations of one window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// Operations in paint order.
    pub items: Vec<Item>,
}

/// A gradient stop: position 0..1 and color.
pub type Stop = (f32, Color);

/// One fill of a `PaintList` (spec 04.4) in window coordinates. Gradients interpolate in
/// gamma-encoded sRGB with premultiplied alpha (spec 04.3, as CSS does).
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// One color.
    Solid(Color),
    /// A linear gradient from `start` (position 0) to `end` (position 1).
    Linear {
        /// Where position 0 lies.
        start: [f32; 2],
        /// Where position 1 lies.
        end: [f32; 2],
        /// Stops, sorted, at least two.
        stops: Vec<Stop>,
    },
    /// A radial gradient: position 0 at the origin, 1 on the unit circle, both mapped by
    /// `transform` (an ellipse in the box).
    Radial {
        /// Unit space to window coordinates.
        transform: Affine,
        /// Stops, sorted, at least two.
        stops: Vec<Stop>,
    },
    /// A conic gradient: one clockwise turn around the origin starting at the positive x
    /// axis, mapped by `transform`.
    Conic {
        /// Unit space to window coordinates.
        transform: Affine,
        /// Stops, sorted, at least two.
        stops: Vec<Stop>,
    },
    /// An image resource laid over `dest`, repeated across the shape with `repeat`.
    Image {
        /// The image pixels.
        image: Image,
        /// Where one copy of the whole image lands.
        dest: Rect,
        /// Tile it in both directions.
        repeat: bool,
    },
}

/// Fractions and angles of paint entries are held within this (rule N6: no infinities).
const MAX_FRACTION: f32 = 1.0e6;

/// The fills of a `PaintList` (spec 04.4) for a shape, bottom first. Entries that are
/// malformed, transparent or show an image that is not ready are left out.
fn paints(src: &impl Source, shape: Shape, list: &[u8]) -> Vec<Item> {
    let word = |at: usize| {
        list.get(at..at.checked_add(4)?)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let Some(count) = word(0) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut at = 4usize;
    for _ in 0..count {
        let (Some(kind), Some(size), Some(opacity)) = (word(at), word(at + 4), word(at + 8)) else {
            break;
        };
        let Some(end) = usize::try_from(size)
            .ok()
            .filter(|s| *s >= 12)
            .and_then(|s| at.checked_add(s))
            .filter(|e| *e <= list.len())
        else {
            break;
        };
        let body = &list[at + 12..end];
        at = end;
        let opacity = f32::from_bits(opacity);
        let opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if opacity <= 0.0 {
            continue;
        }
        if let Some(paint) = paint_entry(src, shape.rect, kind, body) {
            out.push(Item::Paint {
                shape,
                paint: Box::new(paint),
                opacity,
            });
        }
    }
    out
}

/// The body of one `PaintList` entry of `kind` for the box `r`.
fn paint_entry(src: &impl Source, r: Rect, kind: u32, body: &[u8]) -> Option<Paint> {
    let word = |i: usize| {
        body.get(i * 4..i * 4 + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    // a number of the entry; NaN when missing or not finite
    let num = |i: usize| {
        word(i)
            .map(f32::from_bits)
            .filter(|v| v.is_finite())
            .map_or(f32::NAN, |v| v.clamp(-MAX_FRACTION, MAX_FRACTION))
    };
    let at = |fx: f32, fy: f32| [r.x + fx * r.width, r.y + fy * r.height];
    match kind {
        0 => {
            let c = color([0, 1, 2, 3].map(|i| word(i).unwrap_or(0)));
            (c[3] > 0.0).then_some(Paint::Solid(c))
        }
        1 => {
            let stops = gradient_stops(body, 1)?;
            // spec 04.4: as in CSS, 0 = to the top, 90 = to the right; the gradient line
            // runs through the center, long enough that the corners get the end colors
            let angle = num(0);
            let angle = if angle.is_nan() { 180.0 } else { angle };
            let (sin, cos) = sin_cos_deg(f64::from(angle));
            let (w, h) = (f64::from(r.width), f64::from(r.height));
            let half = f64::midpoint((w * sin).abs(), (h * cos).abs());
            let [cx, cy] = at(0.5, 0.5).map(f64::from);
            #[expect(
                clippy::cast_possible_truncation,
                reason = "positions are logical px, well inside f32"
            )]
            let point = |k: f64| [(cx + k * sin * half) as f32, (cy - k * cos * half) as f32];
            Some(Paint::Linear {
                start: point(-1.0),
                end: point(1.0),
                stops,
            })
        }
        2 => {
            let stops = gradient_stops(body, 4)?;
            let [fx, fy, rx, ry] = [0, 1, 2, 3].map(num);
            if [fx, fy, rx, ry].iter().any(|v| v.is_nan()) {
                return None;
            }
            let (rx, ry) = (rx * r.width, ry * r.height);
            // as CSS draws a zero-size ending shape: the last color everywhere
            if rx <= 0.0 || ry <= 0.0 {
                return stops.last().map(|s| Paint::Solid(s.1));
            }
            let [cx, cy] = at(fx, fy);
            Some(Paint::Radial {
                transform: [
                    f64::from(rx),
                    0.0,
                    0.0,
                    f64::from(ry),
                    f64::from(cx),
                    f64::from(cy),
                ],
                stops,
            })
        }
        3 => {
            let stops = gradient_stops(body, 3)?;
            let [fx, fy, start] = [0, 1, 2].map(num);
            if [fx, fy].iter().any(|v| v.is_nan()) {
                return None;
            }
            let start = if start.is_nan() { 0.0 } else { start };
            let [cx, cy] = at(fx, fy);
            // 0 degrees is the top, clockwise; the renderer's turn starts at the right
            let (sin, cos) = sin_cos_deg(f64::from(start) - 90.0);
            Some(Paint::Conic {
                transform: [cos, sin, -sin, cos, f64::from(cx), f64::from(cy)],
                stops,
            })
        }
        4 => {
            let image = src.resource_image(word(0)?)?;
            let fit = word(1)?;
            let position = [num(2), num(3)];
            let dest = fit_image(r, [image.width, image.height], fit, position);
            let usable = dest.width > 0.0 && dest.height > 0.0;
            usable.then(|| Paint::Image {
                image,
                dest,
                repeat: word(4) == Some(1),
            })
        }
        _ => None,
    }
}

/// A canvas's `canvas_image` and `draw_list` (spec 14.7) in its content box; `None` when it
/// draws nothing. Images that are not ready and paints that draw nothing are left out
/// (spec 05.6: as if no resource were set).
fn canvas(src: &impl Source, id: u32, content: Rect) -> Option<CanvasDraw> {
    let image = match src.fixed(id, prop::CANVAS_IMAGE)[0] {
        0 => None,
        r => src.resource_image(r),
    };
    // SET_DATA stored the list self-contained (parser::draw_list::encode)
    let list = draw_list::decode_stored(&src.bytes(id, prop::DRAW_LIST));
    let local = Shape {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: content.width,
            height: content.height,
        },
        radii: [[0.0; 2]; 4],
    };
    let ops: Vec<CanvasOp> = list
        .ops
        .into_iter()
        .filter_map(|op| match op {
            DrawOp::FillPaint { paint, even_odd } => {
                match paints(src, local, &paint).into_iter().next() {
                    Some(Item::Paint { paint, opacity, .. }) => Some(CanvasOp::FillPaint {
                        paint,
                        opacity,
                        even_odd,
                    }),
                    _ => None,
                }
            }
            DrawOp::Image {
                resource,
                rect,
                opacity,
            } => src.resource_image(resource).map(|image| CanvasOp::Image {
                image,
                rect,
                opacity,
            }),
            DrawOp::Text {
                text,
                origin,
                size,
                color,
                weight,
                families,
            } => {
                let line = TextLine {
                    text: &text,
                    size,
                    weight,
                    families: &families,
                    color,
                };
                Some(CanvasOp::Text {
                    origin,
                    runs: src.text_line(id, &line),
                })
            }
            other => Some(CanvasOp::Draw(other)),
        })
        .collect();
    (image.is_some() || !ops.is_empty()).then_some(CanvasDraw {
        content,
        image,
        ops,
    })
}

/// The stops of a gradient body whose stop count is word `count_at`. Positions are held to
/// 0..1 (spec 04.4); a single stop is that color everywhere; no stops is no fill.
fn gradient_stops(body: &[u8], count_at: usize) -> Option<Vec<Stop>> {
    let word = |i: usize| {
        body.get(i * 4..i * 4 + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let count = usize::try_from(word(count_at)?).ok()?;
    // at most what the bytes hold (the parser checked the size already)
    let count = count.min(body.len().saturating_sub((count_at + 1) * 4) / 20);
    let mut stops: Vec<Stop> = (0..count)
        .map(|i| {
            let at = count_at + 1 + i * 5;
            let pos = word(at).map_or(0.0, f32::from_bits);
            let pos = if pos.is_nan() {
                0.0
            } else {
                pos.clamp(0.0, 1.0)
            };
            let c = color([1, 2, 3, 4].map(|k| word(at + k).unwrap_or(0)));
            (pos, c)
        })
        .collect();
    match stops.len() {
        0 => None,
        1 => {
            let only = stops[0];
            stops = vec![(0.0, only.1), (1.0, only.1)];
            Some(stops)
        }
        _ => Some(stops),
    }
}

/// A `DashArray` (spec 04.4): offset and lengths, `None` when empty, malformed or all zero.
fn dash_array(bytes: &[u8]) -> Option<(f32, Vec<f32>)> {
    let word = |i: usize| {
        bytes
            .get(i * 4..i * 4 + 4)
            .and_then(|b| b.try_into().ok())
            .map(|b: [u8; 4]| f32::from_le_bytes(b))
    };
    let count = usize::try_from(word(0)?.to_bits()).ok()?;
    // the parser checked the length; at most what the bytes hold
    let count = count.min(bytes.len() / 4);
    let offset = word(1)?;
    let lengths: Vec<f32> = (0..count).filter_map(|i| word(2 + i)).collect();
    let usable = lengths.iter().all(|l| l.is_finite() && *l >= 0.0)
        && lengths.iter().any(|l| *l > 0.0)
        && offset.is_finite();
    usable.then_some((offset, lengths))
}

/// The largest blur radius drawn (rule N6: bounded work per shadow).
const MAX_BLUR: f32 = 1000.0;

/// The shadows of a `ShadowList` (spec 04.4) for a shape with border `widths`, bottom first:
/// the outer ones and the inner ones. Malformed and transparent entries are left out.
fn shadows(shape: Shape, widths: [f32; 4], list: &[u8]) -> (Vec<Item>, Vec<Item>) {
    let word = |i: usize| {
        list.get(i * 4..i * 4 + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let Some(count) = word(0).and_then(|c| usize::try_from(c).ok()) else {
        return (Vec::new(), Vec::new());
    };
    let count = count.min(list.len().saturating_sub(4) / 40);
    let largest = |s: Shape| s.radii.iter().flatten().fold(0.0f32, |a, r| a.max(*r));
    let radius = largest(shape);
    // inner shadows lie inside the border (CSS: the padding box)
    let padding = inner(shape, widths);
    let (mut outer, mut inside) = (Vec::new(), Vec::new());
    for i in (0..count).rev() {
        let at = 1 + i * 10;
        let num = |k: usize| word(at + k).map_or(f32::NAN, f32::from_bits);
        let (dx, dy, blur, spread) = (num(0), num(1), num(2), num(3));
        let ink = color([0, 1, 2, 3].map(|k| word(at + 4 + k).unwrap_or(0)));
        let inset = word(at + 8).unwrap_or(0) != 0;
        if ink[3] <= 0.0 || ![dx, dy, blur, spread].iter().all(|v| v.is_finite()) {
            continue;
        }
        let spread = spread.clamp(-MAX_GROW, MAX_GROW);
        let (dx, dy) = (dx.clamp(-MAX_GROW, MAX_GROW), dy.clamp(-MAX_GROW, MAX_GROW));
        let std_dev = (blur.clamp(0.0, MAX_BLUR)) / 2.0;
        if inset {
            if padding.rect.width <= 0.0 || padding.rect.height <= 0.0 {
                continue;
            }
            // the hole the shadow leaves: moved by the offset, shrunk by the spread
            let p = padding.rect;
            inside.push(Item::InsetShadow {
                clip: padding,
                rect: Rect {
                    x: p.x + dx + spread,
                    y: p.y + dy + spread,
                    width: (p.width - 2.0 * spread).max(0.0),
                    height: (p.height - 2.0 * spread).max(0.0),
                },
                radius: spread_radius(largest(padding), -spread),
                std_dev,
                color: ink,
            });
            continue;
        }
        let r = shape.rect;
        let rect = Rect {
            x: r.x + dx - spread,
            y: r.y + dy - spread,
            width: (r.width + 2.0 * spread).max(0.0),
            height: (r.height + 2.0 * spread).max(0.0),
        };
        outer.push(Item::Shadow {
            rect,
            radius: spread_radius(radius, spread),
            std_dev,
            color: ink,
        });
    }
    (outer, inside)
}

/// Offsets, spreads and outline sizes are held within this (rule N6: no infinities).
const MAX_GROW: f32 = 1.0e6;

/// A corner radius grown by a shadow's spread as in CSS (Backgrounds 3, 7.1.1): a radius
/// smaller than a positive spread grows less, so square corners stay square.
fn spread_radius(radius: f32, spread: f32) -> f32 {
    if spread <= 0.0 {
        return (radius + spread).max(0.0);
    }
    if radius >= spread {
        return radius + spread;
    }
    let ratio = radius / spread - 1.0;
    (radius + spread * (1.0 + ratio * ratio * ratio)).max(0.0)
}

/// The outline (spec 14.1 step 10): a ring `width` wide, `offset` outside the border box,
/// with the corner radii grown by as much.
fn outline(shape: Shape, width: f32, offset: f32, c: Color) -> Option<Item> {
    if !(width.is_finite() && width > 0.0 && offset.is_finite() && c[3] > 0.0) {
        return None;
    }
    let width = width.min(MAX_GROW);
    let grow = offset.clamp(-MAX_GROW, MAX_GROW) + width;
    let r = shape.rect;
    let rect = Rect {
        x: r.x - grow,
        y: r.y - grow,
        width: r.width + 2.0 * grow,
        height: r.height + 2.0 * grow,
    };
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    // square corners stay square; rounded ones grow with the ring
    let radii = shape
        .radii
        .map(|corner| corner.map(|r| if r > 0.0 { (r + grow).max(0.0) } else { 0.0 }));
    Some(Item::Border(Shape { rect, radii }, [width; 4], c))
}

fn color(w: [u32; 4]) -> Color {
    w.map(|v| {
        let v = f32::from_bits(v);
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    })
}

fn non_negative(w: [u32; 4]) -> [f32; 4] {
    w.map(|v| {
        let v = f32::from_bits(v);
        if v.is_finite() { v.max(0.0) } else { 0.0 }
    })
}

/// Scales radii down together when neighbors would overlap (CSS backgrounds 5.5).
pub fn fit_radii(rect: Rect, radii: [f32; 4]) -> [f32; 4] {
    let [tl, tr, br, bl] = radii;
    let ratios = [
        rect.width / (tl + tr),
        rect.height / (tr + br),
        rect.width / (br + bl),
        rect.height / (bl + tl),
    ];
    let f = ratios
        .into_iter()
        .filter(|r| r.is_finite())
        .fold(1.0f32, f32::min)
        .max(0.0);
    radii.map(|r| r * f)
}

/// The shape inside a border (CSS backgrounds 5.3): the rectangle shrinks by the widths, the
/// horizontal radius of a corner by its left or right width, the vertical one by its top or
/// bottom width.
pub fn inner(shape: Shape, widths: [f32; 4]) -> Shape {
    let [top, right, bottom, left] = widths;
    let r = shape.rect;
    let [tl, tr, br, bl] = shape.radii;
    let shrink = |[x, y]: [f32; 2], dx: f32, dy: f32| [(x - dx).max(0.0), (y - dy).max(0.0)];
    Shape {
        rect: Rect {
            x: r.x + left,
            y: r.y + top,
            width: (r.width - left - right).max(0.0),
            height: (r.height - top - bottom).max(0.0),
        },
        radii: [
            shrink(tl, left, top),
            shrink(tr, right, top),
            shrink(br, right, bottom),
            shrink(bl, left, bottom),
        ],
    }
}

/// Where an image of `size` pixels lands in the content box for `object_fit` and
/// `object_position` (CSS images 3, 1 image pixel = 1 logical px).
pub fn fit_image(content: Rect, size: [u32; 2], fit: u32, position: [f32; 2]) -> Rect {
    #[expect(clippy::cast_precision_loss, reason = "image edges are at most 16384")]
    let (iw, ih) = (size[0].max(1) as f32, size[1].max(1) as f32);
    let contain = (content.width / iw).min(content.height / ih);
    let (w, h) = match fit {
        object_fit::FILL => (content.width, content.height),
        object_fit::COVER => {
            let s = (content.width / iw).max(content.height / ih);
            (iw * s, ih * s)
        }
        object_fit::NONE => (iw, ih),
        object_fit::SCALE_DOWN => {
            let s = contain.min(1.0);
            (iw * s, ih * s)
        }
        _ => (iw * contain, ih * contain),
    };
    let frac = |v: f32| if v.is_finite() { v } else { 0.5 };
    Rect {
        x: content.x + (content.width - w) * frac(position[0]),
        y: content.y + (content.height - h) * frac(position[1]),
        width: w,
        height: h,
    }
}

/// Builds the scene of window `root`. Iterative, so the depth limit cannot exhaust the stack.
pub fn build(src: &impl Source, root: u32) -> Scene {
    enum Step {
        Node(u32, usize),
        Pop,
        PopTransform,
        Items(Vec<Item>),
    }
    let mut items = Vec::new();
    let mut stack = vec![Step::Node(root, 0)];
    while let Some(step) = stack.pop() {
        let (id, depth) = match step {
            Step::Pop => {
                items.push(Item::Pop);
                continue;
            }
            Step::PopTransform => {
                items.push(Item::PopTransform);
                continue;
            }
            Step::Items(more) => {
                items.extend(more);
                continue;
            }
            Step::Node(id, depth) => (id, depth),
        };
        // display none and nodes not in a laid-out window have no rectangle (spec 11.2)
        let Some(rect) = src.rect(id) else {
            continue;
        };
        // `visible false` keeps the space but draws nothing of the subtree
        if src.fixed(id, prop::VISIBLE)[0] == 0 {
            continue;
        }
        let opacity = f32::from_bits(src.fixed(id, prop::OPACITY)[0]);
        let opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if opacity <= 0.0 {
            continue;
        }
        let shape = Shape {
            rect,
            radii: fit_radii(rect, non_negative(src.fixed(id, prop::CORNER_RADIUS)))
                .map(|r| [r, r]),
        };
        // transforms act after layout and do not create a layer (spec 11.1, 14.2)
        let transformed = if src.may_transform(id) {
            transform(rect, |p| src.fixed(id, p))
        } else {
            None
        };
        if let Some(m) = transformed {
            // a transform that collapses the plane (scale 0, skew 90 degrees) shows nothing of
            // the subtree, as the hit test finds nothing there (spec 13.1)
            if invert(m).is_none() {
                continue;
            }
            items.push(Item::PushTransform(m));
            stack.push(Step::PopTransform);
        }
        let layered = opacity < 1.0;
        if layered {
            items.push(Item::Push {
                opacity,
                clip: None,
            });
        }
        let widths = non_negative(src.fixed(id, prop::BORDER_WIDTH));
        // spec 14.1 step 1: outer shadows, the last entry at the bottom
        let (outer, inside) = shadows(shape, widths, &src.bytes(id, prop::BOX_SHADOW));
        items.extend(outer);
        // spec 14.1 steps 3, 4, 6 and 7; materials and shaders come later
        let background = color(src.fixed(id, prop::BACKGROUND_COLOR));
        if background[3] > 0.0 {
            items.push(Item::Fill(shape, background));
        }
        items.extend(paints(src, shape, &src.bytes(id, prop::BACKGROUND)));
        items.extend(inside);
        let border = color(src.fixed(id, prop::BORDER_COLOR));
        if border[3] > 0.0 && widths.iter().any(|w| *w > 0.0) {
            items.push(match src.fixed(id, prop::BORDER_STYLE)[0] {
                style @ (border_style::DASHED | border_style::DOTTED) => Item::StyledBorder {
                    shape,
                    widths,
                    color: border,
                    dotted: style == border_style::DOTTED,
                },
                _ => Item::Border(shape, widths, border),
            });
        }
        // spec 14.1 step 8: own content
        if let (Some(content), Some(image)) = (src.content(id), src.image(id)) {
            let fit = src.fixed(id, prop::OBJECT_FIT)[0];
            let pos = src.fixed(id, prop::OBJECT_POSITION).map(f32::from_bits);
            let tint = color(src.fixed(id, prop::TINT));
            items.push(Item::Image {
                dest: fit_image(content, [image.width, image.height], fit, [pos[0], pos[1]]),
                image,
                clip: content,
                smooth: src.fixed(id, prop::IMAGE_RENDERING)[0] != image_rendering::PIXELATED,
                tint: (tint[3] > 0.0).then_some(tint),
            });
        }
        if let (Some(content), Some((data, dash))) = (src.content(id), src.path(id)) {
            let f = |p: u16| src.fixed(id, p);
            let fill = color(f(prop::FILL_COLOR));
            let stroke = color(f(prop::STROKE_COLOR));
            let width = f32::from_bits(f(prop::STROKE_WIDTH)[0]);
            if fill[3] > 0.0 || (stroke[3] > 0.0 && width.is_finite() && width > 0.0) {
                items.push(Item::Path(Box::new(PathDraw {
                    data,
                    view_box: f(prop::VIEW_BOX).map(f32::from_bits),
                    dest: content,
                    fill,
                    even_odd: f(prop::FILL_RULE)[0] == crate::schema::enums::fill_rule::EVENODD,
                    stroke,
                    width,
                    cap: f(prop::STROKE_CAP)[0],
                    join: f(prop::STROKE_JOIN)[0],
                    dash: dash_array(&dash),
                })));
            }
        }
        if src.is_canvas(id)
            && let Some(content) = src.content(id)
            && let Some(draw) = canvas(src, id, content)
        {
            items.push(Item::Canvas(Box::new(draw)));
        }
        if let Some(content) = src.content(id)
            && let Some(input) = src.input(id, content.width)
        {
            items.extend(input_items(content, input));
        } else if let Some(content) = src.content(id) {
            let runs = src.glyphs(id, content.width);
            if !runs.is_empty() {
                items.push(Item::Glyphs {
                    origin: [content.x, content.y],
                    runs,
                });
            }
        }
        // spec 14.1 step 9: children, clipped to the inner border edge with overflow clip
        // a scroll node always clips its content and shows its thumbs above it
        let scroll = src.scroll(id);
        let clipped = src.fixed(id, prop::OVERFLOW)[0] == overflow::CLIP || scroll.is_some();
        if layered {
            stack.push(Step::Pop);
        }
        // debug outlines last of all, so they lie on top of the node's own outline
        let debug: Vec<Item> = src
            .debug_outlines(id, depth)
            .into_iter()
            .map(|(c, w)| {
                let plain = Shape {
                    rect,
                    radii: [[0.0; 2]; 4],
                };
                Item::Border(plain, [w; 4], c)
            })
            .collect();
        if !debug.is_empty() {
            stack.push(Step::Items(debug));
        }
        // spec 14.1 step 10: the outline after the children, inside the node's layer
        if let Some(ring) = outline(
            shape,
            f32::from_bits(src.fixed(id, prop::OUTLINE_WIDTH)[0]),
            f32::from_bits(src.fixed(id, prop::OUTLINE_OFFSET)[0]),
            color(src.fixed(id, prop::OUTLINE_COLOR)),
        ) {
            stack.push(Step::Items(vec![ring]));
        }
        if let Some((pos, max)) = scroll
            && src.fixed(id, prop::SCROLLBAR)[0] != scrollbar::NEVER
        {
            let axes = match src.fixed(id, prop::SCROLL_AXIS)[0] {
                scroll_axis::HORIZONTAL => [true, false],
                scroll_axis::BOTH => [true, true],
                _ => [false, true],
            };
            // with right to left the horizontal start is the right
            let mut pos = pos;
            if src.fixed(id, prop::LAYOUT_DIRECTION)[0] == layout_direction::RTL {
                pos[0] = max[0] - pos[0];
            }
            let bars = scrollbars(rect, widths, pos, max, axes);
            if !bars.is_empty() {
                stack.push(Step::Items(bars));
            }
        }
        if clipped {
            items.push(Item::Push {
                opacity: 1.0,
                clip: Some(inner(shape, widths)),
            });
            stack.push(Step::Pop);
        }
        // an edge pulled past its end shifts the content inside the clip (spec 13.2)
        let stretch = if scroll.is_some() {
            src.stretch(id)
        } else {
            [0.0; 2]
        };
        if stretch.iter().any(|s| s.abs() > 0.0) {
            let rtl = src.fixed(id, prop::LAYOUT_DIRECTION)[0] == layout_direction::RTL;
            let dx = if rtl { stretch[0] } else { -stretch[0] };
            items.push(Item::PushTransform([
                1.0,
                0.0,
                0.0,
                1.0,
                f64::from(dx),
                f64::from(-stretch[1]),
            ]));
            stack.push(Step::PopTransform);
        }
        // spec 11.8: tree order, reordered stably by z_index; the stack pops the last first
        let mut kids: Vec<(i32, u32)> = src
            .children(id)
            .into_iter()
            .map(|c| {
                (
                    i32::from_ne_bytes(src.fixed(c, prop::Z_INDEX)[0].to_ne_bytes()),
                    c,
                )
            })
            .collect();
        kids.sort_by_key(|(z, _)| *z);
        stack.extend(
            kids.into_iter()
                .rev()
                .map(|(_, c)| Step::Node(c, depth + 1)),
        );
    }
    Scene { items }
}

/// An input's selection, text and caret, cut to its content box.
fn input_items(content: Rect, input: InputDraw) -> Vec<Item> {
    let origin = [content.x - input.scroll_x, content.y];
    let square = |r: [f32; 4]| Shape {
        rect: Rect {
            x: origin[0] + r[0],
            y: origin[1] + r[1],
            width: r[2],
            height: r[3],
        },
        radii: [[0.0; 2]; 4],
    };
    let mut items = vec![Item::Push {
        opacity: 1.0,
        clip: Some(Shape {
            rect: content,
            radii: [[0.0; 2]; 4],
        }),
    }];
    if input.selection_color[3] > 0.0 {
        for r in input.view.selection {
            items.push(Item::Fill(square(r), input.selection_color));
        }
    }
    if !input.view.runs.is_empty() {
        items.push(Item::Glyphs {
            origin,
            runs: input.view.runs,
        });
    }
    // IME preedit text is underlined (spec 12.7)
    for r in &input.view.compose {
        items.push(Item::Fill(
            square([r[0], r[1] + r[3] - 1.0, r[2], 1.0]),
            input.ink,
        ));
    }
    if let Some(r) = input.view.caret
        && input.caret_color[3] > 0.0
    {
        items.push(Item::Fill(square(r), input.caret_color));
    }
    items.push(Item::Pop);
    items
}

#[cfg(test)]
mod tests;
