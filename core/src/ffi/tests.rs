use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::testing::{Buf, decode};

static PANIC_NEXT_FRAME: AtomicBool = AtomicBool::new(false);

/// Test-only hook: lets the test trigger a panic inside an exported function (error-handling.md).
pub(super) fn maybe_panic() {
    assert!(
        !PANIC_NEXT_FRAME.swap(false, Ordering::SeqCst),
        "test-triggered panic"
    );
}

fn config(app_id: &'static CStr) -> StrataConfig {
    StrataConfig {
        struct_size: u32::try_from(size_of::<StrataConfig>()).unwrap(),
        abi_version: ABI_VERSION,
        flags: crate::context::init_flags::HEADLESS,
        renderer: 0,
        app_id: app_id.as_ptr(),
        app_name: c"Test".as_ptr(),
        app_version: std::ptr::null(),
        resource_root: std::ptr::null(),
        max_event_coalesce_ms: 0,
        reserved: [0; 7],
    }
}

fn init(cfg: &StrataConfig, ctx: &mut *mut StrataContext) -> i32 {
    // SAFETY: both pointers come from live references.
    unsafe { strata_init(cfg, ctx) }
}

fn submit(ctx: *mut StrataContext, bytes: &[u8]) -> i32 {
    // SAFETY: the slice is valid for its length; foreign context pointers are rejected first.
    unsafe { strata_submit(ctx, bytes.as_ptr(), bytes.len()) }
}

fn frame(ctx: *mut StrataContext, out: &mut [u8], written: &mut usize) -> i32 {
    // SAFETY: the event buffer and `written` come from live references.
    unsafe { strata_frame(ctx, 0, out.as_mut_ptr(), out.len(), written) }
}

/// The C ABI holds one context per process, so the whole lifecycle runs in one test.
#[test]
fn lifecycle() {
    assert_eq!(strata_abi_version(), 1);
    let mut ctx: *mut StrataContext = std::ptr::null_mut();
    let cfg = config(c"dev.strata.ffi");

    let mut bad = config(c"dev.strata.ffi");
    bad.struct_size -= 4;
    assert_eq!(init(&bad, &mut ctx), Error::InvalidArgument.code());
    assert_eq!(init(&cfg, &mut ctx), 0);
    let mut second: *mut StrataContext = std::ptr::null_mut();
    assert_eq!(init(&cfg, &mut second), Error::AlreadyInitialized.code());

    let mut b = Buf::new(5);
    b.create(1, crate::schema::enums::node_type::BOX);
    let bytes = b.bytes();
    assert_eq!(submit(ctx, &bytes), 0);
    let mut out = vec![0u8; 4096];
    let mut written = 0usize;
    assert_eq!(
        frame(ctx, &mut out, &mut written),
        3,
        "CAPABILITIES, SYSTEM_SETTINGS, BATCH_APPLIED"
    );
    let (_, events) = decode(&out[..written]);
    assert_eq!(events[2].a, 5);

    assert_eq!(
        submit(std::ptr::dangling_mut(), &bytes),
        Error::InvalidArgument.code()
    );

    // spec 02.4: a panic becomes STRATA_E_INTERNAL and breaks the context
    PANIC_NEXT_FRAME.store(true, Ordering::SeqCst);
    assert_eq!(frame(ctx, &mut out, &mut written), Error::Internal.code());
    assert_eq!(submit(ctx, &bytes), Error::Internal.code());

    strata_shutdown(ctx);
    assert_eq!(submit(ctx, &bytes), Error::ShutDown.code());
    // a new context may be created after shutdown
    assert_eq!(init(&cfg, &mut ctx), 0);
    strata_shutdown(ctx);
}
