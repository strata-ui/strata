//! Rendering (spec 14.8): draws a [`Scene`] into pixels. Today only the CPU renderer exists,
//! on `vello_cpu`; its types stay inside this module (architecture.md).
//!
//! The headless renderer is bit-exact (spec 14.8, 27.1): it uses the scalar code path of
//! `vello_cpu` on one thread, so the result does not depend on the CPU's SIMD features.

use std::collections::HashMap;
use std::sync::Arc;
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{self, Affine};
use vello_cpu::peniko::{ColorStop, ColorStops, Fill, Gradient};

use vello_cpu::peniko::{Extend, ImageAlphaType, ImageQuality, ImageSampler};
use vello_cpu::{
    ImageSource, Level, PixelMetadata, Pixmap, RenderContext, RenderSettings, Resources, Tint,
    TintMode,
};

use crate::layout::Rect;
use crate::resource::Image;
use crate::scene::{Color, Item, Paint, PathDraw, Scene, Shape, Stop, inner};

/// Rendered pixels: sRGB, RGBA8, rows top to bottom. Kept premultiplied as the renderer
/// produces them; presenting over an opaque background needs nothing else, and straight alpha
/// is computed only when someone reads the frame (spec 27.1 render tests).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Width in physical pixels.
    pub width: u16,
    /// Height in physical pixels.
    pub height: u16,
    /// `width * height * 4` bytes, premultiplied alpha.
    premul: Vec<u8>,
}

impl Frame {
    /// The pixels with premultiplied alpha, `width * height * 4` bytes.
    pub fn premultiplied(&self) -> &[u8] {
        &self.premul
    }

    /// The pixels with straight alpha, `width * height * 4` bytes.
    pub fn rgba(&self) -> Vec<u8> {
        unpremultiply(&self.premul)
    }
}

fn paint(c: Color) -> AlphaColor<Srgb> {
    AlphaColor::new(c)
}

/// Cubic approximation of a quarter ellipse: control points at this fraction of the radius.
const KAPPA: f64 = 0.552_284_749_830_793_4;

/// The outline of a shape with elliptical corners. Built by hand, because kurbo clamps each
/// radius to half the shorter side, which would undo the CSS overlap rule of the scene; plain
/// arithmetic also keeps the result the same on every platform (no `sin`, `cos`).
fn path(shape: Shape) -> kurbo::BezPath {
    let r = shape.rect;
    let (x0, y0) = (f64::from(r.x), f64::from(r.y));
    let (x1, y1) = (x0 + f64::from(r.width), y0 + f64::from(r.height));
    let [tl, tr, br, bl] = shape.radii.map(|c| c.map(f64::from));
    let k = |v: f64| v * (1.0 - KAPPA);
    let mut p = kurbo::BezPath::new();
    // a corner without radius is a plain vertex: a degenerate curve would only cost
    // flattening time (most boxes have square corners)
    let corner =
        |p: &mut kurbo::BezPath, c1: (f64, f64), c2: (f64, f64), end: (f64, f64), r: [f64; 2]| {
            if r != [0.0, 0.0] {
                p.curve_to(c1, c2, end);
            }
        };
    p.move_to((x0 + tl[0], y0));
    p.line_to((x1 - tr[0], y0));
    corner(
        &mut p,
        (x1 - k(tr[0]), y0),
        (x1, y0 + k(tr[1])),
        (x1, y0 + tr[1]),
        tr,
    );
    p.line_to((x1, y1 - br[1]));
    corner(
        &mut p,
        (x1, y1 - k(br[1])),
        (x1 - k(br[0]), y1),
        (x1 - br[0], y1),
        br,
    );
    p.line_to((x0 + bl[0], y1));
    corner(
        &mut p,
        (x0 + k(bl[0]), y1),
        (x0, y1 - k(bl[1])),
        (x0, y1 - bl[1]),
        bl,
    );
    p.line_to((x0, y0 + tl[1]));
    corner(
        &mut p,
        (x0, y0 + k(tl[1])),
        (x0 + k(tl[0]), y0),
        (x0 + tl[0], y0),
        tl,
    );
    p.close_path();
    p
}

