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
            flags: 0,
            ..config()
        })
        .unwrap_err(),
        Error::Platform
    );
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
