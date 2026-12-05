use std::collections::HashMap;

use super::*;
use crate::schema::{DefaultValue, PropertyInfo};

#[derive(Default)]
struct Tree {
    children: HashMap<u32, Vec<u32>>,
    props: HashMap<(u32, u16), [u32; 4]>,
    rects: HashMap<u32, Rect>,
    data: HashMap<(u32, u16), Vec<u8>>,
    paths: HashMap<u32, Arc<str>>,
}

impl Tree {
    fn node(&mut self, id: u32, rect: [f32; 4], children: &[u32]) -> &mut Self {
        let [x, y, width, height] = rect;
        self.rects.insert(
            id,
            Rect {
                x,
                y,
                width,
                height,
            },
        );
        self.children.insert(id, children.to_vec());
        self
    }

    fn set(&mut self, id: u32, p: u16, v: [f32; 4]) -> &mut Self {
        self.props.insert((id, p), v.map(f32::to_bits));
        self
    }

    fn set_u(&mut self, id: u32, p: u16, v: u32) -> &mut Self {
        self.props.insert((id, p), [v, 0, 0, 0]);
        self
    }

    fn set_data(&mut self, id: u32, p: u16, words: &[u32]) -> &mut Self {
        self.data.insert(
            (id, p),
            words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        );
        self
    }
}

impl Source for Tree {
    fn children(&self, id: u32) -> Vec<u32> {
        self.children.get(&id).cloned().unwrap_or_default()
    }

    fn fixed(&self, id: u32, p: u16) -> [u32; 4] {
        self.props.get(&(id, p)).copied().unwrap_or_else(|| {
            match PropertyInfo::get(p).map(|i| i.default) {
                Some(DefaultValue::Fixed(w)) => w,
                _ => [0; 4],
            }
        })
    }

    fn rect(&self, id: u32) -> Option<Rect> {
        self.rects.get(&id).copied()
    }

    fn content(&self, _: u32) -> Option<Rect> {
        None
    }

    fn glyphs(&self, _: u32, _: f32) -> Vec<GlyphRun> {
        Vec::new()
    }

    fn image(&self, _: u32) -> Option<Image> {
        None
    }

    fn bytes(&self, id: u32, p: u16) -> Vec<u8> {
        self.data.get(&(id, p)).cloned().unwrap_or_default()
    }

    fn resource_path(&self, id: u32) -> Option<Arc<str>> {
        self.paths.get(&id).cloned()
    }
}

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

#[test]
fn background_border_and_paint_order() {
    let mut t = Tree::default();
    t.node(1, [0.0, 0.0, 100.0, 100.0], &[2, 3])
        .node(2, [0.0, 0.0, 10.0, 10.0], &[])
        .node(3, [10.0, 0.0, 10.0, 10.0], &[]);
    t.set(2, prop::BACKGROUND_COLOR, RED)
        .set(2, prop::BORDER_WIDTH, [1.0; 4])
        .set(2, prop::BORDER_COLOR, BLUE)
        .set(3, prop::BACKGROUND_COLOR, BLUE)
        // z_index moves node 2 above node 3
        .set_u(2, prop::Z_INDEX, 1);
    let s = build(&t, 1);
    let kinds: Vec<&str> = s
        .items
        .iter()
        .map(|i| match i {
            Item::Fill(_, c) if *c == BLUE => "fill-blue",
            Item::Fill(..) => "fill-red",
            Item::Border(..) => "border",
            Item::Push { .. } => "push",
            Item::Effect(_) => "effect",
            Item::Pop => "pop",
            Item::Glyphs { .. } => "glyphs",
            Item::Image { .. } => "image",
            Item::PushTransform(_) => "push-transform",
            Item::PopTransform => "pop-transform",
            Item::Path(_) => "path",
            Item::Shadow { .. } => "shadow",
            Item::InsetShadow { .. } => "inset-shadow",
            Item::Paint { .. } => "paint",
            Item::StyledBorder { .. } => "styled-border",
        })
        .collect();
    assert_eq!(kinds, ["fill-blue", "fill-red", "border"]);
}

