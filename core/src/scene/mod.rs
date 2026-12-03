//! Scene (spec 14.1, 14.2, 11.8): turns the laid-out node tree of one window into a flat list
//! of drawing operations in paint order. The renderers draw this list; they never look at
//! nodes or properties.

use crate::layout::Rect;
use crate::schema::enums::overflow;
use crate::schema::prop;

/// What the scene reads from the node tree; implemented by the context.
pub trait Source {
    /// Children in tree order.
    fn children(&self, id: u32) -> Vec<u32>;
    /// Effective value of a fixed-size property.
    fn fixed(&self, id: u32, prop: u16) -> [u32; 4];
    /// Snapped border box in window coordinates; `None` when the node is not laid out.
    fn rect(&self, id: u32) -> Option<Rect>;
}

/// A straight-alpha sRGB color (spec 04.3).
pub type Color = [f32; 4];

/// A rounded rectangle: border box and radii top-left, top-right, bottom-right, bottom-left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// The rectangle.
    pub rect: Rect,
    /// Corner radii, already limited to what fits (CSS corner overlap rule).
    pub radii: [f32; 4],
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
fn fit_radii(rect: Rect, radii: [f32; 4]) -> [f32; 4] {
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

/// The shape inside a border: the rectangle shrinks by the widths, each radius by the larger
/// of its two adjacent widths.
pub fn inner(shape: Shape, widths: [f32; 4]) -> Shape {
    let [top, right, bottom, left] = widths;
    let r = shape.rect;
    let [tl, tr, br, bl] = shape.radii;
    Shape {
        rect: Rect {
            x: r.x + left,
            y: r.y + top,
            width: (r.width - left - right).max(0.0),
            height: (r.height - top - bottom).max(0.0),
        },
        radii: [
            (tl - top.max(left)).max(0.0),
            (tr - top.max(right)).max(0.0),
            (br - bottom.max(right)).max(0.0),
            (bl - bottom.max(left)).max(0.0),
        ],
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
            radii: fit_radii(rect, non_negative(src.fixed(id, prop::CORNER_RADIUS))),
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
