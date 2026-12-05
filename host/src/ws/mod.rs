//! WebSocket transport of `strata-host` (spec 20.1, 20.3): RFC 6455 written out here, since
//! it needs no more than SHA-1, base64 and a frame reader. Every protocol message travels as
//! exactly one binary message.

pub mod digest;
pub mod frame;
pub mod handshake;
