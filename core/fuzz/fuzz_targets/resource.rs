//! Any bytes through every resource decoder (spec 26.2: memory-safe decoders with limits).
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata::resource::{Loaded, MAX_CURSOR_EDGE, decode};

fuzz_target!(|data: &[u8]| {
    // the first byte picks the kind, so one corpus covers all of them
    if let Some((&kind, rest)) = data.split_first() {
        // a `cursor_image` that decodes is small, holds its pixels and has its hot spot inside
        if let Ok(Loaded::Cursor(c)) = decode(u32::from(kind % 16), rest) {
            assert!(c.width <= MAX_CURSOR_EDGE && c.height <= MAX_CURSOR_EDGE);
            assert!(c.hotspot[0] < c.width && c.hotspot[1] < c.height);
            assert_eq!(c.pixels.len(), c.width as usize * c.height as usize * 4);
        }
    }
});
