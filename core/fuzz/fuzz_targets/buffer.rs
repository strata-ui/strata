//! Any bytes as a command buffer of a headless context, then a frame (rule N6: the parser
//! and the kernel never panic, loop or grow without bound).
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata::context::init_flags;
use strata::{Config, Context};

thread_local! {
    static CONTEXT: Context = {
        // an empty resource root: paths in fuzzed resources find nothing
        let root = std::env::temp_dir().join("strata-fuzz-empty");
        let _ = std::fs::create_dir_all(&root);
        Context::new(&Config {
            flags: init_flags::HEADLESS,
            app_id: "dev.strata.fuzz".into(),
            app_name: "Fuzz".into(),
            resource_root: Some(root.to_string_lossy().into_owned()),
            ..Config::default()
        })
        .expect("a headless context starts")
    };
}

fuzz_target!(|data: &[u8]| {
    CONTEXT.with(|ctx| {
        let _ = ctx.submit(data);
        let mut events = vec![0u8; 1 << 16];
        let _ = ctx.frame(0, &mut events);
    });
});
