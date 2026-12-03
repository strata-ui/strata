//! Rendering (spec 14.8): draws a [`Scene`] into pixels. Today only the CPU renderer exists,
//! on `vello_cpu`; its types stay inside this module (architecture.md).
//!
//! The headless renderer is bit-exact (spec 14.8, 27.1): it uses the scalar code path of
//! `vello_cpu` on one thread, so the result does not depend on the CPU's SIMD features.

use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{self, Affine};
use vello_cpu::peniko::Fill;
use vello_cpu::{Level, Pixmap, RenderContext, RenderSettings, Resources};

use crate::scene::{Color, Item, Scene, Shape, inner};

/// Rendered pixels: sRGB, straight alpha, RGBA8, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Width in physical pixels.
    pub width: u16,
    /// Height in physical pixels.
    pub height: u16,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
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
    p.move_to((x0 + tl[0], y0));
    p.line_to((x1 - tr[0], y0));
    p.curve_to((x1 - k(tr[0]), y0), (x1, y0 + k(tr[1])), (x1, y0 + tr[1]));
    p.line_to((x1, y1 - br[1]));
    p.curve_to((x1, y1 - k(br[1])), (x1 - k(br[0]), y1), (x1 - br[0], y1));
    p.line_to((x0 + bl[0], y1));
    p.curve_to((x0 + k(bl[0]), y1), (x0, y1 - k(bl[1])), (x0, y1 - bl[1]));
    p.line_to((x0, y0 + tl[1]));
    p.curve_to((x0, y0 + k(tl[1])), (x0 + k(tl[0]), y0), (x0 + tl[0], y0));
    p.close_path();
    p
}

/// Renders `scene` at `scale` physical pixels per logical px into a `width` x `height` frame
/// cleared to `clear`. `exact` selects the bit-exact scalar path (headless).
pub fn render(
    scene: &Scene,
    width: u16,
    height: u16,
    scale: f32,
    clear: Color,
    exact: bool,
) -> Frame {
    let level = if exact {
        Level::fallback()
    } else {
        Level::try_detect().unwrap_or(Level::fallback())
    };
    let settings = RenderSettings {
        level,
        num_threads: 0,
    };
    let mut ctx = RenderContext::new_with(width, height, settings);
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
    for item in &scene.items {
        match item {
            Item::Fill(shape, color) => {
                ctx.set_fill_rule(Fill::NonZero);
                ctx.set_paint(paint(*color));
                ctx.fill_path(&path(*shape));
            }
            Item::Border(shape, widths, color) => {
                let mut ring = path(*shape);
                ring.extend(path(inner(*shape, *widths)));
                ctx.set_fill_rule(Fill::EvenOdd);
                ctx.set_paint(paint(*color));
                ctx.fill_path(&ring);
            }
            Item::Push { opacity, clip } => {
                let clip = clip.map(path);
                ctx.push_layer(clip.as_ref(), None, Some(*opacity), None, None);
                depth += 1;
            }
            Item::Glyphs { origin, runs } => {
                ctx.set_fill_rule(Fill::NonZero);
                for run in runs {
                    ctx.set_paint(paint(run.color));
                    // spec 11.7: baselines sit on physical pixels, x keeps subpixel positions
                    let glyphs = run.glyphs.iter().map(|g| vello_cpu::Glyph {
                        id: g.id,
                        x: origin[0] + g.x,
                        y: baseline(origin[1] + g.y, scale),
                    });
                    let mut builder = ctx
                        .glyph_run(&mut resources, &run.font.0)
                        .font_size(run.size)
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
        }
    }
    for _ in 0..depth {
        ctx.pop_layer();
    }
    ctx.flush();
    let mut target = Pixmap::new(width, height);
    ctx.render(&mut target, &mut resources);
    Frame {
        width,
        height,
        rgba: unpremultiply(target.data_as_u8_slice()),
    }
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
    let mut out = Vec::with_capacity(premul.len());
    for px in premul.chunks_exact(4) {
        let a = px[3];
        if a == 0 {
            out.extend([0, 0, 0, 0]);
        } else {
            let un = |c: u8| {
                let v = (u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a);
                u8::try_from(v.min(255)).unwrap_or(u8::MAX)
            };
            out.extend([un(px[0]), un(px[1]), un(px[2]), a]);
        }
    }
    out
}

#[cfg(test)]
mod tests;