#[test]
fn opacity_and_clip_make_balanced_layers() {
    let mut t = Tree::default();
    t.node(1, [0.0, 0.0, 100.0, 100.0], &[2])
        .node(2, [0.0, 0.0, 50.0, 50.0], &[3])
        .node(3, [0.0, 0.0, 80.0, 80.0], &[]);
    t.set(2, prop::OPACITY, [0.5, 0.0, 0.0, 0.0])
        .set_u(2, prop::OVERFLOW, overflow::CLIP)
        .set(2, prop::BORDER_WIDTH, [5.0; 4])
        .set(3, prop::BACKGROUND_COLOR, RED);
    let s = build(&t, 1);
    let clip = Shape {
        rect: Rect {
            x: 5.0,
            y: 5.0,
            width: 40.0,
            height: 40.0,
        },
        radii: [[0.0; 2]; 4],
        smoothing: 0.0,
    };
    assert_eq!(
        s.items,
        [
            Item::Push {
                opacity: 0.5,
                clip: None
            },
            Item::Push {
                opacity: 1.0,
                clip: Some(clip)
            },
            Item::Fill(
                Shape {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 80.0,
                        height: 80.0
                    },
                    radii: [[0.0; 2]; 4],
                    smoothing: 0.0
                },
                RED
            ),
            Item::Pop,
            Item::Pop,
        ]
    );
}

#[test]
fn invisible_and_unplaced_subtrees_draw_nothing() {
    let mut t = Tree::default();
    t.node(1, [0.0, 0.0, 100.0, 100.0], &[2, 4])
        .node(2, [0.0, 0.0, 10.0, 10.0], &[3])
        .node(3, [0.0, 0.0, 10.0, 10.0], &[]);
    t.children.insert(4, Vec::new());
    t.set_u(2, prop::VISIBLE, 0)
        .set(3, prop::BACKGROUND_COLOR, RED)
        .set(4, prop::BACKGROUND_COLOR, RED);
    assert!(build(&t, 1).items.is_empty());
}

#[test]
fn radii_shrink_together_when_they_overlap() {
    let r = Rect {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 100.0,
    };
    let bits = |v: [f32; 4]| v.map(f32::to_bits);
    assert_eq!(
        bits(fit_radii(r, [10.0, 10.0, 0.0, 0.0])),
        bits([5.0, 5.0, 0.0, 0.0])
    );
    assert_eq!(bits(fit_radii(r, [2.0; 4])), bits([2.0; 4]));
}

#[test]
fn inner_corners_shrink_per_axis() {
    let shape = Shape {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: 50.0,
            height: 50.0,
        },
        radii: [[10.0; 2]; 4],
        smoothing: 0.0,
    };
    let i = inner(shape, [2.0, 0.0, 0.0, 8.0]);
    let bits = |v: [f32; 2]| v.map(f32::to_bits);
    assert_eq!(
        bits(i.radii[0]),
        bits([2.0, 8.0]),
        "elliptical top-left corner"
    );
    assert_eq!(bits(i.radii[2]), bits([10.0, 10.0]));
}

#[test]
fn sine_and_cosine_are_exact_at_right_angles_and_close_elsewhere() {
    for (deg, want) in [
        (0.0, (0.0, 1.0)),
        (90.0, (1.0, 0.0)),
        (180.0, (0.0, -1.0)),
        (270.0, (-1.0, 0.0)),
        (-90.0, (-1.0, 0.0)),
        (450.0, (1.0, 0.0)),
    ] {
        let (s, c) = sin_cos_deg(deg);
        // exactly, up to the sign of zero
        let exact = |a: f64, b: f64| (a - b).abs().to_bits() == 0;
        assert!(exact(s, want.0) && exact(c, want.1), "{deg}: {s} {c}");
    }
    let mut deg = -720.0;
    while deg < 720.0 {
        let (s, c) = sin_cos_deg(deg);
        let rad = f64::to_radians(deg);
        assert!((s - rad.sin()).abs() < 1e-12, "sin {deg}");
        assert!((c - rad.cos()).abs() < 1e-12, "cos {deg}");
        deg += 7.3;
    }
}

fn bits(p: [f32; 2]) -> [u32; 2] {
    p.map(f32::to_bits)
}

