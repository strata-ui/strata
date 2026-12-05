use super::*;
use crate::schema::enums::blend_mode;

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
        smoothing: 0.0,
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
                smoothing: 0.0,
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
                smoothing: 0.0,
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

fn effect(blur: f32, blend: u32, clip: Option<&str>) -> Item {
    Item::Effect(Box::new(Effect {
        opacity: 1.0,
        blur,
        blend,
        clip: clip.map(|c| (Arc::from(c), [0.0, 0.0])),
        mask: None,
    }))
}

/// The blurred layer is drawn apart and copied back pixel for pixel: a blur too small for a
/// box of two pixels draws like a plain layer.
#[test]
fn a_blur_below_one_box_draws_like_a_plain_layer() {
    let fill = Item::Fill(rect(2.5, 2.0, 5.0, 3.5), [0.2, 0.4, 0.6, 0.8]);
    let plain = Scene {
        items: vec![
            Item::Push {
                opacity: 1.0,
                clip: None,
            },
            fill.clone(),
            Item::Pop,
        ],
    };
    let blurred = Scene {
        items: vec![effect(0.2, blend_mode::NORMAL, None), fill, Item::Pop],
    };
    for scale in [1.0, 2.0] {
        let a = draw(&plain, 12, 10, scale, [1.0, 1.0, 1.0, 1.0]);
        let b = draw(&blurred, 12, 10, scale, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(a, b, "scale {scale}");
    }
}

#[test]
fn a_blur_spreads_a_box_evenly() {
    let scene = Scene {
        items: vec![
            effect(2.0, blend_mode::NORMAL, None),
            Item::Fill(rect(10.0, 10.0, 20.0, 20.0), [0.0, 0.0, 0.0, 1.0]),
            Item::Pop,
        ],
    };
    let f = draw(&scene, 40, 40, 1.0, [0.0; 4]);
    // the middle stays solid, far away stays empty
    assert_eq!(px(&f, 20, 20)[3], 255);
    assert_eq!(px(&f, 0, 0)[3], 0);
    // the edges fade alike on every side (rows and columns round in a different order)
    let left: Vec<u8> = (2..18).map(|x| px(&f, x, 20)[3]).collect();
    let right: Vec<u8> = (22..38).rev().map(|x| px(&f, x, 20)[3]).collect();
    let top: Vec<u8> = (2..18).map(|y| px(&f, 20, y)[3]).collect();
    assert!(left.windows(2).all(|w| w[0] <= w[1]), "{left:?}");
    assert!(left[8] > 0 && left[8] < 255, "{left:?}");
    for (l, other) in left.iter().zip(right.iter().zip(&top)) {
        assert!(
            l.abs_diff(*other.0) <= 1 && l.abs_diff(*other.1) <= 1,
            "{left:?} {right:?} {top:?}"
        );
    }
}

#[test]
fn box_passes_round_the_mean_and_treat_the_outside_as_empty() {
    let src = [0u8, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0];
    let mut dst = [0u8; 12];
    box_pass(&src, &mut dst, 3, 1);
    assert_eq!(dst, [85, 85, 85, 85, 85, 85, 85, 85, 85, 85, 85, 85]);
    box_pass(&src, &mut dst, 2, 1);
    assert_eq!(dst, [0, 0, 0, 0, 128, 128, 128, 128, 128, 128, 128, 128]);
    box_pass(&src, &mut dst, 2, 0);
    assert_eq!(dst, [128, 128, 128, 128, 128, 128, 128, 128, 0, 0, 0, 0]);
}

#[test]
fn blend_modes_mix_with_what_lies_below() {
    let below = Item::Fill(rect(0.0, 0.0, 4.0, 4.0), [1.0, 1.0, 0.0, 1.0]);
    let top = Item::Fill(rect(0.0, 0.0, 4.0, 4.0), [1.0, 0.0, 1.0, 1.0]);
    let with = |mode: u32| Scene {
        items: vec![
            below.clone(),
            effect(0.0, mode, None),
            top.clone(),
            Item::Pop,
        ],
    };
    let f = draw(&with(blend_mode::MULTIPLY), 4, 4, 1.0, [0.0; 4]);
    assert_eq!(px(&f, 2, 2), [255, 0, 0, 255]);
    let f = draw(&with(blend_mode::SCREEN), 4, 4, 1.0, [0.0; 4]);
    assert_eq!(px(&f, 2, 2), [255, 255, 255, 255]);
    let f = draw(&with(blend_mode::DIFFERENCE), 4, 4, 1.0, [0.0; 4]);
    assert_eq!(px(&f, 2, 2), [0, 255, 255, 255]);
    assert_eq!(blend(blend_mode::NORMAL), None);
    assert_eq!(blend(99), None);
}

#[test]
fn a_clip_path_cuts_the_layer_in_border_box_coordinates() {
    let scene = Scene {
        items: vec![
            Item::Effect(Box::new(Effect {
                opacity: 1.0,
                blur: 0.0,
                blend: blend_mode::NORMAL,
                clip: Some((Arc::from("M0 0L10 0L0 10Z"), [5.0, 5.0])),
                mask: None,
            })),
            Item::Fill(rect(5.0, 5.0, 10.0, 10.0), [1.0, 0.0, 0.0, 1.0]),
            Item::Pop,
        ],
    };
    let f = draw(&scene, 20, 20, 1.0, [0.0; 4]);
    assert_eq!(px(&f, 6, 6), [255, 0, 0, 255]);
    assert_eq!(px(&f, 13, 13)[3], 0);
    assert_eq!(px(&f, 2, 2)[3], 0);
    assert!(path_contains("M0 0L10 0L0 10Z", [2.0, 2.0]));
    assert!(!path_contains("M0 0L10 0L0 10Z", [8.0, 8.0]));
    // data that does not parse clips nothing
    assert!(path_contains("not a path", [80.0, 80.0]));
}

#[test]
fn smoothed_corners_run_out_along_the_edges_and_meet_the_circle() {
    // no smoothing is a quarter circle
    let (reach, pts) = smooth_corner(0.0);
    assert!((reach - 1.0).abs() < 1e-12);
    assert!((pts[3].0 - KAPPA).abs() < 1e-3, "{pts:?}");
    for smoothing in [0.3, 0.6, 1.0] {
        let (reach, pts) = smooth_corner(smoothing);
        assert!((reach - 1.0 - smoothing).abs() < 1e-12);
        assert!((pts[8].0 - reach).abs() < 1e-12 && (pts[8].1 - reach).abs() < 1e-12);
        // the arc lies on the corner's circle: center one radius in from both edges
        for p in [pts[2], pts[5]] {
            let (dx, dy) = (p.0 - (reach - 1.0), p.1 - 1.0);
            assert!((dx * dx + dy * dy - 1.0).abs() < 1e-9, "{smoothing}: {p:?}");
        }
        // symmetric about the diagonal
        let mirror = |p: (f64, f64)| (reach - p.1, reach - p.0);
        for k in 0..4 {
            let (a, b) = (mirror(pts[k]), pts[7 - k]);
            assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "{k}");
        }
    }
}

