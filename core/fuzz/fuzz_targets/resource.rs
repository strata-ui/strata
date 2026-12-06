//! Any bytes through every resource decoder (spec 26.2: memory-safe decoders with limits).
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata::resource::decode;

fuzz_target!(|data: &[u8]| {
    // the first byte picks the kind, so one corpus covers all of them
    if let Some((&kind, rest)) = data.split_first() {
        let _ = decode(u32::from(kind % 16), rest);
    }
});