/// Images converted for the renderer, kept between frames while they are drawn.
#[derive(Debug, Default)]
pub struct ImageCache {
    /// Pixmap and the sweep it was last used in.
    pixmaps: HashMap<u64, (Arc<Pixmap>, u64)>,
    sweeps: u64,
    /// The render context of the last frame with its `exact` flag: reusing it keeps the
    /// buffers it grew (spec 10.2, frames cost what changed, not setup).
    context: Option<(bool, RenderContext)>,
}

/// Sweeps an image may go unused before it leaves the cache: windows that did not change are
/// not drawn, but their images are likely needed again.
const KEEP_SWEEPS: u64 = 120;

impl ImageCache {
    /// Ends a frame: images unused for a while leave the cache.
    pub fn sweep(&mut self) {
        self.sweeps += 1;
        let now = self.sweeps;
        self.pixmaps
            .retain(|_, (_, last)| now.saturating_sub(*last) <= KEEP_SWEEPS);
    }

    fn pixmap(&mut self, image: &Image) -> Option<Arc<Pixmap>> {
        let now = self.sweeps;
        if let Some((p, last)) = self.pixmaps.get_mut(&image.id) {
            *last = now;
            return Some(Arc::clone(p));
        }
        let (w, h) = (
            u16::try_from(image.width).ok()?,
            u16::try_from(image.height).ok()?,
        );
        let pixmap = Arc::new(Pixmap::from_parts(
            image.pixels.to_vec(),
            w,
            h,
            PixelMetadata {
                may_have_transparency: true,
                alpha_type: ImageAlphaType::AlphaPremultiplied,
            },
        ));
        self.pixmaps.insert(image.id, (Arc::clone(&pixmap), now));
        Some(pixmap)
    }
}

/// Settings of one frame.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    /// Width in physical pixels.
    pub width: u16,
    /// Height in physical pixels.
    pub height: u16,
    /// Physical pixels per logical px.
    pub scale: f32,
    /// Color the frame starts with.
    pub clear: Color,
    /// The bit-exact scalar path (headless).
    pub exact: bool,
}

/// Path data longer than this is not drawn (rule N6: bounded work per frame).
const MAX_PATH_DATA: usize = 1 << 20;

/// Numbers of path data must lie within this, or be 0 (rule N6: kurbo turns an arc into a
/// number of curves that grows with its radius, and almost equal arc ends trip its checks).
const PATH_NUMBER_RANGE: (f64, f64) = (1.0e-6, 1.0e6);

/// Elements of one path at most.
const MAX_PATH_ELEMENTS: usize = 100_000;

/// Dash segments of one stroke at most (rule N6); patterns that would make more are dropped.
const MAX_DASHES: f64 = 10_000.0;

/// Parses SVG path data (spec 05.1 `path_data`) with bounded work: data longer than 1 MiB,
/// numbers outside 1e-6 to 1e6 (other than 0) or more than 100,000 elements give `None`, as
/// does data that does not parse.
#[must_use]
pub fn parse_path(data: &str) -> Option<kurbo::BezPath> {
    if data.len() > MAX_PATH_DATA {
        return None;
    }
    // every number token the way kurbo splits them: digits with at most one point, then an
    // exponent; a second point starts the next number, and the two flags of an arc are one
    // byte each
    let bytes = data.as_bytes();
    let mut i = 0;
    let mut arc_args: Option<usize> = None;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            arc_args = matches!(c, b'A' | b'a').then_some(0);
            i += 1;
        } else if c.is_ascii_digit() || c == b'.' {
            if let Some(n) = arc_args.as_mut() {
                let flag = matches!(*n % 7, 3 | 4);
                *n += 1;
                if flag {
                    i += 1;
                    continue;
                }
            }
            let start = i;
            let mut seen_point = false;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit() || (bytes[i] == b'.' && !seen_point))
            {
                seen_point |= bytes[i] == b'.';
                i += 1;
            }
            if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
                let mut j = i + 1;
                if j < bytes.len() && matches!(bytes[j], b'-' | b'+') {
                    j += 1;
                }
                if j < bytes.len() && bytes[j].is_ascii_digit() {
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            // a malformed number fails in the parser below
            if let Ok(v) = data[start..i].parse::<f64>()
                && v != 0.0
                && !(PATH_NUMBER_RANGE.0..=PATH_NUMBER_RANGE.1).contains(&v)
            {
                return None;
            }
        } else {
            i += 1;
        }
    }
    let path = kurbo::BezPath::from_svg(data).ok()?;
    (path.elements().len() <= MAX_PATH_ELEMENTS).then_some(path)
}

