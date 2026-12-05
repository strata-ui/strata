use super::*;
use crate::parser::draw_list::DrawOp;
use crate::scene::{CanvasDraw, CanvasOp};

/// Renders on the exact path with a fresh image cache.
fn draw(scene: &Scene, width: u16, height: u16, scale: f32, clear: Color) -> Frame {
    let target = Target {
        width,
        height,
        scale,
        clear,
        exact: true,
    };
    render(scene, target, &mut ImageCache::default())
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Shape {
    Shape {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        radii: [[0.0; 2]; 4],
    }
}

fn px(f: &Frame, x: usize, y: usize) -> [u8; 4] {
    let at = (y * usize::from(f.width) + x) * 4;
    let p = f.premultiplied();
    unpremultiply(&p[at..at + 4]).try_into().unwrap_or_default()
}

#[test]
fn pixel_aligned_edges_are_sharp() {
    let scene = Scene {
        items: vec![Item::Fill(rect(2.0, 2.0, 4.0, 4.0), [1.0, 0.0, 0.0, 1.0])],
    };
    let f = draw(&scene, 8, 8, 1.0, [1.0, 1.0, 1.0, 1.0]);
    assert_eq!(px(&f, 2, 2), [255, 0, 0, 255]);
    assert_eq!(px(&f, 5, 5), [255, 0, 0, 255]);
    assert_eq!(px(&f, 1, 2), [255, 255, 255, 255]);
    assert_eq!(px(&f, 6, 5), [255, 255, 255, 255]);
}

#[test]
fn scale_maps_logical_to_physical_pixels() {
    let scene = Scene {
        items: vec![Item::Fill(rect(1.0, 1.0, 2.0, 2.0), [0.0, 0.0, 1.0, 1.0])],
    };
    let f = draw(&scene, 8, 8, 2.0, [0.0; 4]);
    assert_eq!(px(&f, 2, 2), [0, 0, 255, 255]);
    assert_eq!(px(&f, 5, 5), [0, 0, 255, 255]);
    assert_eq!(px(&f, 6, 6), [0, 0, 0, 0]);
}

#[test]
fn opacity_layer_and_border_ring() {
    let scene = Scene {
        items: vec![
            Item::Push {
                opacity: 0.5,
                clip: None,
            },
            Item::Border(rect(0.0, 0.0, 6.0, 6.0), [1.0; 4], [0.0, 1.0, 0.0, 1.0]),
            Item::Pop,
        ],
    };
    let f = draw(&scene, 6, 6, 1.0, [0.0; 4]);
    let edge = px(&f, 0, 3);
    assert_eq!([edge[0], edge[1], edge[2]], [0, 255, 0]);
    assert!((127..=128).contains(&edge[3]), "{edge:?}");
    // the inside of the ring stays empty
    assert_eq!(px(&f, 3, 3), [0, 0, 0, 0]);
}

#[test]
fn clip_layers_cut_off_children() {
    let scene = Scene {
        items: vec![
            Item::Push {
                opacity: 1.0,
                clip: Some(rect(0.0, 0.0, 4.0, 4.0)),
            },
            Item::Fill(rect(0.0, 0.0, 8.0, 8.0), [1.0, 0.0, 0.0, 1.0]),
            Item::Pop,
            // an unbalanced Pop is ignored
            Item::Pop,
        ],
    };
    let f = draw(&scene, 8, 8, 1.0, [0.0; 4]);
    assert_eq!(px(&f, 3, 3), [255, 0, 0, 255]);
    assert_eq!(px(&f, 4, 4), [0, 0, 0, 0]);
}

#[test]
fn exact_rendering_is_reproducible() {
    let scene = Scene {
        items: vec![Item::Fill(
            Shape {
                rect: Rect {
                    x: 0.3,
                    y: 0.7,
                    width: 9.1,
                    height: 5.2,
                },
                radii: [[3.0; 2], [1.0; 2], [2.0, 1.0], [0.5; 2]],
            },
            [0.2, 0.4, 0.6, 0.8],
        )],
    };
    let a = draw(&scene, 12, 8, 1.25, [0.0; 4]);
    let b = draw(&scene, 12, 8, 1.25, [0.0; 4]);
    assert_eq!(a, b);
}

#[test]
fn large_radii_are_not_clamped_to_half_the_short_side() {
    // 100 x 30 with radius 20 on top: CSS keeps 20 (top 40 <= 100, sides 20 <= 30), while a
    // clamp to half the short side would draw 15
    let scene = Scene {
        items: vec![Item::Fill(
            Shape {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 30.0,
                },
                radii: [[20.0; 2], [20.0; 2], [0.0; 2], [0.0; 2]],
            },
            [0.0, 0.0, 0.0, 1.0],
        )],
    };
    let f = draw(&scene, 100, 30, 1.0, [0.0; 4]);
    // (4.5, 4.5) lies inside a radius-15 corner and outside a radius-20 corner
    assert_eq!(px(&f, 4, 4)[3], 0);
    assert_eq!(px(&f, 99, 29), [0, 0, 0, 255], "square corner");
    assert_eq!(px(&f, 50, 15), [0, 0, 0, 255]);
}