#[test]
fn transforms_compose_around_the_origin_and_invert() {
    let rect = Rect {
        x: 10.0,
        y: 20.0,
        width: 20.0,
        height: 40.0,
    };
    let words = |translate: [f32; 2], rotate: f32, scale: [f32; 2]| {
        move |p: u16| match p {
            prop::TRANSLATE => [translate[0].to_bits(), translate[1].to_bits(), 0, 0],
            prop::ROTATE => [rotate.to_bits(), 0, 0, 0],
            prop::SCALE => [scale[0].to_bits(), scale[1].to_bits(), 0, 0],
            prop::TRANSFORM_ORIGIN => [0.5f32.to_bits(), 0.5f32.to_bits(), 0, 0],
            _ => [0; 4],
        }
    };
    assert_eq!(transform(rect, words([0.0, 0.0], 0.0, [1.0, 1.0])), None);
    // the center (20, 40) stays put under rotation and scale, then moves by the translation
    let m = transform(rect, words([5.0, -5.0], 90.0, [2.0, 3.0])).unwrap();
    assert_eq!(bits(apply(m, [20.0, 40.0])), bits([25.0, 35.0]));
    // a point 1 px right of the center: scaled to 2 px, turned clockwise to 2 px below
    assert_eq!(bits(apply(m, [21.0, 40.0])), bits([25.0, 37.0]));
    let inverse = invert(m).unwrap();
    assert_eq!(bits(apply(inverse, [25.0, 37.0])), bits([21.0, 40.0]));
    // scale 0 collapses the plane: nothing to invert
    let flat = transform(rect, words([0.0, 0.0], 0.0, [0.0, 0.0])).unwrap();
    assert_eq!(invert(flat), None);
}

#[test]
fn spread_keeps_square_corners_square_and_outlines_follow_the_corners() {
    // CSS Backgrounds 3, 7.1.1
    assert_eq!(spread_radius(0.0, 10.0).to_bits(), 0.0f32.to_bits());
    assert_eq!(spread_radius(12.0, 10.0).to_bits(), 22.0f32.to_bits());
    assert_eq!(spread_radius(5.0, -8.0).to_bits(), 0.0f32.to_bits());
    let r = spread_radius(5.0, 10.0);
    assert!(r > 5.0 && r < 15.0, "{r}");
    let shape = Shape {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        },
        radii: [[0.0; 2], [3.0; 2], [0.0; 2], [0.0; 2]],
        smoothing: 0.0,
    };
    let Some(Item::Border(ring, widths, _)) = outline(shape, 2.0, 1.0, [1.0; 4]) else {
        panic!("no outline");
    };
    assert_eq!(widths.map(f32::to_bits), [2.0f32.to_bits(); 4]);
    assert_eq!(ring.radii[0].map(f32::to_bits), [0.0f32.to_bits(); 2]);
    assert_eq!(ring.radii[1].map(f32::to_bits), [6.0f32.to_bits(); 2]);
}

/// A `PaintList` entry: kind, size, opacity and the body words.
fn entry(kind: u32, opacity: f32, body: &[u32]) -> Vec<u32> {
    let size = u32::try_from(12 + body.len() * 4).unwrap_or(0);
    let mut out = vec![kind, size, opacity.to_bits()];
    out.extend(body);
    out
}

/// Gradient stops as words: count, then position and color each.
fn stops(list: &[(f32, [f32; 4])]) -> Vec<u32> {
    let mut out = vec![u32::try_from(list.len()).unwrap_or(0)];
    for (at, c) in list {
        out.push(at.to_bits());
        out.extend(c.map(f32::to_bits));
    }
    out
}

fn paint_list(entries: &[Vec<u32>]) -> Vec<u32> {
    let mut out = vec![u32::try_from(entries.len()).unwrap_or(0)];
    for e in entries {
        out.extend(e);
    }
    out
}

