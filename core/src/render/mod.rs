//! Rendering (spec 14.8): draws a [`Scene`] into pixels. Today only the CPU renderer exists,
//! on `vello_cpu`; its types stay inside this module (architecture.md).
//!
//! The headless renderer is bit-exact (spec 14.8, 27.1): it uses the scalar code path of
//! `vello_cpu` on one thread, so the result does not depend on the CPU's SIMD features.

use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{self, Affine, Shape as _};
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

/// Curve flattening tolerance in physical pixels.
const TOLERANCE: f64 = 0.1;

fn paint(c: Color) -> AlphaColor<Srgb> {
    AlphaColor::new(c)
}

fn path(shape: Shape) -> kurbo::BezPath {
    let r = shape.rect;
    let [tl, tr, br, bl] = shape.radii.map(f64::from);
    let rect = kurbo::Rect::new(
        f64::from(r.x),
        f64::from(r.y),
        f64::from(r.x + r.width),
        f64::from(r.y + r.height),
    );
    kurbo::RoundedRect::from_rect(rect, kurbo::RoundedRectRadii::new(tl, tr, br, bl))
        .to_path(TOLERANCE)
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
    ctx.render(&mut target, &mut Resources::new());
    Frame {
        width,
        height,
        rgba: unpremultiply(target.data_as_u8_slice()),
    }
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
