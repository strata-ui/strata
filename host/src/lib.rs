//! The parts of `strata-host` that parse data from the network, as a library so the fuzz
//! targets in `host/fuzz` reach them (spec 26.3). The executable is `src/main.rs`.

pub mod ws;
