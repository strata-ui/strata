//! Any bytes through the WebSocket transport (spec 20.3): as a handshake request and as a
//! stream of client frames. Every input ends in a request, a refusal, messages, an end or an
//! error, never in a panic, a hang or unbounded memory (rule N6).
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata_host::ws::{frame, handshake};

fuzz_target!(|data: &[u8]| {
    let mut input = data;
    if let Ok(head) = handshake::read_head(&mut input) {
        assert!(head.len() <= handshake::MAX_REQUEST);
        if let Ok(key) = handshake::parse(&head) {
            let _ = handshake::accept(&key);
        }
    }
    // a small limit, so the size checks are reached as well
    let mut reader = frame::Reader::new(4096);
    let mut input = data;
    while let Ok(Some(message)) = reader.next(&mut input) {
        if let frame::Message::Binary(bytes) | frame::Message::Text(bytes) = message {
            assert!(bytes.len() <= 4096);
        }
    }
});
