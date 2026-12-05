use super::*;
use crate::schema::{enums::node_type as nt, event_type};
use crate::testing::{Buf, decode};

fn config() -> Config {
    Config {
        flags: init_flags::HEADLESS,
        app_id: "dev.strata.test".into(),
        app_name: "Test".into(),
        ..Config::default()
    }
}

#[test]
fn startup_events_first() {
    let ctx = Context::new(&config()).unwrap();
    let mut out = vec![0u8; MIN_EVENT_BUFFER];
    let r = ctx.frame(0, &mut out).unwrap();
    let (flags, events) = decode(&out[..r.written]);
    assert_eq!(flags, 0);
    let types: Vec<u16> = events.iter().map(|e| e.ty).collect();
    assert_eq!(
        types,
        [event_type::CAPABILITIES, event_type::SYSTEM_SETTINGS]
    );
    // the Capabilities payload starts with the platform; headless = 0
    let data_offset = 32 + 32 * events.len();
    let caps = events[0].v[2] as usize + data_offset;
    assert_eq!(&out[caps..caps + 4], &[0, 0, 0, 0]);
    assert_eq!(ctx.frame(0, &mut out).unwrap().events, 0);
}

#[test]
fn rejects_bad_arguments() {
    assert_eq!(
        Context::new(&Config {
            app_id: String::new(),
            ..config()
        })
        .unwrap_err(),
        Error::InvalidArgument
    );
    assert_eq!(
        Context::new(&Config {
            renderer: 1,
            ..config()
        })
        .unwrap_err(),
        Error::GpuUnavailable
    );
    let ctx = Context::new(&config()).unwrap();
    assert_eq!(
        ctx.frame(0, &mut [0u8; 100]).unwrap_err(),
        Error::InvalidArgument
    );
    assert_eq!(ctx.submit(b"NOPE").unwrap_err(), Error::BadMagic);
}

#[test]
fn more_flag_when_buffer_is_full() {
    let ctx = Context::new(&config()).unwrap();
    let mut b = Buf::new(1);
    for id in 1..=300 {
        b.rec(crate::schema::opcode::MARK, 0, 0, id, 0, [0; 4]);
    }
    ctx.submit(&b.bytes()).unwrap();
    let mut out = vec![0u8; MIN_EVENT_BUFFER];
    let mut marks = 0;
    let mut rounds = 0;
    loop {
        let r = ctx.frame(0, &mut out).unwrap();
        let (flags, events) = decode(&out[..r.written]);
        marks += events
            .iter()
            .filter(|e| e.ty == event_type::MARK_REACHED)
            .count();
        rounds += 1;
        if flags & events::flags::MORE == 0 {
            break;
        }
    }
    assert_eq!(marks, 300);
    assert!(rounds > 1);
}

#[test]
fn submit_from_other_threads_wakes_frame() {
    let ctx = Context::new(&config()).unwrap();
    let mut out = vec![0u8; 1 << 16];
    ctx.frame(0, &mut out).unwrap();
    let submitter = ctx.submitter();
    let worker = std::thread::spawn(move || {
        let mut b = Buf::new(9);
        b.create(1, nt::BOX);
        submitter.submit(&b.bytes()).unwrap();
    });
    let r = ctx.frame(-1, &mut out).unwrap();
    worker.join().unwrap();
    let (_, events) = decode(&out[..r.written]);
    assert_eq!(
        events.last().map(|e| (e.ty, e.a)),
        Some((event_type::BATCH_APPLIED, 9))
    );
}

#[test]
fn frame_only_on_ui_thread_and_shutdown() {
    let ctx = Context::new(&config()).unwrap();
    let other = ctx.clone();
    let err = std::thread::spawn(move || {
        other
            .frame(0, &mut vec![0u8; MIN_EVENT_BUFFER])
            .unwrap_err()
    })
    .join()
    .unwrap();
    assert_eq!(err, Error::NotUiThread);
    let s = ctx.submitter();
    ctx.shutdown().unwrap();
    let mut b = Buf::new(1);
    b.create(1, nt::BOX);
    assert_eq!(s.submit(&b.bytes()).unwrap_err(), Error::ShutDown);
}

#[test]
fn timeout_returns_without_events() {
    let ctx = Context::new(&config()).unwrap();
    let mut out = vec![0u8; MIN_EVENT_BUFFER];
    ctx.frame(0, &mut out).unwrap();
    let start = Instant::now();
    assert_eq!(ctx.frame(20, &mut out).unwrap().events, 0);
    assert!(start.elapsed() >= Duration::from_millis(15));
}

fn run(ctx: &Context, b: &Buf) -> Vec<crate::testing::Ev> {
    ctx.submit(&b.bytes()).unwrap();
    let mut out = vec![0u8; 1 << 16];
    let r = ctx.frame(0, &mut out).unwrap();
    decode(&out[..r.written]).1
}

