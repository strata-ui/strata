//! Canvas drawing (spec 14.7): a `canvas` node's `canvas_image` and `draw_list`.

use vello_cpu::kurbo::{self, Affine};
use vello_cpu::peniko::{Extend, Fill, ImageQuality, ImageSampler};
use vello_cpu::{ImageSource, RenderContext, Resources};

use super::{ImageCache, draw_glyphs, draw_image, fill_paint, paint, path};
use crate::layout::Rect;
use crate::parser::draw_list::DrawOp;
use crate::resource::Image;
use crate::scene::{CanvasDraw, CanvasOp, Shape};

/// Accuracy of arcs of a canvas path, in canvas px.
const ARC_TOLERANCE: f64 = 0.01;

/// Largest magnitude of a linear coefficient of a canvas's compound transform (rule N6: the
/// rasterizer divides curves, round caps and joins into a number of pieces that grows with
/// the scale, and each `TRANSFORM` entry is bounded but their product is not). A transform
/// beyond it draws nothing, as one that collapses the plane.
const MAX_SCALE: f64 = 1.0e6;

/// The current path of a canvas (spec 14.7) with its current point. A segment without a
/// subpath starts one at its first point, as the HTML canvas does, so kurbo always sees a
/// `MoveTo` first.
#[derive(Default)]
struct Pen {
    path: kurbo::BezPath,
    start: Option<kurbo::Point>,
    current: Option<kurbo::Point>,
}

fn point(x: f32, y: f32) -> kurbo::Point {
    kurbo::Point::new(f64::from(x), f64::from(y))
}

impl Pen {
    fn move_to(&mut self, p: kurbo::Point) {
        self.path.move_to(p);
        self.start = Some(p);
        self.current = Some(p);
    }

    /// Starts a subpath at `p` unless there is a current point.
    fn ensure(&mut self, p: kurbo::Point) {
        if self.current.is_none() {
            self.move_to(p);
        }
    }

    /// Adds a closed outline that begins at its first point.
    fn shape(&mut self, outline: kurbo::BezPath) {
        let first = outline.elements().first().and_then(|e| match e {
            kurbo::PathEl::MoveTo(p) => Some(*p),
            _ => None,
        });
        self.path.extend(outline);
        self.start = first;
        self.current = first;
    }

    fn add(&mut self, op: &DrawOp) {
        match *op {
            DrawOp::BeginPath => *self = Self::default(),
            DrawOp::MoveTo([x, y]) => self.move_to(point(x, y)),
            DrawOp::LineTo([x, y]) => {
                let p = point(x, y);
                self.ensure(p);
                self.path.line_to(p);
                self.current = Some(p);
            }
            DrawOp::QuadTo([cx, cy, x, y]) => {
                self.ensure(point(cx, cy));
                self.path.quad_to(point(cx, cy), point(x, y));
                self.current = Some(point(x, y));
            }
            DrawOp::CubicTo([ax, ay, bx, by, x, y]) => {
                self.ensure(point(ax, ay));
                self.path
                    .curve_to(point(ax, ay), point(bx, by), point(x, y));
                self.current = Some(point(x, y));
            }
            DrawOp::ArcTo {
                radii,
                rotation,
                large,
                sweep,
                to,
            } => {
                let to = point(to[0], to[1]);
                self.ensure(to);
                let from = self.current.unwrap_or(to);
                let arc = kurbo::SvgArc {
                    from,
                    to,
                    radii: kurbo::Vec2::new(f64::from(radii[0]), f64::from(radii[1])),
                    x_rotation: f64::from(rotation).to_radians(),
                    large_arc: large,
                    sweep,
                };
                // the decoder bounds the numbers, so the arc has few curves
                match kurbo::Arc::from_svg_arc(&arc) {
                    Some(arc) => self.path.extend(arc.append_iter(ARC_TOLERANCE)),
                    None => self.path.line_to(to),
                }
                self.current = Some(to);
            }
            DrawOp::Close => {
                if self.current.is_some() {
                    self.path.close_path();
                    self.current = self.start;
                }
            }
            DrawOp::Rect([x, y, w, h]) => {
                let mut outline = kurbo::BezPath::new();
                outline.move_to(point(x, y));
                outline.line_to(point(x + w, y));
                outline.line_to(point(x + w, y + h));
                outline.line_to(point(x, y + h));
                outline.close_path();
                self.shape(outline);
            }
            DrawOp::RoundedRect([x, y, w, h, tl, tr, br, bl]) => {
                let rect = Rect {
                    x: x.min(x + w),
                    y: y.min(y + h),
                    width: w.abs(),
                    height: h.abs(),
                };
                let radii = crate::scene::fit_radii(rect, [tl, tr, br, bl]).map(|r| [r, r]);
                self.shape(path(Shape { rect, radii }));
            }
            DrawOp::Ellipse([cx, cy, rx, ry]) => {
                let rect = Rect {
                    x: cx - rx,
                    y: cy - ry,
                    width: 2.0 * rx,
                    height: 2.0 * ry,
                };
                self.shape(path(Shape {
                    rect,
                    radii: [[rx, ry]; 4],
                }));
            }
            _ => {}
        }
    }
}

