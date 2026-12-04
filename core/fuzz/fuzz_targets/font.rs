//! Any bytes as a font the app registers (`RESOURCE_CREATE` kind `font`, spec 26.2): the text
//! engine reads its faces, and removes them again when the resource is destroyed.
#![no_main]

use std::sync::Arc;

use libfuzzer_sys::fuzz_target;
use strata::resource::{Loaded, decode};
use strata::schema::enums::resource_kind::FONT;
use strata::text::TextEngine;

fuzz_target!(|data: &[u8]| {
    // the decoder's checks come first, as in the core
    let Ok(Loaded::Font(bytes)) = decode(FONT, data) else {
        return;
    };
    let mut text = TextEngine::new(false);
    let _ = text.register_font(1, Arc::clone(&bytes));
    text.unregister_font(1);
});