fn started() -> Context {
    let ctx = Context::new(&config()).unwrap();
    ctx.frame(0, &mut vec![0u8; MIN_EVENT_BUFFER]).unwrap();
    ctx
}

fn types(events: &[crate::testing::Ev]) -> Vec<u16> {
    events.iter().map(|e| e.ty).collect()
}

#[test]
fn window_lifecycle_headless() {
    use crate::schema::{enums::window_action as act, enums::window_state, opcode, prop};
    let ctx = started();
    let mut b = Buf::new(1);
    b.flags = crate::parser::flags::QUIET;
    b.create(1, nt::WINDOW).set_text(1, prop::TITLE, "Hello");
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [640.0f32.to_bits(), 480.0f32.to_bits(), 0, 0],
    );
    b.rec(opcode::WINDOW_ACTION, 0, 1, act::MAXIMIZE, 0, [0; 4]);
    b.rec(opcode::WINDOW_ACTION, 0, 1, act::SHOW, 0, [0; 4]);
    let events = run(&ctx, &b);
    assert_eq!(
        types(&events),
        [event_type::WINDOW_RESIZED],
        "maximize before show has no effect"
    );
    assert_eq!(
        events[0].v,
        [640.0f32.to_bits(), 480.0f32.to_bits(), 1.0f32.to_bits(), 0]
    );

    let mut b = Buf::new(2);
    b.flags = crate::parser::flags::QUIET;
    b.rec(opcode::WINDOW_ACTION, 0, 1, act::MAXIMIZE, 0, [0; 4]);
    let events = run(&ctx, &b);
    assert_eq!(types(&events), [event_type::WINDOW_STATE_CHANGED]);
    assert_eq!(events[0].a, window_state::MAXIMIZED);
    let mut b = Buf::new(5);
    b.flags = crate::parser::flags::QUIET;
    b.rec(opcode::WINDOW_ACTION, 0, 1, act::MAXIMIZE, 0, [0; 4]);
    b.rec(opcode::WINDOW_ACTION, 0, 1, act::CLOSE, 0, [0; 4]);
    let events = run(&ctx, &b);
    assert_eq!(
        types(&events),
        [event_type::WINDOW_CLOSED],
        "reports for closed windows are stale"
    );

    // spec 16.1 step 5: a closed window can be shown again
    let mut b = Buf::new(3);
    b.flags = crate::parser::flags::QUIET;
    b.rec(opcode::WINDOW_ACTION, 0, 1, act::SHOW, 0, [0; 4]);
    assert_eq!(types(&run(&ctx, &b)), [event_type::WINDOW_RESIZED]);

    // spec 06.1: DESTROY closes the window and still reports WINDOW_CLOSED
    let mut b = Buf::new(4);
    b.flags = crate::parser::flags::QUIET;
    b.rec(opcode::DESTROY, 0, 1, 0, 0, [0; 4]);
    let events = run(&ctx, &b);
    assert_eq!(types(&events), [event_type::WINDOW_CLOSED]);
    assert_eq!(events[0].node, 1);
}

#[test]
fn window_property_changes_reach_the_platform() {
    use crate::schema::{enums::window_action as act, opcode, prop};
    let ctx = started();
    let mut b = Buf::new(1);
    b.flags = crate::parser::flags::QUIET;
    b.create(1, nt::WINDOW)
        .rec(opcode::WINDOW_ACTION, 0, 1, act::SHOW, 0, [0; 4]);
    assert_eq!(types(&run(&ctx, &b)), [event_type::WINDOW_RESIZED]);
    let mut b = Buf::new(2);
    b.flags = crate::parser::flags::QUIET;
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [300.0f32.to_bits(), 200.0f32.to_bits(), 0, 0],
    );
    let events = run(&ctx, &b);
    assert_eq!(types(&events), [event_type::WINDOW_RESIZED]);
    assert_eq!(events[0].v[0], 300.0f32.to_bits());
}

#[test]
fn negative_timeouts_other_than_minus_one_are_rejected() {
    let ctx = started();
    let mut out = vec![0u8; MIN_EVENT_BUFFER];
    assert_eq!(ctx.frame(-2, &mut out).unwrap_err(), Error::InvalidArgument);
    assert_eq!(
        ctx.frame(i32::MIN, &mut out).unwrap_err(),
        Error::InvalidArgument
    );
}

