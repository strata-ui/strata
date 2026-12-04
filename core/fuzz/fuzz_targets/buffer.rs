//! Any bytes as command buffers of a headless context, each followed by a frame (rule N6: the
//! parser and the kernel never panic, loop or grow without bound).
//!
//! The input is split into buffers by the lengths in their headers (spec 03.1), so one input
//! can build nodes in one batch and change them in the next. Every input gets a new context:
//! a crash reproduces from its input alone.
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata::context::init_flags;
use strata::{Config, Context};

/// At most this many buffers per input; the rest is ignored.
const MAX_BUFFERS: usize = 32;

fn word(data: &[u8], at: usize) -> usize {
    data.get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

fuzz_target!(|data: &[u8]| {
    // an empty resource root: paths in fuzzed resources find nothing
    let root = std::env::temp_dir().join("strata-fuzz-empty");
    let _ = std::fs::create_dir_all(&root);
    let Ok(ctx) = Context::new(&Config {
        flags: init_flags::HEADLESS,
        app_id: "dev.strata.fuzz".into(),
        app_name: "Fuzz".into(),
        resource_root: Some(root.to_string_lossy().into_owned()),
        ..Config::default()
    }) else {
        return;
    };
    let mut events = vec![0u8; 1 << 16];
    let mut rest = data;
    for _ in 0..MAX_BUFFERS {
        if rest.is_empty() {
            break;
        }
        // data_offset + data_length; a length that does not fit takes the rest
        let len = word(rest, 12).saturating_add(word(rest, 16));
        let len = if (32..=rest.len()).contains(&len) { len } else { rest.len() };
        let (buffer, tail) = rest.split_at(len);
        let _ = ctx.submit(buffer);
        let _ = ctx.frame(0, &mut events);
        rest = tail;
    }
});