/// Width and height of the bounds of SVG path data (spec 11.3: a `path`'s content size
/// without a `view_box`); `None` when the data does not parse ([`parse_path`]).
#[must_use]
pub fn path_size(data: &str) -> Option<[f32; 2]> {
    use kurbo::Shape as _;
    let b = parse_path(data)?.bounding_box();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "path numbers lie within 1e6 (PATH_NUMBER_RANGE)"
    )]
    Some([b.width() as f32, b.height() as f32])
}

/// A `path` node (spec 05.1): its data parsed as SVG path syntax, the view box mapped into
/// the content box with its aspect ratio kept and centered, filled and then stroked in view
/// box units. Data that does not parse draws nothing.
fn draw_path(ctx: &mut RenderContext, p: &PathDraw, outer: Affine) {
    let Some(path) = parse_path(&p.data) else {
        return;
    };
    let [vx, vy, vw, vh] = p.view_box.map(f64::from);
    let (vx, vy, vw, vh) = if vw > 0.0 && vh > 0.0 && [vx, vy, vw, vh].iter().all(|v| v.is_finite())
    {
        (vx, vy, vw, vh)
    } else {
        use kurbo::Shape as _;
        let b = path.bounding_box();
        (b.x0, b.y0, b.width(), b.height())
    };
    if !(vw > 0.0 && vh > 0.0) {
        return;
    }
    let d = p.dest;
    let (dw, dh) = (f64::from(d.width), f64::from(d.height));
    let k = (dw / vw).min(dh / vh);
    if !k.is_finite() || k <= 0.0 {
        return;
    }
    let tx = f64::from(d.x) + (dw - vw * k) / 2.0 - vx * k;
    let ty = f64::from(d.y) + (dh - vh * k) / 2.0 - vy * k;
    ctx.set_transform(outer * Affine::new([k, 0.0, 0.0, k, tx, ty]));
    if p.fill[3] > 0.0 {
        ctx.set_fill_rule(if p.even_odd {
            Fill::EvenOdd
        } else {
            Fill::NonZero
        });
        ctx.set_paint(paint(p.fill));
        ctx.fill_path(&path);
    }
    if p.stroke[3] > 0.0 && p.width > 0.0 {
        use crate::schema::enums::{stroke_cap, stroke_join};
        let mut stroke = kurbo::Stroke::new(f64::from(p.width))
            .with_caps(match p.cap {
                stroke_cap::ROUND => kurbo::Cap::Round,
                stroke_cap::SQUARE => kurbo::Cap::Square,
                _ => kurbo::Cap::Butt,
            })
            .with_join(match p.join {
                stroke_join::ROUND => kurbo::Join::Round,
                stroke_join::BEVEL => kurbo::Join::Bevel,
                _ => kurbo::Join::Miter,
            });
        if let Some((offset, lengths)) = &p.dash {
            // a pattern that would cut the path into too many dashes is left out
            use kurbo::Shape as _;
            let period: f64 = lengths.iter().map(|l| f64::from(*l)).sum();
            let count = f64::from(u32::try_from(lengths.len()).unwrap_or(u32::MAX));
            if period > 0.0 && path.perimeter(1.0) / period * count <= MAX_DASHES {
                stroke =
                    stroke.with_dashes(f64::from(*offset), lengths.iter().map(|l| f64::from(*l)));
            }
        }
        ctx.set_stroke(stroke);
        ctx.set_paint(paint(p.stroke));
        ctx.stroke_path(&path);
    }
}