#[test]
fn paint_lists_draw_bottom_to_top_with_css_geometry() {
    let mut t = Tree::default();
    t.node(1, [10.0, 20.0, 40.0, 20.0], &[]);
    let mut linear = vec![90.0f32.to_bits()];
    linear.extend(stops(&[(0.0, RED), (1.0, BLUE)]));
    // radius 0: the last color everywhere
    let mut radial = [0.5f32, 0.5, 0.0, 0.5].map(f32::to_bits).to_vec();
    radial.extend(stops(&[(0.0, RED), (1.0, BLUE)]));
    // one stop: that color, positions held to 0..1
    let mut conic = [0.5f32, 0.5, 0.0].map(f32::to_bits).to_vec();
    conic.extend(stops(&[(2.0, RED)]));
    let list = paint_list(&[
        entry(0, 0.5, &BLUE.map(f32::to_bits)),
        entry(1, 1.0, &linear),
        entry(2, 1.0, &radial),
        entry(3, 1.0, &conic),
        // an image that is not ready and a transparent entry draw nothing
        entry(4, 1.0, &[7, 0, 0, 0, 0]),
        entry(0, 0.0, &RED.map(f32::to_bits)),
    ]);
    t.set(1, prop::BACKGROUND_COLOR, RED)
        .set_data(1, prop::BACKGROUND, &list);
    let s = build(&t, 1);
    let paints: Vec<(&Paint, f32)> = s
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Paint { paint, opacity, .. } => Some((paint.as_ref(), *opacity)),
            _ => None,
        })
        .collect();
    assert!(matches!(s.items[0], Item::Fill(_, c) if c == RED));
    assert_eq!(paints.len(), 4);
    assert_eq!(paints[0], (&Paint::Solid(BLUE), 0.5));
    // 90 degrees: across the width through the center
    let Paint::Linear { start, end, .. } = paints[1].0 else {
        panic!("not linear: {:?}", paints[1]);
    };
    assert_eq!((*start, *end), ([10.0, 30.0], [50.0, 30.0]));
    assert_eq!(paints[2].0, &Paint::Solid(BLUE));
    let Paint::Conic { transform, stops } = paints[3].0 else {
        panic!("not conic: {:?}", paints[3]);
    };
    assert_eq!(stops, &vec![(0.0, RED), (1.0, RED)]);
    // 0 degrees is the top: the turn from the right is rotated back a quarter
    let want = [0.0, -1.0, 1.0, 0.0, 30.0, 30.0];
    assert!(
        transform
            .iter()
            .zip(want)
            .all(|(v, w)| (v - w).abs() < 1e-9),
        "{transform:?}"
    );
}

#[test]
fn inner_shadows_lie_between_paints_and_border() {
    let mut t = Tree::default();
    t.node(1, [0.0, 0.0, 20.0, 20.0], &[]);
    let mut shadows = vec![2];
    for (dx, inset) in [(1.0f32, 1u32), (2.0, 0)] {
        shadows.extend([dx, 0.0, 4.0, 1.0].map(f32::to_bits));
        shadows.extend(RED.map(f32::to_bits));
        shadows.extend([inset, 0]);
    }
    t.set(1, prop::BORDER_WIDTH, [2.0; 4])
        .set(1, prop::BORDER_COLOR, BLUE)
        .set_u(1, prop::BORDER_STYLE, border_style::DOTTED)
        .set_data(1, prop::BOX_SHADOW, &shadows)
        .set_data(
            1,
            prop::BACKGROUND,
            &paint_list(&[entry(0, 1.0, &BLUE.map(f32::to_bits))]),
        );
    let s = build(&t, 1);
    assert!(matches!(s.items[0], Item::Shadow { .. }));
    assert!(matches!(s.items[1], Item::Paint { .. }));
    let Item::InsetShadow {
        clip,
        rect,
        std_dev,
        ..
    } = &s.items[2]
    else {
        panic!("no inner shadow: {:?}", s.items);
    };
    // inside the border, the hole moved by the offset and shrunk by the spread
    assert_eq!(
        clip.rect,
        Rect {
            x: 2.0,
            y: 2.0,
            width: 16.0,
            height: 16.0
        }
    );
    assert_eq!(
        *rect,
        Rect {
            x: 4.0,
            y: 3.0,
            width: 14.0,
            height: 14.0
        }
    );
    assert!((std_dev - 2.0).abs() < f32::EPSILON);
    assert!(matches!(
        s.items[3],
        Item::StyledBorder { dotted: true, .. }
    ));
    assert_eq!(s.items.len(), 4);
}

