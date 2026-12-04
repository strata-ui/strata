//! Any bytes as a template file (spec 21.1; rule N6): the KDL parser, the expression parser
//! and the compiler answer every input with a file or an error.
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata::resource::template::compile;

fuzz_target!(|data: &[u8]| {
    let _ = compile(data);
});