/// Renders `scene` into a frame. Images not drawn in this frame leave `cache`.
pub fn render(scene: &Scene, target: Target, cache: &mut ImageCache) -> Frame {
    let Target {
        width,
        height,
        scale,
        clear,
        exact,
    } = target;

    let level = if exact {
        Level::fallback()
    } else {
        Level::try_detect().unwrap_or(Level::fallback())
    };
    let settings = RenderSettings {
        level,
        num_threads: 0,
    };
    let mut ctx = match cache.context.take() {
        Some((was_exact, mut ctx)) if was_exact == exact => {
            ctx.reset_and_resize(width, height);
            ctx
        }
        _ => RenderContext::new_with(width, height, settings),
    };
    if clear[3] > 0.0 {
        ctx.set_paint(paint(clear));
        ctx.fill_rect(&kurbo::Rect::new(
            0.0,
            0.0,
            f64::from(width),
            f64::from(height),
        ));
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        f64::from(scale)
    } else {
        1.0
    };
    ctx.set_transform(Affine::scale(scale));
    let mut resources = Resources::new();
    // a Pop without its Push would unbalance vello's layer stack; the scene never produces
    // one, but the renderer stays total anyway (rule N6)
    let mut depth = 0usize;
    // transforms in effect, innermost last; logical px to device pixels at the bottom
    let base = Affine::scale(scale);
    let mut transforms: Vec<Affine> = Vec::new();
    for item in &scene.items {
        match item {
            Item::Fill(shape, color) => {
                ctx.set_fill_rule(Fill::NonZero);
                ctx.set_paint(paint(*color));
                if shape.radii == [[0.0; 2]; 4] {
                    let r = shape.rect;
                    let (x0, y0) = (f64::from(r.x), f64::from(r.y));
                    let (x1, y1) = (x0 + f64::from(r.width), y0 + f64::from(r.height));
                    ctx.fill_rect(&kurbo::Rect::new(x0, y0, x1, y1));
                } else {
                    ctx.fill_path(&path(*shape));
                }
            }
            Item::Border(shape, widths, color) => {
                let mut ring = path(*shape);
                ring.extend(path(inner(*shape, *widths)));
                ctx.set_fill_rule(Fill::EvenOdd);
                ctx.set_paint(paint(*color));
                ctx.fill_path(&ring);
            }
            Item::StyledBorder {
                shape,
                widths,
                color,
                dotted,
            } => styled_border(&mut ctx, *shape, *widths, *color, *dotted),
            Item::Paint {
                shape,
                paint: fill,
                opacity,
            } => draw_paint(&mut ctx, cache, *shape, fill, *opacity),
            Item::InsetShadow {
                clip,
                rect,
                radius,
                std_dev,
                color,
            } => {
                ctx.set_fill_rule(Fill::NonZero);
                ctx.set_paint(paint(*color));
                if rect.width > 0.0 && rect.height > 0.0 {
                    let (x0, y0) = (f64::from(rect.x), f64::from(rect.y));
                    let hole = kurbo::Rect::new(
                        x0,
                        y0,
                        x0 + f64::from(rect.width),
                        y0 + f64::from(rect.height),
                    );
                    ctx.fill_blurred_rounded_rect_in(&path(*clip), &hole, *radius, *std_dev, true);
                } else {
                    // a spread that closes the hole leaves the whole inside in shadow
                    ctx.fill_path(&path(*clip));
                }
            }
            Item::Push { opacity, clip } => {
                let clip = clip.map(path);
                ctx.push_layer(clip.as_ref(), None, Some(*opacity), None, None);
                depth += 1;
            }
            Item::Image {
                image,
                dest,
                clip,
                smooth,
                tint,
            } => {
                draw_image(&mut ctx, cache, image, *dest, *clip, *smooth, *tint);
            }
            Item::Glyphs { origin, runs } => {
                ctx.set_fill_rule(Fill::NonZero);
                for run in runs {
                    ctx.set_paint(paint(run.color));
                    // spec 11.7: baselines sit on physical pixels, x keeps subpixel positions;
                    // under a transform the snap happens before it (transforms are not rounded)
                    let glyphs = run.glyphs.iter().map(|g| vello_cpu::Glyph {
                        id: g.id,
                        x: origin[0] + g.x,
                        y: baseline(origin[1] + g.y, scale),
                    });
                    let mut builder = ctx
                        .glyph_run(&mut resources, &run.font.0)
                        .font_size(run.size)
                        .normalized_coords(&run.coords)
                        .hint(false);
                    // faces the family lacks are synthesized (Parley decides, spec 12.1)
                    if let Some(angle) = run.skew {
                        builder = builder.glyph_transform(Affine::skew(
                            f64::from(angle.to_radians().tan()),
                            0.0,
                        ));
                    }
                    if run.embolden {
                        // the strength browsers use: 1/48 of the font size per side
                        let amount = f64::from(run.size) / 48.0;
                        builder = builder.font_embolden(glifo::FontEmbolden::new(
                            kurbo::Diagonal2::new(amount, amount),
                        ));
                    }
                    let _ = builder.fill_glyphs(glyphs);
                }
            }
            Item::Pop => {
                if depth > 0 {
                    ctx.pop_layer();
                    depth -= 1;
                }
            }
            Item::Shadow {
                rect,
                radius,
                std_dev,
                color,
            } => {
                let (x0, y0) = (f64::from(rect.x), f64::from(rect.y));
                let r = kurbo::Rect::new(
                    x0,
                    y0,
                    x0 + f64::from(rect.width),
                    y0 + f64::from(rect.height),
                );
                ctx.set_fill_rule(Fill::NonZero);
                ctx.set_paint(paint(*color));
                ctx.fill_blurred_rounded_rect(&r, *radius, *std_dev);
            }
            Item::Path(p) => {
                let outer = transforms.last().copied().unwrap_or(base);
                draw_path(&mut ctx, p, outer);
                ctx.set_transform(outer);
            }
            Item::PushTransform(m) => {
                let outer = transforms.last().copied().unwrap_or(base);
                let next = outer * Affine::new(*m);
                transforms.push(next);
                ctx.set_transform(next);
            }
            Item::PopTransform => {
                transforms.pop();
                ctx.set_transform(transforms.last().copied().unwrap_or(base));
            }
        }
    }
    for _ in 0..depth {
        ctx.pop_layer();
    }
    ctx.flush();
    let mut pixmap = Pixmap::new(width, height);
    ctx.render(&mut pixmap, &mut resources);
    let premul = pixmap.take_rgba8(ImageAlphaType::AlphaPremultiplied);
    cache.context = Some((exact, ctx));
    Frame {
        width,
        height,
        premul,
    }
}