#[test]
fn embedded_never_blocks_and_opens_no_event_loop() {
    let ctx = Context::new(&Config {
        flags: init_flags::EMBEDDED,
        ..config()
    })
    .unwrap();
    let mut out = vec![0u8; MIN_EVENT_BUFFER];
    let r = ctx.frame(0, &mut out).unwrap();
    // the embedded backend names the real platform, not headless (0)
    let events = decode(&out[..r.written]).1;
    let caps = events[0].v[2] as usize + 32 + 32 * events.len();
    assert_ne!(&out[caps..caps + 4], &[0, 0, 0, 0]);
    let start = Instant::now();
    assert_eq!(ctx.frame(-1, &mut out).unwrap().events, 0);
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn shutdown_works_after_a_poisoned_lock() {
    let ctx = started();
    let other = ctx.clone();
    let _ = std::thread::spawn(move || {
        let _guard = other.shared.pending.lock();
        panic!("poison the pending lock");
    })
    .join();
    assert!(ctx.shared.pending.is_poisoned());
    // poison the backend lock as well: shutdown must still take the backend
    let other = ctx.clone();
    let _ = std::thread::spawn(move || {
        let _guard = other.shared.backend.lock();
        panic!("poison the backend lock");
    })
    .join();
    ctx.shutdown().unwrap();
    assert!(
        ctx.shared
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shut_down
    );
    assert!(
        ctx.shared
            .backend
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
    );
}

#[test]
fn frames_are_drawn_only_after_visible_changes() {
    use crate::schema::{enums::window_action as act, opcode, prop};
    let ctx = started();
    let mut b = Buf::new(1);
    b.flags = crate::parser::flags::QUIET;
    b.create(1, nt::WINDOW);
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [8.0f32.to_bits(), 8.0f32.to_bits(), 0, 0],
    );
    b.rec(opcode::WINDOW_ACTION, 0, 1, act::SHOW, 0, [0; 4]);
    run(&ctx, &b);
    let first = ctx.window_frame(1).expect("a shown window is drawn");
    assert_eq!((first.width, first.height), (8, 8));
    // spec 10.3: no frame without changes, and none for properties nobody sees
    {
        let mut k = ctx.kernel().unwrap();
        k.forget_frames();
    }
    let mut b = Buf::new(2);
    b.flags = crate::parser::flags::QUIET;
    b.rec(opcode::MARK, 0, 0, 1, 0, [0; 4]);
    run(&ctx, &b);
    assert!(ctx.window_frame(1).is_none(), "an idle frame draws nothing");
    // a paint-only property draws the window again
    let mut b = Buf::new(3);
    b.flags = crate::parser::flags::QUIET;
    b.set(1, prop::BACKGROUND_COLOR, 0, [0, 0, 0, 1.0f32.to_bits()]);
    run(&ctx, &b);
    let black = ctx.window_frame(1).expect("drawn again");
    assert_eq!(&black.rgba()[..4], &[0, 0, 0, 255]);
}

#[test]
fn a_destroyed_window_keeps_no_frame() {
    use crate::schema::{enums::window_action as act, opcode, prop};
    let ctx = started();
    let mut b = Buf::new(1);
    b.flags = crate::parser::flags::QUIET;
    b.create(1, nt::WINDOW);
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [4.0f32.to_bits(), 4.0f32.to_bits(), 0, 0],
    );
    b.rec(opcode::WINDOW_ACTION, 0, 1, act::SHOW, 0, [0; 4]);
    run(&ctx, &b);
    assert!(ctx.window_frame(1).is_some());
    let mut b = Buf::new(2);
    b.flags = crate::parser::flags::QUIET;
    b.rec(opcode::DESTROY, 0, 1, 0, 0, [0; 4]);
    b.create(1, nt::WINDOW);
    run(&ctx, &b);
    assert!(ctx.window_frame(1).is_none());
}

fn pixel_write(iw: u32, ih: u32, rect: [u32; 4], stride: u32, pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for w in [iw, ih, rect[0], rect[1], rect[2], rect[3], stride, 0] {
        out.extend(w.to_le_bytes());
    }
    out.extend(pixels);
    out
}

