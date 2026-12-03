//! Typed Rust binding of Strata, layer 1 (spec 23.3, 23.6): a buffer writer with one method
//! per command and one setter per property, and an event reader. Generated from the schema
//! by `tools/strata_gen.py`; this file only exposes it.
//!
//! Rust apps hand the bytes to `strata_core::Context::submit` or to `strata_submit`.

#[allow(
    clippy::too_many_lines,
    clippy::doc_markdown,
    clippy::cast_possible_truncation,
    clippy::too_many_arguments,
    clippy::unreadable_literal,
    clippy::manual_range_patterns,
    reason = "generated code (spec 23.2); lints apply to the generator's templates"
)]
// the generator owns the layout of its output; `strata_gen.py check` compares it byte for byte
#[rustfmt::skip]
pub mod generated;

pub use generated::ids;
pub use generated::reader::{Event, ReadError, read_events};
pub use generated::writer::{Batch, BulkError, Value, WrongType, string_list};