/// Stops for the renderer, alpha times `opacity`.
fn color_stops(stops: &[Stop], opacity: f32) -> ColorStops {
    let mut out = ColorStops::new();
    out.extend(stops.iter().map(|(at, c)| ColorStop {
        offset: *at,
        color: paint([c[0], c[1], c[2], c[3] * opacity]).into(),
    }));
    out
}

/// Fills `shape` with one `background` entry (spec 04.4, 14.1 step 4).
fn draw_paint(
    ctx: &mut RenderContext,
    cache: &mut ImageCache,
    shape: Shape,
    fill: &Paint,
    opacity: f32,
) {
    ctx.set_fill_rule(Fill::NonZero);
    let outline = path(shape);
    // gradients: the stops' space mapped onto the box by the paint transform
    let gradient = |kind: vello_cpu::peniko::GradientKind, stops: &[Stop]| Gradient {
        kind,
        stops: color_stops(stops, opacity),
        ..Gradient::default()
    };
    match fill {
        Paint::Solid(c) => {
            ctx.set_paint(paint([c[0], c[1], c[2], c[3] * opacity]));
            ctx.fill_path(&outline);
        }
        Paint::Linear { start, end, stops } => {
            let line = vello_cpu::peniko::LinearGradientPosition::new(
                (f64::from(start[0]), f64::from(start[1])),
                (f64::from(end[0]), f64::from(end[1])),
            );
            ctx.set_paint(gradient(line.into(), stops));
            ctx.fill_path(&outline);
        }
        Paint::Radial { transform, stops } => {
            let circle = vello_cpu::peniko::RadialGradientPosition::new((0.0, 0.0), 1.0);
            ctx.set_paint(gradient(circle.into(), stops));
            ctx.set_paint_transform(Affine::new(*transform));
            ctx.fill_path(&outline);
            ctx.reset_paint_transform();
        }
        Paint::Conic { transform, stops } => {
            let turn = vello_cpu::peniko::SweepGradientPosition::new(
                (0.0, 0.0),
                0.0,
                std::f32::consts::TAU,
            );
            ctx.set_paint(gradient(turn.into(), stops));
            ctx.set_paint_transform(Affine::new(*transform));
            ctx.fill_path(&outline);
            ctx.reset_paint_transform();
        }
        Paint::Image {
            image,
            dest,
            repeat,
        } => {
            if image.width == 0 || image.height == 0 {
                return;
            }
            let Some(pixmap) = cache.pixmap(image) else {
                return;
            };
            let extend = if *repeat { Extend::Repeat } else { Extend::Pad };
            ctx.set_paint(vello_cpu::Image {
                image: ImageSource::Pixmap(pixmap),
                sampler: ImageSampler {
                    x_extend: extend,
                    y_extend: extend,
                    quality: ImageQuality::Medium,
                    alpha: opacity,
                },
            });
            let sx = f64::from(dest.width) / f64::from(image.width);
            let sy = f64::from(dest.height) / f64::from(image.height);
            ctx.set_paint_transform(
                Affine::translate((f64::from(dest.x), f64::from(dest.y)))
                    * Affine::scale_non_uniform(sx, sy),
            );
            if *repeat {
                ctx.fill_path(&outline);
            } else {
                // one copy: the image's rectangle, inside the shape
                let (x0, y0) = (f64::from(dest.x), f64::from(dest.y));
                let r = kurbo::Rect::new(
                    x0,
                    y0,
                    x0 + f64::from(dest.width),
                    y0 + f64::from(dest.height),
                );
                ctx.push_clip_layer(&outline);
                ctx.fill_rect(&r);
                ctx.pop_layer();
            }
            ctx.reset_paint_transform();
        }
    }
}