#[test]
fn resource_write_rules() {
    use crate::schema::enums::{pixel_format, resource_kind};
    use crate::schema::{DiagnosticCode as D, opcode};
    let ctx = started();
    let mut b = Buf::new(1);
    // an image created without data takes writes; one in a fixed format
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        20,
        resource_kind::IMAGE,
        0,
        [0; 4],
    );
    let w = b.data(&pixel_write(1, 1, [0, 0, 1, 1], 4, &[1, 2, 3, 255]));
    b.rec(
        opcode::RESOURCE_WRITE,
        0,
        20,
        pixel_format::RGBA8_SRGB,
        0,
        [w[0], w[1], 0, 0],
    );
    let w = b.data(&pixel_write(1, 1, [0, 0, 1, 1], 4, &[1, 2, 3, 255]));
    b.rec(
        opcode::RESOURCE_WRITE,
        0,
        20,
        pixel_format::BGRA8_SRGB,
        0,
        [w[0], w[1], 0, 0],
    );
    // an image from data does not
    let png = b.data(&crate::resource::tests_png());
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        21,
        resource_kind::IMAGE,
        0,
        [png[0], png[1], 0, 0],
    );
    let w = b.data(&pixel_write(1, 1, [0, 0, 1, 1], 4, &[0; 4]));
    b.rec(
        opcode::RESOURCE_WRITE,
        0,
        21,
        pixel_format::RGBA8_SRGB,
        0,
        [w[0], w[1], 0, 0],
    );
    // writes to an unknown resource and malformed writes fail
    b.rec(
        opcode::RESOURCE_WRITE,
        0,
        22,
        pixel_format::RGBA8_SRGB,
        0,
        [w[0], w[1], 0, 0],
    );
    let bad = b.data(&[0; 8]);
    b.rec(
        opcode::RESOURCE_WRITE,
        0,
        20,
        pixel_format::RGBA8_SRGB,
        0,
        [bad[0], bad[1], 0, 0],
    );
    let events = run(&ctx, &b);
    let codes: Vec<(u32, u32)> = events
        .iter()
        .filter(|e| e.ty == event_type::DIAGNOSTIC)
        .map(|e| (e.a, e.b))
        .collect();
    assert_eq!(
        codes,
        [
            (2, D::InvalidValue as u32),
            (4, D::InvalidValue as u32),
            (5, D::UnknownResource as u32),
            (6, D::MalformedData as u32),
        ]
    );
    assert!(
        events
            .iter()
            .any(|e| e.ty == event_type::RESOURCE_READY && e.node == 21)
    );
}

#[test]
fn font_resources_load() {
    use crate::schema::{enums::resource_kind, opcode};
    let ctx = started();
    let mut b = Buf::new(1);
    let font = b.data(include_bytes!("../../fonts/NotoSans-Regular.ttf"));
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        30,
        resource_kind::FONT,
        0,
        [font[0], font[1], 0, 0],
    );
    let junk = b.data(b"not a font");
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        31,
        resource_kind::FONT,
        0,
        [junk[0], junk[1], 0, 0],
    );
    let events = run(&ctx, &b);
    let kinds: Vec<(u16, u32)> = events.iter().map(|e| (e.ty, e.node)).collect();
    assert!(kinds.contains(&(event_type::RESOURCE_READY, 30)));
    assert!(kinds.contains(&(event_type::RESOURCE_FAILED, 31)));
}

#[test]
fn an_embedded_surface_asks_for_frames_while_it_moves() {
    use crate::schema::enums::{scroll_behavior, window_action};
    use crate::schema::{opcode, prop};
    let ctx = Context::new(&Config {
        flags: init_flags::EMBEDDED,
        ..config()
    })
    .unwrap();
    ctx.frame(0, &mut vec![0u8; MIN_EVENT_BUFFER]).unwrap();
    let mut b = Buf::new(1);
    b.flags = crate::parser::flags::QUIET;
    // a forwarded surface (SurfaceHandle: kind, input mode, two handles)
    let mut surface = 1u32.to_le_bytes().to_vec();
    surface.extend([0u8; 20]);
    let [offset, length] = b.data(&surface);
    b.create(1, nt::WINDOW)
        .create(2, nt::SCROLL)
        .create(3, nt::BOX);
    b.rec(
        opcode::SET_DATA,
        prop::HOST_SURFACE,
        1,
        0,
        0,
        [offset, length, 0, 0],
    );
    b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
    b.rec(opcode::APPEND, 0, 2, 3, 0, [0; 4]);
    b.set_f32(2, prop::HEIGHT, 50.0)
        .set_f32(3, prop::HEIGHT, 500.0);
    b.rec(opcode::WINDOW_ACTION, 0, 1, window_action::SHOW, 0, [0; 4]);
    b.rec(
        opcode::HOST_RESIZE,
        0,
        1,
        0,
        0,
        [100f32.to_bits(), 100f32.to_bits(), 1f32.to_bits(), 0],
    );
    let _ = run(&ctx, &b);
    // a smooth scroll runs: every frame asks for the next one
    let mut s = Buf::new(2);
    s.flags = crate::parser::flags::QUIET;
    s.rec(
        opcode::SCROLL_TO,
        0,
        2,
        scroll_behavior::SMOOTH,
        0,
        [0, 100f32.to_bits(), 0, 0],
    );
    let events = run(&ctx, &s);
    assert!(
        events
            .iter()
            .any(|e| e.ty == event_type::REDRAW_REQUESTED && e.node == 1),
        "{:?}",
        types(&events)
    );
    // an instant scroll ends the movement: no request
    let mut out = vec![0u8; MIN_EVENT_BUFFER];
    let mut tick = Buf::new(3);
    tick.flags = crate::parser::flags::QUIET;
    tick.rec(
        opcode::SCROLL_TO,
        0,
        2,
        scroll_behavior::INSTANT,
        0,
        [0, 100f32.to_bits(), 0, 0],
    );
    let _ = run(&ctx, &tick);
    let r = ctx.frame(0, &mut out).unwrap();
    let last = decode(&out[..r.written]).1;
    assert!(
        !last.iter().any(|e| e.ty == event_type::REDRAW_REQUESTED),
        "{:?}",
        types(&last)
    );
}

