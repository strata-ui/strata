//! Payloads of `CAPABILITIES` and `SYSTEM_SETTINGS` (spec 04.4) for the headless platform.
//!
//! Real platforms will report through `platform` (spec 17); headless mode reports fixed values
//! so tests are reproducible on every machine (spec 14, 27.1).

use super::events::{Payload, PayloadWriter};
use crate::schema::enums;

/// Capabilities structure (spec 04.4). Headless supports multiple windows and nothing else.
pub(super) fn capabilities(headless: bool, renderer: u32) -> Payload {
    let mut w = PayloadWriter::default();
    let platform = if headless {
        enums::platform::HEADLESS
    } else {
        current_platform()
    };
    w.u32(platform).u32(0).u32(0).u32(0);
    w.u32(renderer);
    w.u32(1 << 0).u32(0); // feature bit 0: multiple windows
    w.u32(1 << enums::backdrop::NONE);
    w.u32(16_384);
    w.data_ref(b"");
    w.data_ref(env!("CARGO_PKG_VERSION").as_bytes());
    w.u32(0).u32(0).u32(0).u32(0);
    w.finish()
}

fn current_platform() -> u32 {
    if cfg!(target_os = "windows") {
        enums::platform::WINDOWS
    } else if cfg!(target_os = "macos") {
        enums::platform::MACOS
    } else if cfg!(target_os = "android") {
        enums::platform::ANDROID
    } else if cfg!(target_os = "ios") {
        enums::platform::IOS
    } else if cfg!(target_family = "wasm") {
        enums::platform::WEB_CANVAS
    } else {
        enums::platform::LINUX_WAYLAND
    }
}

/// System settings structure (spec 04.4) with the fixed headless defaults.
pub(super) fn system_settings() -> Payload {
    let mut w = PayloadWriter::default();
    w.u32(enums::color_scheme::LIGHT);
    for c in [0.0, 0.47, 0.84, 1.0] {
        w.f32(c);
    }
    for c in [0.0, 0.47, 0.84, 0.35] {
        w.f32(c);
    }
    w.u32(enums::contrast::NORMAL);
    w.u32(0).u32(0); // reduce_motion, reduce_transparency
    w.f32(1.0);
    w.u32(530).u32(500); // caret blink, double click
    w.f32(4.0);
    w.u32(0); // overlay scrollbars
    w.data_ref(b"en-US");
    w.data_ref(b"Inter");
    w.f32(14.0);
    w.u32(0).u32(0).u32(0);
    w.finish()
}
