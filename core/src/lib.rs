//! Strata core: applies command buffers, keeps the node tree and reports events (spec 01.3).
//!
//! Rust apps use [`Context`] directly; every other language goes through the C ABI in `ffi`
//! (spec 02). Both see exactly the same buffer format (spec 03).
//!
//! Modules depend only on modules listed before them (docs/rules/architecture.md).

pub mod schema;

/// The logging facade of spec 24.4; declared before the modules that use `log!`.
#[macro_use]
mod log;

pub mod parser;

pub mod nodes;
pub mod style;

pub mod resource;

pub mod text;

pub mod layout;

pub mod scene;

pub mod a11y;

pub mod render;

pub mod platform;

pub mod context;

pub mod ffi;

#[cfg(test)]
mod testing;

pub use context::{Config, Context, Error, FrameOutput, Submitter};