/// Dashes or dots of one side at most (rule N6); a side that would need more is solid.
const MAX_SIDE_MARKS: f64 = 10_000.0;

/// Tolerance of arc length computations along a border side, in logical px.
const ARCLEN_ACCURACY: f64 = 1.0e-3;

/// The center lines of the four border sides, top, right, bottom, left, each running
/// clockwise from the middle of one corner to the middle of the next. With `to_edge` a side
/// that meets a square corner runs on to the outer edge, so its dashes cover the corner.
/// `None` when the widths leave no center line.
fn side_lines(shape: Shape, widths: [f32; 4], to_edge: bool) -> Option<[kurbo::BezPath; 4]> {
    use kurbo::ParamCurve as _;
    let [wt, wr, wb, wl] = widths.map(f64::from);
    let r = shape.rect;
    let (x0, y0) = (f64::from(r.x), f64::from(r.y));
    let (x1, y1) = (x0 + f64::from(r.width), y0 + f64::from(r.height));
    let (cx0, cy0, cx1, cy1) = (x0 + wl / 2.0, y0 + wt / 2.0, x1 - wr / 2.0, y1 - wb / 2.0);
    if !(cx1 > cx0 && cy1 > cy0) {
        return None;
    }
    let [tl, tr, br, bl] = shape.radii.map(|c| c.map(f64::from));
    // radii of the center line: the outer ones less half the widths
    let half =
        |c: [f64; 2], wx: f64, wy: f64| [(c[0] - wx / 2.0).max(0.0), (c[1] - wy / 2.0).max(0.0)];
    let radii = [
        half(tl, wl, wt),
        half(tr, wr, wt),
        half(br, wr, wb),
        half(bl, wl, wb),
    ];
    let k = |v: f64| v * (1.0 - KAPPA);
    // each corner clockwise as a quarter ellipse (control points as in `path`), or `None`
    // when it is square
    let corner = |i: usize| -> Option<kurbo::CubicBez> {
        let [rx, ry] = radii[i];
        if rx <= 0.0 || ry <= 0.0 {
            return None;
        }
        let pts = match i {
            0 => [
                (cx0, cy0 + ry),
                (cx0, cy0 + k(ry)),
                (cx0 + k(rx), cy0),
                (cx0 + rx, cy0),
            ],
            1 => [
                (cx1 - rx, cy0),
                (cx1 - k(rx), cy0),
                (cx1, cy0 + k(ry)),
                (cx1, cy0 + ry),
            ],
            2 => [
                (cx1, cy1 - ry),
                (cx1, cy1 - k(ry)),
                (cx1 - k(rx), cy1),
                (cx1 - rx, cy1),
            ],
            _ => [
                (cx0 + rx, cy1),
                (cx0 + k(rx), cy1),
                (cx0, cy1 - k(ry)),
                (cx0, cy1 - ry),
            ],
        };
        Some(kurbo::CubicBez::new(pts[0], pts[1], pts[2], pts[3]))
    };
    let corners: [Option<(kurbo::CubicBez, kurbo::CubicBez)>; 4] =
        [0, 1, 2, 3].map(|i| corner(i).map(|c| c.subdivide()));
    // where a side meets a square corner: the center line's corner point, or the outer edge
    let square = |side: usize, end: bool| -> kurbo::Point {
        let at_corner = |px: f64, py: f64| kurbo::Point::new(px, py);
        match (side, end) {
            (0, false) => at_corner(if to_edge { x0 } else { cx0 }, cy0),
            (0, true) => at_corner(if to_edge { x1 } else { cx1 }, cy0),
            (1, false) => at_corner(cx1, if to_edge { y0 } else { cy0 }),
            (1, true) => at_corner(cx1, if to_edge { y1 } else { cy1 }),
            (2, false) => at_corner(if to_edge { x1 } else { cx1 }, cy1),
            (2, true) => at_corner(if to_edge { x0 } else { cx0 }, cy1),
            (_, false) => at_corner(cx0, if to_edge { y1 } else { cy1 }),
            (_, true) => at_corner(cx0, if to_edge { y0 } else { cy0 }),
        }
    };
    Some([0usize, 1, 2, 3].map(|side| {
        // the side starts in corner `side` and ends in the next one
        let (first, last) = (corners[side], corners[(side + 1) % 4]);
        let mut p = kurbo::BezPath::new();
        match first {
            Some((_, second_half)) => {
                p.move_to(second_half.p0);
                p.curve_to(second_half.p1, second_half.p2, second_half.p3);
            }
            None => p.move_to(square(side, false)),
        }
        match last {
            Some((first_half, _)) => {
                p.line_to(first_half.p0);
                p.curve_to(first_half.p1, first_half.p2, first_half.p3);
            }
            None => p.line_to(square(side, true)),
        }
        p
    }))
}