#[test]
fn effects_make_one_layer_that_carries_the_opacity() {
    let mut t = Tree::default();
    t.node(1, [0.0, 0.0, 100.0, 100.0], &[2])
        .node(2, [10.0, 20.0, 50.0, 50.0], &[3])
        .node(3, [10.0, 20.0, 10.0, 10.0], &[]);
    t.set(2, prop::OPACITY, [0.5, 0.0, 0.0, 0.0])
        .set(2, prop::BLUR, [3.0, 0.0, 0.0, 0.0])
        .set_u(2, prop::BLEND_MODE, blend_mode::MULTIPLY)
        .set_u(2, prop::CLIP_PATH, 7)
        .set(3, prop::BACKGROUND_COLOR, RED);
    t.paths.insert(7, Arc::from("M0 0L10 0L0 10Z"));
    let s = build(&t, 1);
    assert_eq!(s.items.len(), 3, "{:?}", s.items);
    assert_eq!(
        s.items[0],
        Item::Effect(Box::new(Effect {
            opacity: 0.5,
            blur: 3.0,
            blend: blend_mode::MULTIPLY,
            clip: Some((Arc::from("M0 0L10 0L0 10Z"), [10.0, 20.0])),
            mask: None,
        }))
    );
    assert!(matches!(s.items[1], Item::Fill(..)));
    assert_eq!(s.items[2], Item::Pop);
}

#[test]
fn effects_that_change_nothing_make_no_layer() {
    let mut t = Tree::default();
    t.node(1, [0.0, 0.0, 100.0, 100.0], &[2])
        .node(2, [0.0, 0.0, 50.0, 50.0], &[]);
    // a clip path and a mask that are not ready count as resource 0 (spec 05.6); a negative
    // or NaN blur is none
    t.set(2, prop::BACKGROUND_COLOR, RED)
        .set_u(2, prop::CLIP_PATH, 7)
        .set_u(2, prop::MASK, 8)
        .set(2, prop::BLUR, [f32::NAN, 0.0, 0.0, 0.0]);
    assert_eq!(build(&t, 1).items.len(), 1);
    t.set(2, prop::BLUR, [-2.0, 0.0, 0.0, 0.0]);
    assert_eq!(build(&t, 1).items.len(), 1);
}

#[test]
fn corner_smoothing_reaches_the_shape_its_inner_shape_and_shadows() {
    let mut t = Tree::default();
    t.node(1, [0.0, 0.0, 100.0, 100.0], &[2])
        .node(2, [0.0, 0.0, 50.0, 50.0], &[]);
    t.set(2, prop::BACKGROUND_COLOR, RED)
        .set(2, prop::CORNER_RADIUS, [8.0; 4])
        .set(2, prop::CORNER_SMOOTHING, [0.6, 0.0, 0.0, 0.0])
        .set_u(2, prop::OVERFLOW, overflow::CLIP)
        .set_data(
            2,
            prop::BOX_SHADOW,
            &[
                1,
                0,
                0,
                4.0f32.to_bits(),
                0,
                0,
                0,
                0,
                1.0f32.to_bits(),
                0,
                0,
            ],
        );
    let s = build(&t, 1);
    assert!(
        matches!(s.items[0], Item::Shadow { smoothing, .. } if smoothing.to_bits() == 0.6f32.to_bits()),
        "{:?}",
        s.items
    );
    assert!(
        matches!(s.items[1], Item::Fill(shape, _) if shape.smoothing.to_bits() == 0.6f32.to_bits())
    );
    assert!(
        matches!(s.items[2], Item::Push { clip: Some(shape), .. } if shape.smoothing.to_bits() == 0.6f32.to_bits())
    );
    // held to 0..1
    t.set(2, prop::CORNER_SMOOTHING, [3.0, 0.0, 0.0, 0.0]);
    assert!(
        matches!(build(&t, 1).items[1], Item::Fill(shape, _) if shape.smoothing.to_bits() == 1.0f32.to_bits())
    );
    t.set(2, prop::CORNER_SMOOTHING, [f32::NAN, 0.0, 0.0, 0.0]);
    assert!(
        matches!(build(&t, 1).items[1], Item::Fill(shape, _) if shape.smoothing.to_bits() == 0)
    );
    // square corners cannot be smoothed: the shadow is a plain blurred rectangle
    t.set(2, prop::CORNER_SMOOTHING, [0.6, 0.0, 0.0, 0.0])
        .set(2, prop::CORNER_RADIUS, [0.0; 4]);
    assert!(
        matches!(build(&t, 1).items[0], Item::Shadow { smoothing, .. } if smoothing.to_bits() == 0)
    );
}
