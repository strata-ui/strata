//! Any bytes as the files of a style package (spec 22.1; rule N6): `style.kdl` with the
//! meta style, `extends` and the accent (spec 22.3, 22.6), and the manifest `widgets.kdl`
//! answer every input with a style or an error.
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata::resource::style::{SYSTEM_ACCENT, load, parse, parse_manifest};

fuzz_target!(|data: &[u8]| {
    let _ = parse(data);
    let _ = load(data, SYSTEM_ACCENT);
    if let Ok(widgets) = parse_manifest(data) {
        // spec 26.2: no file of the manifest leaves the style
        for widget in widgets {
            let file = &widget.file;
            assert!(
                !file.starts_with('/')
                    && !file.contains('\\')
                    && !file.split('/').any(|p| p == ".." || p.contains(':'))
            );
        }
    }
});
