//! Any text as SVG path data (spec 05.1 `path_data`; rule N6): parsing ends with a path or
//! nothing, with bounded work.
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata::render::parse_path;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = parse_path(text);
    }
});