/// One cache renders frames of changing size and path like fresh contexts would: the reused
/// render context keeps nothing of the previous frame.
#[test]
fn a_reused_render_context_draws_like_a_fresh_one() {
    let scene = Scene {
        items: vec![
            Item::Fill(rect(1.0, 1.0, 5.0, 3.0), [0.2, 0.4, 0.6, 1.0]),
            Item::Border(rect(0.5, 0.5, 6.0, 6.0), [1.0; 4], [0.0, 1.0, 0.0, 0.5]),
        ],
    };
    let mut cache = ImageCache::default();
    for (width, height, scale, exact) in [
        (16, 12, 1.0, true),
        (5, 4, 2.0, true),
        (16, 12, 1.0, false),
        (16, 12, 1.5, true),
    ] {
        let target = Target {
            width,
            height,
            scale,
            clear: [1.0, 1.0, 1.0, 0.5],
            exact,
        };
        let reused = render(&scene, target, &mut cache);
        let fresh = render(&scene, target, &mut ImageCache::default());
        assert_eq!(reused, fresh, "{width}x{height} at {scale}, exact {exact}");
    }
}

#[test]
fn path_data_is_parsed_with_bounded_work() {
    assert!(parse_path("M2.5 6.2L5 8.5L9.5 3.5").is_some());
    assert!(parse_path("M0 0A5 5 0 1 1 10 0z").is_some());
    // rule N6: a huge arc radius would make millions of curves; a tiny difference trips
    // kurbo's checks; both draw nothing
    assert!(parse_path("M0 0A1e40 1e40 0 1 1 1e40 0").is_none());
    assert!(parse_path("M0 0A1 1 0 0 1 1e-200 0").is_none());
    assert!(parse_path("M0 0L4 4 not a path").is_none());
    let many = "L1 1".repeat(200_000);
    assert!(parse_path(&format!("M0 0{many}")).is_none());
}

/// A canvas over the whole 16 x 16 frame with these commands.
fn canvas(ops: Vec<DrawOp>) -> Scene {
    Scene {
        items: vec![Item::Canvas(Box::new(CanvasDraw {
            content: rect(0.0, 0.0, 16.0, 16.0).rect,
            image: None,
            ops: ops.into_iter().map(CanvasOp::Draw).collect(),
        }))],
    }
}

const BLACK: Color = [0.0, 0.0, 0.0, 1.0];

#[test]
fn canvas_segments_without_a_subpath_start_one() {
    // kurbo asserts on a segment before any MoveTo; the canvas starts a subpath instead
    let scene = canvas(vec![
        DrawOp::Close,
        DrawOp::LineTo([0.0, 8.0]),
        DrawOp::QuadTo([8.0, 0.0, 16.0, 8.0]),
        DrawOp::CubicTo([16.0, 16.0, 0.0, 16.0, 0.0, 8.0]),
        DrawOp::Close,
        DrawOp::LineTo([4.0, 4.0]),
        DrawOp::Fill {
            color: BLACK,
            even_odd: false,
        },
    ]);
    let f = draw(&scene, 16, 16, 1.0, [1.0; 4]);
    assert_eq!(px(&f, 8, 10), [0, 0, 0, 255]);
}

#[test]
fn canvas_arcs_and_degenerate_transforms_draw_safely() {
    let arc = |radii: [f32; 2], to: [f32; 2]| DrawOp::ArcTo {
        radii,
        rotation: 30.0,
        large: true,
        sweep: false,
        to,
    };
    let scene = canvas(vec![
        // an arc without a current point, one with radii too small to reach (scaled up), one
        // with zero radii (a line) and one to its own start (nothing)
        arc([4.0, 4.0], [8.0, 2.0]),
        arc([1.0, 1.0], [8.0, 14.0]),
        arc([0.0, 0.0], [2.0, 8.0]),
        arc([1.0e6, 1.0e6], [2.0, 8.0]),
        DrawOp::Fill {
            color: BLACK,
            even_odd: true,
        },
        // a transform that collapses the plane draws nothing, nor does its clip
        DrawOp::Save,
        DrawOp::Transform([0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        DrawOp::Clip { even_odd: false },
        DrawOp::Fill {
            color: [1.0, 0.0, 0.0, 1.0],
            even_odd: false,
        },
        DrawOp::Restore,
        // RESTORE without SAVE (the decoder drops it; the renderer stays balanced anyway)
        DrawOp::Restore,
        DrawOp::Clip { even_odd: false },
    ]);
    let f = draw(&scene, 16, 16, 1.0, [1.0; 4]);
    let all = || (0..16).flat_map(|y| (0..16).map(move |x| (x, y)));
    assert!(all().any(|(x, y)| px(&f, x, y) == [0, 0, 0, 255]));
    assert!(all().all(|(x, y)| px(&f, x, y)[1] == px(&f, x, y)[0]));
}

#[test]
fn canvas_transforms_that_scale_too_far_draw_nothing() {
    // rule N6: each TRANSFORM entry is bounded, their product is not; a round cap at a scale
    // of 1e60 would make billions of curves
    let mut ops = vec![DrawOp::Transform([1.0e6, 0.0, 0.0, 1.0e6, 0.0, 0.0]); 10];
    ops.extend([
        DrawOp::MoveTo([0.0, 0.0]),
        DrawOp::LineTo([1.0e-6, 1.0e-6]),
        DrawOp::Stroke {
            color: BLACK,
            width: 1.0,
            cap: crate::schema::enums::stroke_cap::ROUND,
            join: crate::schema::enums::stroke_join::ROUND,
            miter_limit: 4.0,
        },
        DrawOp::Rect([0.0, 0.0, 1.0, 1.0]),
        DrawOp::Fill {
            color: BLACK,
            even_odd: false,
        },
    ]);
    let f = draw(&canvas(ops), 16, 16, 1.0, [1.0; 4]);
    assert!((0..16).all(|y| (0..16).all(|x| px(&f, x, y) == [255, 255, 255, 255])));
}
