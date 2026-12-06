//! Scene (spec 14.1, 14.2, 11.8): turns the laid-out node tree of one window into a flat list
//! of drawing operations in paint order. The renderers draw this list; they never look at
//! nodes or properties.

use crate::layout::Rect;
use crate::resource::Image;
use crate::schema::enums::overflow;
use crate::schema::enums::{image_rendering, object_fit};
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
}

/// A straight-alpha sRGB color (spec 04.3).
pub type Color = [f32; 4];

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
    /// Draw glyph runs whose positions are relative to `origin` (spec 14.1 step 8).
    Glyphs {
        /// Top left of the content box.
        origin: [f32; 2],
        /// The runs.
        runs: Vec<GlyphRun>,
    },
}

/// The drawing operations of one window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// Operations in paint order.
    pub items: Vec<Item>,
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
        Node(u32),
        Pop,
    }
    let mut items = Vec::new();
    let mut stack = vec![Step::Node(root)];
    while let Some(step) = stack.pop() {
        let id = match step {
            Step::Pop => {
                items.push(Item::Pop);
                continue;
            }
            Step::Node(id) => id,
        };
        // display none and nodes outside the window have no rectangle (spec 11.2)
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
        let layered = opacity < 1.0;
        if layered {
            items.push(Item::Push {
                opacity,
                clip: None,
            });
        }
        // spec 14.1 steps 3 and 7; shadows, materials, paints and outlines come later
        let background = color(src.fixed(id, prop::BACKGROUND_COLOR));
        if background[3] > 0.0 {
            items.push(Item::Fill(shape, background));
        }
        let widths = non_negative(src.fixed(id, prop::BORDER_WIDTH));
        let border = color(src.fixed(id, prop::BORDER_COLOR));
        if border[3] > 0.0 && widths.iter().any(|w| *w > 0.0) {
            items.push(Item::Border(shape, widths, border));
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
        if let Some(content) = src.content(id) {
            let runs = src.glyphs(id, content.width);
            if !runs.is_empty() {
                items.push(Item::Glyphs {
                    origin: [content.x, content.y],
                    runs,
                });
            }
        }
        // spec 14.1 step 9: children, clipped to the inner border edge with overflow clip
        let clipped = src.fixed(id, prop::OVERFLOW)[0] == overflow::CLIP;
        if layered {
            stack.push(Step::Pop);
        }
        if clipped {
            items.push(Item::Push {
                opacity: 1.0,
                clip: Some(inner(shape, widths)),
            });
            stack.push(Step::Pop);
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
        stack.extend(kids.into_iter().rev().map(|(_, c)| Step::Node(c)));
    }
    Scene { items }
}

#[cfg(test)]
mod tests;