/// Rule N6: a chain of template instances, each in a slot inside the overlay of the one
/// before, is destroyed with one `DESTROY` without recursing once per link.
#[test]
fn long_chains_of_template_overlays_are_destroyed_without_deep_recursion() {
    use crate::schema::enums::resource_kind;
    use crate::schema::opcode;
    const LINKS: u32 = 20_000;
    let template = br#"strata-template version=1
template "Chain" {
    slot "next"
    root {
        overlay part="o" kind="popover" {
            node "slot" name="next"
        }
    }
}
"#;
    let ctx = started();
    let mut b = Buf::new(1);
    let [o, l] = b.data(template);
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        50,
        resource_kind::TEMPLATE,
        0,
        [o, l, 0, 0],
    );
    run(&ctx, &b);
    // the template is registered after its decode
    for _ in 0..100 {
        if run(&ctx, &Buf::new(2))
            .iter()
            .any(|e| e.ty == event_type::TEMPLATE_REGISTERED)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut b = Buf::new(3);
    b.create(1, nt::WINDOW);
    b.rec(opcode::TEMPLATE_INSTANTIATE, 0, 100, 50, 0, [0; 4]);
    b.append(1, 100);
    for i in 1..LINKS {
        b.rec(opcode::TEMPLATE_INSTANTIATE, 0, 100 + i, 50, 0, [0; 4]);
        b.append(100 + i - 1, 100 + i);
    }
    run(&ctx, &b);
    assert!(
        ctx.shared
            .kernel
            .lock()
            .unwrap()
            .nodes()
            .slot(crate::schema::NodeId(100 + LINKS - 1))
            .is_some()
    );
    let mut b = Buf::new(4);
    b.rec(opcode::DESTROY, 0, 100, 0, 0, [0; 4]);
    run(&ctx, &b);
    let k = ctx.shared.kernel.lock().unwrap();
    assert!(
        k.nodes()
            .slot(crate::schema::NodeId(100 + LINKS - 1))
            .is_none()
    );
}

#[test]
fn the_performance_overlay_draws_a_panel_with_stage_bars() {
    use crate::schema::{enums::window_action as act, opcode, prop};
    let ctx = started();
    let mut b = Buf::new(1);
    b.flags = crate::parser::flags::QUIET;
    // spec 06 DEBUG_SET bit 3
    b.rec(opcode::DEBUG_SET, 0, 0, 1 << 3, 0, [0; 4]);
    b.create(1, nt::WINDOW);
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [200.0f32.to_bits(), 60.0f32.to_bits(), 0, 0],
    );
    b.rec(opcode::WINDOW_ACTION, 0, 1, act::SHOW, 0, [0; 4]);
    run(&ctx, &b);
    // the second frame shows the stages the first one timed
    let mut b = Buf::new(2);
    b.flags = crate::parser::flags::QUIET;
    b.set(1, prop::BACKGROUND_COLOR, 0, [1.0f32.to_bits(); 4]);
    run(&ctx, &b);
    {
        let k = ctx.kernel().unwrap();
        assert!(k.wants_stage_times());
    }
    let frame = ctx.window_frame(1).expect("drawn");
    let px = |x: usize, y: usize| {
        let at = (y * usize::from(frame.width) + x) * 4;
        frame.rgba()[at..at + 4].to_vec()
    };
    // the panel: black at 75 % over white
    assert_eq!(px(160, 10), [64, 64, 64, 255]);
    // the first stage's bar starts at x 16, y 14 in green, yellow or red
    let bar = px(16, 15);
    assert_ne!(bar, [64, 64, 64, 255], "a bar is drawn");
    // outside the panel the window stays white
    assert_eq!(px(190, 50), [255, 255, 255, 255]);
}