/// What `SAVE` keeps of a canvas (spec 14.7): the transform, the opacity and how many clip
/// layers this level pushed.
#[derive(Clone, Copy)]
struct CanvasState {
    m: Affine,
    opacity: f32,
    clips: usize,
}

fn rule(even_odd: bool) -> Fill {
    if even_odd {
        Fill::EvenOdd
    } else {
        Fill::NonZero
    }
}

/// Draws a canvas (spec 14.7): `canvas_image` stretched over the content box, then the
/// commands with their coordinates counted from its top left, all clipped to it.
pub(super) fn draw(
    ctx: &mut RenderContext,
    cache: &mut ImageCache,
    resources: &mut Resources,
    canvas: &CanvasDraw,
    outer: Affine,
) {
    let area = canvas.content;
    let (x0, y0) = (f64::from(area.x), f64::from(area.y));
    let content = kurbo::Rect::new(
        x0,
        y0,
        x0 + f64::from(area.width),
        y0 + f64::from(area.height),
    );
    ctx.set_transform(outer);
    ctx.set_fill_rule(Fill::NonZero);
    ctx.push_clip_layer(&kurbo::Shape::to_path(&content, 0.1));
    if let Some(image) = &canvas.image {
        draw_image(ctx, cache, image, area, area, true, None);
    }
    let origin = outer * Affine::translate((x0, y0));
    let mut stack = vec![CanvasState {
        m: Affine::IDENTITY,
        opacity: 1.0,
        clips: 0,
    }];
    let mut pen = Pen::default();
    for op in &canvas.ops {
        let Some(state) = stack.last().copied() else {
            break;
        };
        let m = origin * state.m;
        // a transform that collapses the plane, overflowed or scales beyond MAX_SCALE draws
        // nothing
        let linear = &state.m.as_coeffs()[..4];
        let usable = m.determinant() != 0.0
            && m.determinant().is_finite()
            && m.as_coeffs().iter().all(|v| v.is_finite())
            && linear.iter().all(|v| v.abs() <= MAX_SCALE);
        let drawn = usable && !pen.path.elements().is_empty();
        match op {
            CanvasOp::Draw(d) => match *d {
                DrawOp::Fill { color, even_odd } if drawn => {
                    ctx.set_transform(m);
                    ctx.set_fill_rule(rule(even_odd));
                    ctx.set_paint(paint([
                        color[0],
                        color[1],
                        color[2],
                        color[3] * state.opacity,
                    ]));
                    ctx.fill_path(&pen.path);
                }
                DrawOp::Stroke {
                    color,
                    width,
                    cap,
                    join,
                    miter_limit,
                } if drawn && width > 0.0 => {
                    use crate::schema::enums::{stroke_cap, stroke_join};
                    let stroke = kurbo::Stroke::new(f64::from(width))
                        .with_caps(match cap {
                            stroke_cap::ROUND => kurbo::Cap::Round,
                            stroke_cap::SQUARE => kurbo::Cap::Square,
                            _ => kurbo::Cap::Butt,
                        })
                        .with_join(match join {
                            stroke_join::ROUND => kurbo::Join::Round,
                            stroke_join::BEVEL => kurbo::Join::Bevel,
                            _ => kurbo::Join::Miter,
                        })
                        .with_miter_limit(f64::from(miter_limit));
                    ctx.set_transform(m);
                    ctx.set_stroke(stroke);
                    ctx.set_paint(paint([
                        color[0],
                        color[1],
                        color[2],
                        color[3] * state.opacity,
                    ]));
                    ctx.stroke_path(&pen.path);
                }
                DrawOp::Save => stack.push(CanvasState { clips: 0, ..state }),
                DrawOp::Restore => {
                    if stack.len() > 1
                        && let Some(done) = stack.pop()
                    {
                        for _ in 0..done.clips {
                            ctx.pop_layer();
                        }
                    }
                }
                DrawOp::Transform(v) => {
                    if let Some(top) = stack.last_mut() {
                        top.m = state.m * Affine::new(v.map(f64::from));
                    }
                }
                DrawOp::Clip { even_odd } => {
                    // a clip under a collapsed transform leaves nothing visible
                    ctx.set_transform(if usable { m } else { outer });
                    ctx.set_fill_rule(rule(even_odd));
                    if usable {
                        ctx.push_clip_layer(&pen.path);
                    } else {
                        ctx.push_clip_layer(&kurbo::BezPath::new());
                    }
                    if let Some(top) = stack.last_mut() {
                        top.clips += 1;
                    }
                }
                DrawOp::SetOpacity(o) => {
                    if let Some(top) = stack.last_mut() {
                        top.opacity = o;
                    }
                }
                _ => pen.add(d),
            },
            CanvasOp::FillPaint {
                paint: fill,
                opacity,
                even_odd,
            } if drawn => {
                ctx.set_transform(m);
                ctx.set_fill_rule(rule(*even_odd));
                fill_paint(ctx, cache, &pen.path, fill, opacity * state.opacity);
            }
            CanvasOp::Image {
                image,
                rect,
                opacity,
            } if usable => {
                ctx.set_transform(m);
                canvas_image(ctx, cache, image, *rect, opacity * state.opacity);
            }
            CanvasOp::Text { origin, runs } if usable => {
                ctx.set_transform(m);
                draw_glyphs(ctx, resources, *origin, runs, None, state.opacity);
            }
            _ => {}
        }
    }
    let open: usize = stack.iter().map(|s| s.clips).sum();
    for _ in 0..open {
        ctx.pop_layer();
    }
    ctx.pop_layer();
}

/// A canvas's `IMAGE` command: the image stretched into x, y, w, h, its alpha times `alpha`.
fn canvas_image(
    ctx: &mut RenderContext,
    cache: &mut ImageCache,
    image: &Image,
    rect: [f32; 4],
    alpha: f32,
) {
    let [x, y, w, h] = rect.map(f64::from);
    if w <= 0.0 || h <= 0.0 || image.width == 0 || image.height == 0 || alpha <= 0.0 {
        return;
    }
    let Some(pixmap) = cache.pixmap(image) else {
        return;
    };
    ctx.set_paint(vello_cpu::Image {
        image: ImageSource::Pixmap(pixmap),
        sampler: ImageSampler {
            x_extend: Extend::Pad,
            y_extend: Extend::Pad,
            quality: ImageQuality::Medium,
            alpha,
        },
    });
    ctx.set_paint_transform(
        Affine::translate((x, y))
            * Affine::scale_non_uniform(w / f64::from(image.width), h / f64::from(image.height)),
    );
    ctx.set_fill_rule(Fill::NonZero);
    ctx.fill_rect(&kurbo::Rect::new(x, y, x + w, y + h));
    ctx.reset_paint_transform();
}