#[test]
fn smoothed_corners_cut_more_than_circular_ones() {
    let shape = |smoothing: f32| Shape {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: 60.0,
            height: 40.0,
        },
        radii: [[16.0; 2]; 4],
        smoothing,
    };
    let round = draw(
        &Scene {
            items: vec![Item::Fill(shape(0.0), [0.0, 0.0, 0.0, 1.0])],
        },
        60,
        40,
        1.0,
        [0.0; 4],
    );
    let smooth = draw(
        &Scene {
            items: vec![Item::Fill(shape(0.6), [0.0, 0.0, 0.0, 1.0])],
        },
        60,
        40,
        1.0,
        [0.0; 4],
    );
    let coverage = |f: &Frame| -> u32 {
        (0..40)
            .flat_map(|y| (0..60).map(move |x| (x, y)))
            .map(|(x, y)| u32::from(px(f, x, y)[3]))
            .sum()
    };
    assert!(coverage(&smooth) < coverage(&round));
    // the middle and the far ends of the edges are the same
    assert_eq!(px(&smooth, 30, 20), [0, 0, 0, 255]);
    assert_eq!(px(&smooth, 30, 0), [0, 0, 0, 255]);
    assert_eq!(px(&smooth, 0, 0)[3], 0);
    // radii that fill the whole side leave no room: the corner stays circular
    let pill = Shape {
        radii: [[20.0; 2]; 4],
        ..shape(0.6)
    };
    let a = draw(
        &Scene {
            items: vec![Item::Fill(pill, [0.0, 0.0, 0.0, 1.0])],
        },
        60,
        40,
        1.0,
        [0.0; 4],
    );
    let b = draw(
        &Scene {
            items: vec![Item::Fill(
                Shape {
                    smoothing: 0.0,
                    ..pill
                },
                [0.0, 0.0, 0.0, 1.0],
            )],
        },
        60,
        40,
        1.0,
        [0.0; 4],
    );
    let most = a
        .premultiplied()
        .iter()
        .zip(b.premultiplied())
        .map(|(x, y)| x.abs_diff(*y))
        .max();
    assert!(most <= Some(1), "{most:?}");
}

fn shadow(rect: Rect, radius: f32, smoothing: f32) -> Item {
    Item::Shadow {
        rect,
        radius,
        smoothing,
        std_dev: 2.0,
        color: [0.0, 0.0, 0.0, 1.0],
    }
}

fn pass(cache: &mut ImageCache, width: u16, height: u16) -> Pass<'_> {
    Pass {
        cache,
        width,
        height,
        settings: RenderSettings {
            level: Level::fallback(),
            num_threads: 0,
        },
        scale: 1.0,
        nesting: 0,
        budget: u64::MAX,
    }
}