#[test]
fn hot_reload_rebuilds_instances_with_their_parameters() {
    use crate::schema::enums::{query_kind, resource_flags, resource_kind};
    use crate::schema::{event_type, opcode, prop};
    let dir = std::env::temp_dir().join(format!("strata-hot-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("panel.kdl");
    // the template places its slot's content after a padding of 5 px, later 15 px
    let version = |pad: u32| {
        format!(
            "strata-template version=1\ntemplate \"Panel\" {{\n    param \"w\" type=\"length\" default=\"10px\" id=0x8100\n    slot \"content\"\n    root {{\n        set padding_left=\"{pad}px\" align_items=\"start\"\n        bind width=\"w\"\n        node \"slot\" name=\"content\"\n    }}\n}}\n"
        )
    };
    std::fs::write(&file, version(5)).unwrap();
    let ctx = Context::new(&Config {
        flags: init_flags::HEADLESS | init_flags::DEBUG,
        ..config()
    })
    .unwrap();
    ctx.frame(0, &mut vec![0u8; MIN_EVENT_BUFFER]).unwrap();
    let mut b = Buf::new(1);
    let path = b.data(file.to_string_lossy().as_bytes());
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        50,
        resource_kind::TEMPLATE,
        resource_flags::DATA_IS_PATH,
        [path[0], path[1], 0, 0],
    );
    b.create(1, nt::WINDOW);
    b.set(
        1,
        prop::WINDOW_SIZE,
        0,
        [200f32.to_bits(), 100f32.to_bits(), 0, 0],
    );
    b.set(
        1,
        prop::ALIGN_ITEMS,
        0,
        [crate::schema::enums::align_items::START, 0, 0, 0],
    );
    run(&ctx, &b);
    let mut b = Buf::new(2);
    b.rec(opcode::TEMPLATE_INSTANTIATE, 0, 10, 50, 0, [0; 4]);
    b.append(1, 10);
    // the app's width for the instance, and a child in the slot
    b.set(10, 0x8100, 0, [80f32.to_bits(), 0, 0, 0]);
    b.create(11, nt::BOX);
    b.set_f32(11, prop::WIDTH, 20.0);
    b.set_f32(11, prop::HEIGHT, 20.0);
    b.rec(opcode::APPEND, 0, 10, 11, 0, [0; 4]);
    b.rec(opcode::QUERY, 0, 11, query_kind::NODE_RECT, 1, [0; 4]);
    let events = run(&ctx, &b);
    let x_of = |events: &[crate::testing::Ev], request: u32| {
        events
            .iter()
            .find(|e| e.ty == event_type::QUERY_RESULT && e.b == request)
            .map(|e| f32::from_bits(e.v[0]))
    };
    assert_eq!(x_of(&events, 1), Some(5.0), "{events:?}");
    // the file changes: the next look reloads it, the instance is built again
    {
        let mut k = ctx.kernel().unwrap();
        ctx.poll_reloads(&mut k, true);
    }
    std::fs::write(&file, version(15)).unwrap();
    let later = std::time::SystemTime::now() + Duration::from_secs(2);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|f| f.set_modified(later))
        .unwrap();
    {
        let mut k = ctx.kernel().unwrap();
        ctx.poll_reloads(&mut k, true);
    }
    let mut b = Buf::new(3);
    b.rec(opcode::QUERY, 0, 11, query_kind::NODE_RECT, 2, [0; 4]);
    b.rec(opcode::QUERY, 0, 10, query_kind::NODE_RECT, 3, [0; 4]);
    let events = run(&ctx, &b);
    assert!(
        events
            .iter()
            .any(|e| e.ty == event_type::TEMPLATE_REGISTERED && e.node == 50),
        "{events:?}"
    );
    assert_eq!(
        x_of(&events, 2),
        Some(15.0),
        "the child stays in the slot: {events:?}"
    );
    let width = events
        .iter()
        .find(|e| e.ty == event_type::QUERY_RESULT && e.b == 3)
        .map(|e| f32::from_bits(e.v[2]));
    assert_eq!(width, Some(80.0), "the parameter stays");
    // a broken save keeps the previous build and says why
    std::fs::write(&file, "strata-template version=1\ntemplate {").unwrap();
    let later = later + Duration::from_secs(2);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|f| f.set_modified(later))
        .unwrap();
    {
        let mut k = ctx.kernel().unwrap();
        ctx.poll_reloads(&mut k, true);
    }
    let mut b = Buf::new(4);
    b.rec(opcode::QUERY, 0, 11, query_kind::NODE_RECT, 4, [0; 4]);
    let events = run(&ctx, &b);
    assert!(
        events
            .iter()
            .any(|e| e.ty == event_type::DIAGNOSTIC && e.node == 50),
        "{events:?}"
    );
    assert!(!events.iter().any(|e| e.ty == event_type::RESOURCE_FAILED));
    assert_eq!(x_of(&events, 4), Some(15.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn hot_reload_keeps_only_what_the_app_set() {
    use crate::schema::enums::{query_kind, resource_flags, resource_kind};
    use crate::schema::{event_type, opcode};
    let dir = std::env::temp_dir().join(format!("strata-hot2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("pair.kdl");
    // parameters without IDs: their IDs follow their order in the file
    let write = |params: &str, stamp: u64| {
        std::fs::write(
            &file,
            format!(
                "strata-template version=1\ntemplate \"Pair\" {{\n{params}    root {{\n        bind width=\"w\"\n        bind height=\"h\"\n    }}\n}}\n"
            ),
        )
        .unwrap();
        let at = std::time::SystemTime::now() + Duration::from_secs(stamp);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .and_then(|f| f.set_modified(at))
            .unwrap();
    };
    write(
        "    param \"w\" type=\"length\" default=\"10px\"\n    param \"h\" type=\"length\" default=\"10px\"\n",
        0,
    );
    let ctx = Context::new(&Config {
        flags: init_flags::HEADLESS | init_flags::DEBUG,
        ..config()
    })
    .unwrap();
    ctx.frame(0, &mut vec![0u8; MIN_EVENT_BUFFER]).unwrap();
    let mut b = Buf::new(1);
    let path = b.data(file.to_string_lossy().as_bytes());
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        50,
        resource_kind::TEMPLATE,
        resource_flags::DATA_IS_PATH,
        [path[0], path[1], 0, 0],
    );
    b.create(1, nt::WINDOW);
    b.set(
        1,
        crate::schema::prop::ALIGN_ITEMS,
        0,
        [crate::schema::enums::align_items::START, 0, 0, 0],
    );
    run(&ctx, &b);
    let mut b = Buf::new(2);
    b.rec(opcode::TEMPLATE_INSTANTIATE, 0, 10, 50, 0, [0; 4]);
    b.append(1, 10);
    // the app sets `w` (0x8000) only
    b.set(10, 0x8000, 0, [40f32.to_bits(), 0, 0, 0]);
    run(&ctx, &b);
    let size = |ctx: &Context, request: u32| {
        let mut b = Buf::new(10 + request);
        b.rec(opcode::QUERY, 0, 10, query_kind::NODE_RECT, request, [0; 4]);
        run(ctx, &b)
            .iter()
            .find(|e| e.ty == event_type::QUERY_RESULT && e.b == request)
            .map(|e| (f32::from_bits(e.v[2]), f32::from_bits(e.v[3])))
    };
    assert_eq!(size(&ctx, 1), Some((40.0, 10.0)));
    // a new parameter before `w` shifts the IDs, and `h` gets a new default
    write(
        "    param \"gap\" type=\"length\" default=\"0px\"\n    param \"w\" type=\"length\" default=\"10px\"\n    param \"h\" type=\"length\" default=\"30px\"\n",
        2,
    );
    {
        let mut k = ctx.kernel().unwrap();
        ctx.poll_reloads(&mut k, true);
    }
    // the app's `w` follows its name, `h` takes the new default, nothing is reported
    let mut b = Buf::new(3);
    b.rec(opcode::QUERY, 0, 10, query_kind::NODE_RECT, 2, [0; 4]);
    let events = run(&ctx, &b);
    assert!(
        !events.iter().any(|e| e.ty == event_type::DIAGNOSTIC),
        "{events:?}"
    );
    let got = events
        .iter()
        .find(|e| e.ty == event_type::QUERY_RESULT && e.b == 2)
        .map(|e| (f32::from_bits(e.v[2]), f32::from_bits(e.v[3])));
    assert_eq!(got, Some((40.0, 30.0)));
    // destroyed while a reload is under way, then created again: built as a new resource
    write(
        "    param \"w\" type=\"length\" default=\"12px\"\n    param \"h\" type=\"length\" default=\"12px\"\n",
        4,
    );
    {
        let mut k = ctx.kernel().unwrap();
        ctx.poll_reloads(&mut k, true);
        assert!(!k.take_load_jobs().is_empty(), "a reload was queued");
        k.reload_resource(50);
    }
    let mut b = Buf::new(4);
    let path = b.data(file.to_string_lossy().as_bytes());
    b.rec(opcode::DESTROY, 0, 10, 0, 0, [0; 4]);
    b.rec(opcode::RESOURCE_DESTROY, 0, 50, 0, 0, [0; 4]);
    b.rec(
        opcode::RESOURCE_CREATE,
        0,
        50,
        resource_kind::TEMPLATE,
        resource_flags::DATA_IS_PATH,
        [path[0], path[1], 0, 0],
    );
    b.rec(opcode::TEMPLATE_INSTANTIATE, 0, 10, 50, 0, [0; 4]);
    b.append(1, 10);
    run(&ctx, &b);
    assert_eq!(size(&ctx, 3), Some((12.0, 12.0)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn hot_reload_rebuilds_nested_templates_of_other_files_and_keeps_app_transitions() {
    use crate::schema::enums::{easing, query_kind, resource_flags, resource_kind};
    use crate::schema::{event_type, opcode, prop};
    let dir = std::env::temp_dir().join(format!("strata-hot3-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.kdl");
    let comp = dir.join("comp.kdl");
    // Fade (the file's first template) fades over 100 ms; Swatch is nested by comp.kdl
    let write_lib = |swatch: u32, stamp: u64| {
        std::fs::write(
            &lib,
            format!(
                "strata-template version=1\ntemplate \"Fade\" {{\n    param \"shown\" type=\"bool\" default=#true id=0x8001\n    root {{\n        set width=\"10px\" height=\"10px\"\n        bind opacity=\"shown ? 1 : 0\"\n        transition \"opacity\" duration=100 easing=\"linear\"\n    }}\n}}\ntemplate \"Swatch\" {{\n    root {{\n        set width=\"{swatch}px\" height=\"10px\"\n    }}\n}}\n"
            ),
        )
        .unwrap();
        let at = std::time::SystemTime::now() + Duration::from_secs(stamp);
        std::fs::File::options()
            .write(true)
            .open(&lib)
            .and_then(|f| f.set_modified(at))
            .unwrap();
    };
    write_lib(10, 0);
    std::fs::write(
        &comp,
        "strata-template version=1\ntemplate \"Composite\" {\n    root {\n        set align_items=\"start\"\n        node \"template\" use=\"Swatch\"\n    }\n}\n",
    )
    .unwrap();
    let ctx = Context::new(&Config {
        flags: init_flags::HEADLESS | init_flags::DEBUG,
        ..config()
    })
    .unwrap();
    ctx.frame(0, &mut vec![0u8; MIN_EVENT_BUFFER]).unwrap();
    let mut b = Buf::new(1);
    // spec 06 DEBUG_SET bit 5: the manual clock
    b.rec(opcode::DEBUG_SET, 0, 0, 1 << 5, 0, [0; 4]);
    for (id, file) in [(50, &lib), (51, &comp)] {
        let path = b.data(file.to_string_lossy().as_bytes());
        b.rec(
            opcode::RESOURCE_CREATE,
            0,
            id,
            resource_kind::TEMPLATE,
            resource_flags::DATA_IS_PATH,
            [path[0], path[1], 0, 0],
        );
    }
    b.create(1, nt::WINDOW);
    b.set(
        1,
        prop::ALIGN_ITEMS,
        0,
        [crate::schema::enums::align_items::START, 0, 0, 0],
    );
    run(&ctx, &b);
    let mut b = Buf::new(2);
    b.rec(opcode::TEMPLATE_INSTANTIATE, 0, 10, 51, 0, [0; 4]);
    b.append(1, 10);
    b.rec(opcode::TEMPLATE_INSTANTIATE, 0, 11, 50, 0, [0; 4]);
    b.append(1, 11);
    // the app's transition on the instance: 500 ms instead of the template's 100 ms
    let mut spec = Vec::new();
    for w in [500f32.to_bits(), 0, easing::LINEAR, 0, 0, 0, 0, 0] {
        spec.extend(w.to_le_bytes());
    }
    let [o, l] = b.data(&spec);
    b.rec(
        opcode::SET_TRANSITION,
        prop::OPACITY,
        11,
        0,
        0,
        [o, l, 0, 0],
    );
    run(&ctx, &b);
    let query = |ctx: &Context, batch: u32, node: u32, kind: u32, v0: u32| {
        let mut b = Buf::new(batch);
        b.rec(opcode::QUERY, 0, node, kind, batch, [v0, 0, 0, 0]);
        run(ctx, &b)
            .iter()
            .find(|e| e.ty == event_type::QUERY_RESULT && e.b == batch)
            .map(|e| e.v.map(f32::from_bits))
    };
    assert_eq!(
        query(&ctx, 3, 10, query_kind::NODE_RECT, 0).map(|v| v[2]),
        Some(10.0)
    );
    // library.kdl changes: the Swatch nested in comp.kdl's instance is built again
    write_lib(25, 2);
    {
        let mut k = ctx.kernel().unwrap();
        ctx.poll_reloads(&mut k, true);
    }
    assert_eq!(
        query(&ctx, 4, 10, query_kind::NODE_RECT, 0).map(|v| v[2]),
        Some(25.0)
    );
    // the app's transition still runs after the rebuild: 1 - 50 / 500 after 50 ms
    let mut b = Buf::new(5);
    b.set(11, 0x8001, 0, [0; 4]);
    run(&ctx, &b);
    let mut b = Buf::new(6);
    b.rec(
        opcode::DEBUG_ADVANCE_TIME,
        0,
        0,
        0,
        0,
        [50f32.to_bits(), 0, 0, 0],
    );
    run(&ctx, &b);
    let opacity = query(
        &ctx,
        7,
        11,
        query_kind::PROPERTY_VALUE,
        u32::from(prop::OPACITY),
    )
    .map(|v| v[0]);
    assert!(
        opacity.is_some_and(|o| (o - 0.9).abs() < 1e-3),
        "{opacity:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
