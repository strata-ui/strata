//! Typed Rust binding of Strata, layer 1 (spec 23.3, 23.6): a buffer writer with one method
//! per command and one setter per property, an event reader, typed enums, flag sets and
//! events (spec 23.5) and queries as futures. Generated from the schema by
//! `tools/strata_gen.py`; this file only exposes it.
//!
//! Rust apps hand the bytes to `strata_core::Context::submit`, to `strata_submit` of a
//! prebuilt library or to `strata-host`.
//!
//! [`read_events`] yields raw [`Event`] records; [`events::Event::from_raw`] types them:
//!
//! ```
//! use strata_binding::{enums::FlexDirection, enums::State, events, ids};
//!
//! assert_eq!(FlexDirection::RowReverse.value(), ids::flex_direction::ROW_REVERSE);
//! assert!((State::HOVER | State::FOCUS_VISIBLE).contains(State::HOVER));
//! let raw = strata_binding::Event {
//!     ty: ids::event_type::BATCH_APPLIED,
//!     sub: 0,
//!     node: 0,
//!     a: 7,
//!     b: 0,
//!     v: [0; 4],
//!     data: None,
//! };
//! assert_eq!(events::Event::from_raw(&raw), events::Event::BatchApplied { a: 7, b: 0 });
//! ```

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

pub use generated::queries::{Queries, QueryFuture};
pub use generated::reader::{Event, ReadError, read_events};
pub use generated::writer::{Batch, BulkError, Value, WrongType, string_list};
pub use generated::{enums, events, ids};
