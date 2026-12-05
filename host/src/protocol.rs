//! Framing of spec 20.3: `u32 length`, `u8 kind`, three reserved bytes, the payload.

use std::io::{self, Read, Write};

/// Message kinds (spec 20.3).
pub(crate) mod kind {
    pub(crate) const HELLO: u8 = 1;
    pub(crate) const HELLO_ACK: u8 = 2;
    pub(crate) const COMMANDS: u8 = 3;
    pub(crate) const EVENTS: u8 = 4;
    pub(crate) const PING: u8 = 5;
    pub(crate) const PONG: u8 = 6;
    pub(crate) const CLOSE: u8 = 7;
}

/// Largest message accepted: one command buffer can be no larger (spec 05.7 limits the data
/// area; this bounds what one read allocates).
pub(crate) const MAX_MESSAGE: u32 = 256 << 20;

/// One message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Message {
    pub(crate) kind: u8,
    pub(crate) payload: Vec<u8>,
}

/// Reads one message; `Ok(None)` at a clean end of the stream.
///
/// # Errors
///
/// I/O errors, and `InvalidData` for a length below 4 or above [`MAX_MESSAGE`].
pub(crate) fn read(input: &mut impl Read) -> io::Result<Option<Message>> {
    read_limited(input, MAX_MESSAGE)
}

/// [`read`] with a smaller limit (HELLO).
///
/// # Errors
///
/// As [`read`]; a stream that ends inside the length is `UnexpectedEof`, not a clean end.
pub(crate) fn read_limited(input: &mut impl Read, max: u32) -> io::Result<Option<Message>> {
    let mut length = [0; 4];
    let mut got = 0;
    while got < length.len() {
        match input.read(&mut length[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let length = u32::from_le_bytes(length);
    if !(4..=max).contains(&length) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message length {length} outside 4..={max}"),
        ));
    }
    let mut head = [0; 4];
    input.read_exact(&mut head)?;
    let rest = usize::try_from(length - 4).map_err(io::Error::other)?;
    let mut payload = Vec::new();
    // grows with what arrives, so a lying length cannot allocate ahead
    input.take(rest as u64).read_to_end(&mut payload)?;
    if payload.len() != rest {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(Message {
        kind: head[0],
        payload,
    }))
}

/// Whether `bytes` hold exactly one message with a valid length (spec 20.3: with WebSocket
/// every message is exactly one binary frame).
pub(crate) fn is_one_message(bytes: &[u8]) -> bool {
    let Some(length) = bytes.first_chunk::<4>().map(|l| u32::from_le_bytes(*l)) else {
        return false;
    };
    (4..=MAX_MESSAGE).contains(&length)
        && usize::try_from(length).ok() == bytes.len().checked_sub(4)
}

/// Writes one message and flushes.
///
/// # Errors
///
/// I/O errors, and `InvalidInput` for a payload too large to frame.
pub(crate) fn write(output: &mut impl Write, kind: u8, payload: &[u8]) -> io::Result<()> {
    let length = u32::try_from(payload.len() + 4)
        .ok()
        .filter(|l| *l <= MAX_MESSAGE)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "payload too large"))?;
    let mut head = [0; 8];
    head[..4].copy_from_slice(&length.to_le_bytes());
    head[4] = kind;
    output.write_all(&head)?;
    output.write_all(payload)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::{Message, is_one_message, kind, read, write};

    #[test]
    fn messages_round_trip_and_bad_lengths_are_refused() {
        let mut buf = Vec::new();
        write(&mut buf, kind::PING, &[]).unwrap_or_default();
        write(&mut buf, kind::COMMANDS, b"abc").unwrap_or_default();
        let mut input = buf.as_slice();
        assert_eq!(
            read(&mut input).ok().flatten(),
            Some(Message {
                kind: kind::PING,
                payload: Vec::new()
            })
        );
        assert_eq!(
            read(&mut input).ok().flatten().map(|m| m.payload),
            Some(b"abc".to_vec())
        );
        assert!(matches!(read(&mut input), Ok(None)));
        // length 3 is below the header, a cut payload is an error
        assert!(read(&mut [3, 0, 0, 0, 1, 0, 0, 0].as_slice()).is_err());
        assert!(read(&mut [9, 0, 0, 0, 3, 0, 0, 0, 1].as_slice()).is_err());
        assert!(read(&mut [0xFF, 0xFF, 0xFF, 0xFF].as_slice()).is_err());
        // a stream that ends inside the length is cut, not a clean end
        assert!(read(&mut [9, 0].as_slice()).is_err());
        assert!(is_one_message(&[4, 0, 0, 0, 5, 0, 0, 0]));
        assert!(is_one_message(&[5, 0, 0, 0, 3, 0, 0, 0, 1]));
        assert!(!is_one_message(&[5, 0, 0, 0, 3, 0, 0, 0]));
        assert!(!is_one_message(&[
            4, 0, 0, 0, 5, 0, 0, 0, 4, 0, 0, 0, 5, 0, 0, 0
        ]));
        assert!(!is_one_message(&[3, 0, 0]));
    }
}
