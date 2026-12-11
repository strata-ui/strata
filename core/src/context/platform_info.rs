//! Payloads of `CAPABILITIES` and `SYSTEM_SETTINGS` (spec 04.4).
//!
//! Platform and feature bits come from the platform backend. System settings are fixed values
//! for now (reading them from the OS is spec 17 work), which keeps headless tests reproducible.

use super::events::{Payload, PayloadWriter};
use crate::platform::PlatformInfo;
use crate::schema::enums;

/// Capabilities structure (spec 04.4). Feature bits come from the platform backend.
pub(super) fn capabilities(info: PlatformInfo, renderer: u32) -> Payload {
    let mut w = PayloadWriter::default();
    w.u32(info.platform).u32(0).u32(0).u32(0);
    w.u32(renderer);
    let [lo, hi] =
        [info.features & 0xFFFF_FFFF, info.features >> 32].map(|x| u32::try_from(x).unwrap_or(0));
    w.u32(lo).u32(hi);
    w.u32(1 << enums::backdrop::NONE);
    w.u32(16_384);
    w.data_ref(b"");
    w.data_ref(env!("CARGO_PKG_VERSION").as_bytes());
    w.u32(0).u32(0).u32(0).u32(0);
    w.finish()
}

/// System settings structure (spec 04.4) with the fixed headless defaults.
/// The selection color reported in `SYSTEM_SETTINGS` until the platform's is read.
pub(crate) const SELECTION: [f32; 4] = [0.0, 0.47, 0.84, 0.35];

/// The caret blink interval reported in `SYSTEM_SETTINGS` (ms; 0 = steady).
pub(crate) const CARET_BLINK_MS: u32 = 530;

/// The locale `SYSTEM_SETTINGS` reports (fixed until the platform's is read).
pub(super) fn locale() -> String {
    "en-US".to_owned()
}

pub(super) fn system_settings() -> Payload {
    let mut w = PayloadWriter::default();
    w.u32(enums::color_scheme::LIGHT);
    for c in crate::resource::style::SYSTEM_ACCENT {
        w.f32(c);
    }
    for c in SELECTION {
        w.f32(c);
    }
    w.u32(enums::contrast::NORMAL);
    w.u32(0).u32(0); // reduce_motion, reduce_transparency
    w.f32(1.0);
    w.u32(CARET_BLINK_MS).u32(500); // caret blink, double click
    w.f32(4.0);
    w.u32(0); // overlay scrollbars
    w.data_ref(b"en-US");
    w.data_ref(b"Inter");
    w.f32(14.0);
    w.u32(0).u32(0).u32(0);
    w.finish()
}