/// Draws a `dashed` or `dotted` border (spec 07 `border_style`) inside the ring between the
/// shape and its inner shape. Dashes are three times the side's width long with gaps of the
/// same length, dots are round with the side's width as diameter and twice that from center
/// to center; both are stretched slightly so every side starts and ends with a whole dash or
/// dot. Dashes run into square corners, so these are filled. Marks overlap where sides meet,
/// so they are drawn opaque and the color's alpha is applied once to the whole ring.
fn styled_border(
    ctx: &mut RenderContext,
    shape: Shape,
    widths: [f32; 4],
    color: Color,
    dotted: bool,
) {
    use kurbo::{ParamCurve as _, ParamCurveArclen as _};
    let mut ring = path(shape);
    ring.extend(path(inner(shape, widths)));
    ctx.set_paint(paint(color));
    let Some(sides) = side_lines(shape, widths, !dotted) else {
        ctx.set_fill_rule(Fill::EvenOdd);
        ctx.fill_path(&ring);
        return;
    };
    ctx.set_fill_rule(Fill::EvenOdd);
    ctx.push_layer(Some(&ring), None, Some(color[3]), None, None);
    ctx.set_paint(paint([color[0], color[1], color[2], 1.0]));
    ctx.set_fill_rule(Fill::NonZero);
    // a side that would need too many marks is stroked solid along its center line
    let solid_side = |ctx: &mut RenderContext, line: &kurbo::BezPath, w: f64| {
        ctx.set_stroke(kurbo::Stroke::new(w).with_caps(kurbo::Cap::Butt));
        ctx.stroke_path(line);
    };
    for (side, line) in sides.iter().enumerate() {
        let w = f64::from(widths[side]);
        if w <= 0.0 {
            continue;
        }
        let segments: Vec<kurbo::PathSeg> = line.segments().collect();
        let lengths: Vec<f64> = segments.iter().map(|s| s.arclen(ARCLEN_ACCURACY)).collect();
        let total: f64 = lengths.iter().sum();
        if !(total.is_finite() && total > 0.0) {
            continue;
        }
        if dotted {
            // dots centered on both ends, about two widths apart
            let gaps = (total / (2.0 * w)).round().max(1.0);
            if gaps > MAX_SIDE_MARKS {
                solid_side(ctx, line, w);
                continue;
            }
            let step = total / gaps;
            let mut dots = kurbo::BezPath::new();
            let mut at = 0.0;
            while at <= total + step / 2.0 {
                // the point `at` along the line
                let mut rest = at.min(total);
                let mut point = segments.last().map(kurbo::ParamCurve::end);
                for (seg, len) in segments.iter().zip(&lengths) {
                    if rest <= *len {
                        point = Some(seg.eval(seg.inv_arclen(rest, ARCLEN_ACCURACY)));
                        break;
                    }
                    rest -= len;
                }
                if let Some(c) = point {
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "positions are logical px, well inside f32"
                    )]
                    let dot = Shape {
                        rect: Rect {
                            x: (c.x - w / 2.0) as f32,
                            y: (c.y - w / 2.0) as f32,
                            width: widths[side],
                            height: widths[side],
                        },
                        radii: [[widths[side] / 2.0; 2]; 4],
                    };
                    dots.extend(path(dot));
                }
                at += step;
            }
            ctx.fill_path(&dots);
        } else {
            // whole dashes at both ends: n dashes and n - 1 gaps, stretched to fit
            let (dash, gap) = (3.0 * w, 3.0 * w);
            let n = ((total + gap) / (dash + gap)).round().max(1.0);
            if n > MAX_SIDE_MARKS {
                solid_side(ctx, line, w);
                continue;
            }
            let fit = total / (n * dash + (n - 1.0) * gap);
            let mut stroke = kurbo::Stroke::new(w).with_caps(kurbo::Cap::Butt);
            if n > 1.0 {
                stroke = stroke.with_dashes(0.0, [dash * fit, gap * fit]);
            }
            ctx.set_stroke(stroke);
            ctx.stroke_path(line);
        }
    }
    ctx.pop_layer();
}

