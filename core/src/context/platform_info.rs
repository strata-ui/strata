//! Payloads of `CAPABILITIES` and `SYSTEM_SETTINGS` (spec 04.4).
//!
//! Platform and feature bits come from the platform backend, and so do the system settings
//! (spec 17.1); headless contexts report fixed ones, which keeps tests reproducible.

use super::events::{Payload, PayloadWriter};
use crate::platform::PlatformInfo;
use crate::platform::settings::SystemSettings;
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

/// System settings structure (spec 04.4).
pub(super) fn system_settings(s: &SystemSettings) -> Payload {
    let mut w = PayloadWriter::default();
    w.u32(s.color_scheme);
    for c in s.accent {
        w.f32(c);
    }
    for c in s.highlight {
        w.f32(c);
    }
    w.u32(s.contrast);
    w.u32(u32::from(s.reduce_motion))
        .u32(u32::from(s.reduce_transparency));
    w.f32(s.text_scale);
    w.u32(s.caret_blink_ms).u32(s.double_click_ms);
    w.f32(s.double_click_distance);
    w.u32(u32::from(s.overlay_scrollbars));
    w.data_ref(s.locale.as_bytes());
    w.data_ref(s.ui_font_family.as_bytes());
    w.f32(s.ui_font_size);
    w.u32(0).u32(0).u32(0);
    w.finish()
}