/// A smoothed shadow is blurred in its bounds and the blur's reach only: every pixel comes
/// out as if the whole target had been blurred, also where the bounds meet the target's edge.
#[test]
fn a_shadow_blurred_in_its_bounds_matches_one_blurred_in_the_whole_target() {
    let mut cache = ImageCache::default();
    let mut pass = pass(&mut cache, 80, 60);
    let shape = Shape {
        radii: [[6.0; 2]; 4],
        smoothing: 0.6,
        ..rect(-4.0, 20.0, 30.0, 20.0)
    };
    let items = [Item::Fill(shape, [0.0, 0.0, 0.0, 1.0])];
    let sigma = 2.0;
    let whole = pass.whole();
    let mut all = offscreen(&mut pass, &items, Affine::IDENTITY, whole);
    blur(&mut all, sigma);
    let bounds = kurbo_rect(shape.rect).inflate(blur_reach(sigma), blur_reach(sigma));
    let region = pass.region(bounds).unwrap_or(whole);
    assert!(region.pixels() < whole.pixels(), "{region:?}");
    assert_eq!((region.x, region.y), (0, 5));
    let mut part = offscreen(&mut pass, &items, Affine::IDENTITY, region);
    blur(&mut part, sigma);
    for y in 0..60u16 {
        for x in 0..80u16 {
            let inside = (region.x..region.x + region.width).contains(&x)
                && (region.y..region.y + region.height).contains(&y);
            let expected = all.sample(x, y);
            let got = if inside {
                part.sample(x - region.x, y - region.y)
            } else {
                vello_cpu::color::PremulRgba8::from_u32(0)
            };
            assert_eq!(got, expected, "({x}, {y})");
        }
    }
}

#[test]
fn regions_are_rounded_out_and_cut_to_the_target() {
    let mut cache = ImageCache::default();
    let pass = pass(&mut cache, 50, 40);
    let r = |x0, y0, x1, y1| pass.region(kurbo::Rect::new(x0, y0, x1, y1));
    let region = |x, y, width, height| Region {
        x,
        y,
        width,
        height,
    };
    assert_eq!(r(2.5, 3.2, 10.1, 9.0), Some(region(2, 3, 9, 6)));
    assert_eq!(r(-20.0, -5.0, 80.0, 90.0), Some(region(0, 0, 50, 40)));
    assert_eq!(r(60.0, 0.0, 70.0, 10.0), None);
    assert_eq!(r(5.0, 5.0, 5.0, 9.0), None);
    assert_eq!(r(f64::NAN, 0.0, 10.0, f64::NAN), Some(region(0, 0, 10, 40)));
}

/// Square corners cannot be smoothed: such a shadow is the exact blurred rectangle.
#[test]
fn a_smoothed_shadow_without_radius_is_the_blurred_rectangle() {
    let r = rect(10.0, 10.0, 20.0, 15.0).rect;
    let a = draw(
        &Scene {
            items: vec![shadow(r, 0.0, 0.6)],
        },
        40,
        40,
        1.0,
        [1.0; 4],
    );
    let b = draw(
        &Scene {
            items: vec![shadow(r, 0.0, 0.0)],
        },
        40,
        40,
        1.0,
        [1.0; 4],
    );
    assert_eq!(a, b);
}

/// Rule N6: offscreen pixels are bounded per frame. Past the budget smoothed shadows get
/// circular corners and blurred layers are drawn unblurred.
#[test]
fn past_the_offscreen_budget_effects_fall_back() {
    // each shadow's bounds and reach cover the whole 20 x 20 frame: four fit the budget
    let r = rect(2.0, 2.0, 16.0, 16.0).rect;
    let shadows = |last: f32| Scene {
        items: (0..5)
            .map(|i| shadow(r, 6.0, if i == 4 { last } else { 0.6 }))
            .collect(),
    };
    assert_eq!(
        draw(&shadows(0.6), 20, 20, 1.0, [1.0; 4]),
        draw(&shadows(0.0), 20, 20, 1.0, [1.0; 4])
    );
    // within the budget the corners are smoothed
    let one = |smoothing| Scene {
        items: vec![shadow(r, 6.0, smoothing)],
    };
    assert_ne!(
        draw(&one(0.6), 20, 20, 1.0, [1.0; 4]),
        draw(&one(0.0), 20, 20, 1.0, [1.0; 4])
    );

    let layer = |blurred: bool| {
        let mut items = vec![if blurred {
            effect(1.5, blend_mode::NORMAL, None)
        } else {
            Item::Push {
                opacity: 1.0,
                clip: None,
            }
        }];
        items.push(Item::Fill(
            rect(4.0, 4.0, 12.0, 12.0),
            [0.0, 0.0, 0.0, 0.25],
        ));
        items.push(Item::Pop);
        items
    };
    let layers = |last: bool| Scene {
        items: (0..5).flat_map(|i| layer(i < 4 || last)).collect(),
    };
    assert_eq!(
        draw(&layers(true), 20, 20, 1.0, [1.0; 4]),
        draw(&layers(false), 20, 20, 1.0, [1.0; 4])
    );
}