/// Draws an image scaled into `dest`, cut to `clip` (spec 14.4).
fn draw_image(
    ctx: &mut RenderContext,
    cache: &mut ImageCache,
    image: &Image,
    dest: Rect,
    clip: Rect,
    smooth: bool,
    tint: Option<Color>,
) {
    let x0 = dest.x.max(clip.x);
    let y0 = dest.y.max(clip.y);
    let x1 = (dest.x + dest.width).min(clip.x + clip.width);
    let y1 = (dest.y + dest.height).min(clip.y + clip.height);
    if x1 <= x0 || y1 <= y0 || image.width == 0 || image.height == 0 {
        return;
    }
    let Some(pixmap) = cache.pixmap(image) else {
        return;
    };
    let brush = vello_cpu::Image {
        image: ImageSource::Pixmap(pixmap),
        sampler: ImageSampler {
            x_extend: Extend::Pad,
            y_extend: Extend::Pad,
            quality: if smooth {
                ImageQuality::Medium
            } else {
                ImageQuality::Low
            },
            alpha: 1.0,
        },
    };
    // image pixels to logical px: the brush is laid over `dest`
    let sx = f64::from(dest.width) / f64::from(image.width);
    let sy = f64::from(dest.height) / f64::from(image.height);
    ctx.set_paint_transform(
        Affine::translate((f64::from(dest.x), f64::from(dest.y)))
            * Affine::scale_non_uniform(sx, sy),
    );
    ctx.set_paint(brush);
    // spec 14.4: tint colors single-color icons, alpha = image alpha x tint alpha
    ctx.set_tint(tint.map(|c| Tint {
        color: paint(c),
        mode: TintMode::AlphaMask,
    }));
    ctx.set_fill_rule(Fill::NonZero);
    ctx.fill_rect(&kurbo::Rect::new(
        f64::from(x0),
        f64::from(y0),
        f64::from(x1),
        f64::from(y1),
    ));
    ctx.reset_tint();
    ctx.reset_paint_transform();
}

/// A baseline rounded to the physical pixel grid.
fn baseline(y: f32, scale: f64) -> f32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a scale factor is a small number"
    )]
    let scale = scale as f32;
    (y * scale).round() / scale
}

/// Premultiplied RGBA8 to straight alpha, rounding to nearest.
fn unpremultiply(premul: &[u8]) -> Vec<u8> {
    let mut out = premul.to_vec();
    for px in out.chunks_exact_mut(4) {
        // opaque pixels, most of a window, are the same premultiplied or not
        let a = px[3];
        if a == u8::MAX {
            continue;
        }
        if a == 0 {
            px.fill(0);
        } else {
            for c in &mut px[..3] {
                let v = (u32::from(*c) * 255 + u32::from(a) / 2) / u32::from(a);
                *c = u8::try_from(v.min(255)).unwrap_or(u8::MAX);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
