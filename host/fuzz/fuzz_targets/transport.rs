//! Any bytes as the stream of a transport connection (spec 20.3; rule N6): the framing of
//! strata-host reads message after message until the end or an error, never panics, and
//! never allocates more than the bytes that arrived. Every message read writes back to the
//! same bytes.
#![no_main]

use libfuzzer_sys::fuzz_target;

// strata-host is a binary crate: the framing module is compiled in here as it is.
#[expect(
    dead_code,
    reason = "the fuzz target uses only the reader and the writer"
)]
#[path = "../../src/protocol.rs"]
mod protocol;

fuzz_target!(|data: &[u8]| {
    // the first byte picks a small limit, as for HELLO, or the full one
    let Some((&pick, stream)) = data.split_first() else {
        return;
    };
    let mut input = stream;
    let mut consumed = 0;
    loop {
        let before = input.len();
        let message = if pick & 1 == 0 {
            protocol::read(&mut input)
        } else {
            protocol::read_limited(&mut input, u32::from(pick) << 4)
        };
        let Ok(Some(message)) = message else {
            break;
        };
        let mut written = Vec::new();
        assert!(protocol::write(&mut written, message.kind, &message.payload).is_ok());
        // the reserved bytes are not kept, so compare length, kind and payload
        let frame = &stream[consumed..consumed + (before - input.len())];
        assert_eq!(written.len(), frame.len());
        assert_eq!(written[..5], frame[..5]);
        assert_eq!(written[8..], frame[8..]);
        consumed += before - input.len();
    }
});
