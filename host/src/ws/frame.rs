//! The framing of RFC 6455 section 5, server side: masked frames in, unmasked frames out.
//!
//! Reading is total (rule N6): every length is checked before anything is read, a message
//! grows only with the bytes that arrive and never past the limit given to [`Reader::new`].

use std::io::{self, Read, Write};

/// Frame opcodes (RFC 6455 section 5.2).
pub mod opcode {
    /// A further fragment of a message.
    pub const CONTINUATION: u8 = 0x0;
    /// A text message.
    pub const TEXT: u8 = 0x1;
    /// A binary message.
    pub const BINARY: u8 = 0x2;
    /// Closes the connection.
    pub const CLOSE: u8 = 0x8;
    /// Asks for a `PONG`.
    pub const PING: u8 = 0x9;
    /// Answers a `PING`.
    pub const PONG: u8 = 0xA;
}

/// Close status codes (RFC 6455 section 7.4.1).
pub mod status {
    /// Normal closure.
    pub const NORMAL: u16 = 1000;
    /// The peer broke the protocol.
    pub const PROTOCOL_ERROR: u16 = 1002;
    /// A kind of data the endpoint does not accept (text frames here).
    pub const UNSUPPORTED_DATA: u16 = 1003;
    /// A message larger than the endpoint accepts.
    pub const TOO_BIG: u16 = 1009;
}

/// Control frames carry at most this much (section 5.5).
const MAX_CONTROL: u64 = 125;

/// What [`Reader::next`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    /// A complete binary message.
    Binary(Vec<u8>),
    /// A complete text message (not checked for UTF-8; the host refuses text).
    Text(Vec<u8>),
    /// A ping with its payload, to be echoed in a pong.
    Ping(Vec<u8>),
    /// A pong.
    Pong,
    /// A close frame with its status code, if it had one.
    Close(Option<u16>),
}

/// Why the stream broke the protocol; the close status to answer with.
#[derive(Debug, PartialEq, Eq)]
pub struct Violation {
    /// Close status for the answer.
    pub status: u16,
    /// What was wrong.
    pub reason: &'static str,
}

fn violation(status: u16, reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, Violation { status, reason })
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason)
    }
}

impl std::error::Error for Violation {}

impl Violation {
    /// The violation inside an error from [`Reader::next`], if it is one.
    pub fn of(error: &io::Error) -> Option<&Self> {
        error.get_ref().and_then(|e| e.downcast_ref())
    }
}

/// Reads client frames and joins fragments into messages.
#[derive(Debug)]
pub struct Reader {
    max_message: u64,
    /// Opcode and bytes of a fragmented message still open.
    partial: Option<(u8, Vec<u8>)>,
}

impl Reader {
    /// A reader that accepts data messages of at most `max_message` bytes.
    pub fn new(max_message: u64) -> Self {
        Self {
            max_message,
            partial: None,
        }
    }

    /// The next message; `Ok(None)` when the stream ends cleanly between frames. Control frames
    /// in the middle of a fragmented message come out at once (section 5.4).
    ///
    /// # Errors
    ///
    /// I/O errors; `InvalidData` with a [`Violation`] for a frame that breaks RFC 6455 or the
    /// size limit, `UnexpectedEof` for a stream that ends inside a frame or a message.
    pub fn next(&mut self, input: &mut impl Read) -> io::Result<Option<Message>> {
        loop {
            let mut head = [0; 2];
            match read_start(input, &mut head)? {
                Start::End if self.partial.is_none() => return Ok(None),
                Start::End => return Err(io::ErrorKind::UnexpectedEof.into()),
                Start::Read => {}
            }
            let fin = head[0] & 0x80 != 0;
            let code = head[0] & 0x0F;
            if head[0] & 0x70 != 0 {
                return Err(violation(status::PROTOCOL_ERROR, "reserved bits set"));
            }
            // section 5.1: a client masks every frame
            if head[1] & 0x80 == 0 {
                return Err(violation(status::PROTOCOL_ERROR, "unmasked client frame"));
            }
            let length = read_length(input, head[1] & 0x7F)?;
            let control = code & 0x8 != 0;
            if control && (!fin || length > MAX_CONTROL) {
                return Err(violation(status::PROTOCOL_ERROR, "bad control frame"));
            }
            let held = self.partial.as_ref().map_or(0, |(_, b)| b.len() as u64);
            if !control && held.saturating_add(length) > self.max_message {
                return Err(violation(status::TOO_BIG, "message too large"));
            }
            let mut mask = [0; 4];
            input.read_exact(&mut mask)?;
            let (message_code, mut payload) = match code {
                opcode::CONTINUATION => match self.partial.take() {
                    Some(open) => open,
                    None => return Err(violation(status::PROTOCOL_ERROR, "stray continuation")),
                },
                opcode::TEXT | opcode::BINARY if self.partial.is_some() => {
                    return Err(violation(
                        status::PROTOCOL_ERROR,
                        "message inside a message",
                    ));
                }
                opcode::TEXT | opcode::BINARY | opcode::CLOSE | opcode::PING | opcode::PONG => {
                    (code, Vec::new())
                }
                _ => return Err(violation(status::PROTOCOL_ERROR, "unknown opcode")),
            };
            let start = payload.len();
            // grows with what arrives, so a lying length cannot allocate ahead
            input.take(length).read_to_end(&mut payload)?;
            if (payload.len() - start) as u64 != length {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            for (i, byte) in payload[start..].iter_mut().enumerate() {
                *byte ^= mask[i % 4];
            }
            match message_code {
                opcode::PING => return Ok(Some(Message::Ping(payload))),
                opcode::PONG => return Ok(Some(Message::Pong)),
                opcode::CLOSE => return close(&payload).map(Some),
                _ if !fin => {
                    self.partial = Some((message_code, payload));
                }
                opcode::TEXT => return Ok(Some(Message::Text(payload))),
                _ => return Ok(Some(Message::Binary(payload))),
            }
        }
    }
}

enum Start {
    Read,
    End,
}

/// Reads the two head bytes; a stream that ends before the first is a clean end.
fn read_start(input: &mut impl Read, head: &mut [u8; 2]) -> io::Result<Start> {
    let mut got = 0;
    while got < head.len() {
        match input.read(&mut head[got..]) {
            Ok(0) if got == 0 => return Ok(Start::End),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Start::Read)
}

/// The payload length of section 5.2, in its shortest form only.
fn read_length(input: &mut impl Read, short: u8) -> io::Result<u64> {
    match short {
        126 => {
            let mut b = [0; 2];
            input.read_exact(&mut b)?;
            let length = u64::from(u16::from_be_bytes(b));
            if length < 126 {
                return Err(violation(status::PROTOCOL_ERROR, "length not minimal"));
            }
            Ok(length)
        }
        127 => {
            let mut b = [0; 8];
            input.read_exact(&mut b)?;
            let length = u64::from_be_bytes(b);
            if length >> 63 != 0 || u16::try_from(length).is_ok() {
                return Err(violation(status::PROTOCOL_ERROR, "bad 64-bit length"));
            }
            Ok(length)
        }
        n => Ok(u64::from(n)),
    }
}

/// A close frame's payload: nothing, or a status code and a UTF-8 reason (section 5.5.1).
fn close(payload: &[u8]) -> io::Result<Message> {
    match payload {
        [] => Ok(Message::Close(None)),
        [a, b, reason @ ..] if std::str::from_utf8(reason).is_ok() => {
            let code = u16::from_be_bytes([*a, *b]);
            // section 7.4: only these codes may appear on the wire
            if matches!(code, 1000..=1003 | 1007..=1011 | 3000..=4999) {
                Ok(Message::Close(Some(code)))
            } else {
                Err(violation(status::PROTOCOL_ERROR, "bad close code"))
            }
        }
        _ => Err(violation(status::PROTOCOL_ERROR, "bad close payload")),
    }
}

/// Writes one unmasked frame with `fin` set and flushes.
///
/// # Errors
///
/// I/O errors.
pub fn write(output: &mut impl Write, code: u8, payload: &[u8]) -> io::Result<()> {
    let mut head = Vec::with_capacity(10);
    head.push(0x80 | code);
    match u16::try_from(payload.len()) {
        Ok(n) if n < 126 => head.push(u8::try_from(n).unwrap_or(0)),
        Ok(n) => {
            head.push(126);
            head.extend(n.to_be_bytes());
        }
        Err(_) => {
            head.push(127);
            head.extend((payload.len() as u64).to_be_bytes());
        }
    }
    output.write_all(&head)?;
    output.write_all(payload)?;
    output.flush()
}

/// Writes a close frame with `code`.
///
/// # Errors
///
/// I/O errors.
pub fn write_close(output: &mut impl Write, code: u16) -> io::Result<()> {
    write(output, opcode::CLOSE, &code.to_be_bytes())
}

#[cfg(test)]
mod tests {
    use super::{Message, Reader, Violation, opcode, status, write};

    /// A client frame: masked with a fixed key.
    fn client(first: u8, payload: &[u8]) -> Vec<u8> {
        let mask = [0x37, 0xFA, 0x21, 0x3D];
        let mut out = vec![first];
        match payload.len() {
            n @ 0..126 => out.push(0x80 | u8::try_from(n).unwrap_or(0)),
            n @ 126..65536 => {
                out.push(0x80 | 0x7E);
                out.extend(u16::try_from(n).unwrap_or(0).to_be_bytes());
            }
            n => {
                out.push(0x80 | 0x7F);
                out.extend((n as u64).to_be_bytes());
            }
        }
        out.extend(mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        out
    }

    fn status_of(result: std::io::Result<Option<Message>>) -> Option<u16> {
        result
            .err()
            .as_ref()
            .and_then(Violation::of)
            .map(|v| v.status)
    }

    #[test]
    fn messages_and_fragments_are_read() {
        let mut stream = client(0x80 | opcode::BINARY, b"hello");
        stream.extend(client(opcode::BINARY, b"frag"));
        // a control frame inside a fragmented message comes out at once
        stream.extend(client(0x80 | opcode::PING, b"p"));
        stream.extend(client(opcode::CONTINUATION, b"men"));
        stream.extend(client(0x80 | opcode::CONTINUATION, b"ted"));
        stream.extend(client(0x80 | opcode::BINARY, &[7; 300]));
        stream.extend(client(0x80 | opcode::BINARY, &vec![9; 70_000]));
        stream.extend(client(0x80 | opcode::CLOSE, &[0x03, 0xE8, b'o', b'k']));
        let mut input = stream.as_slice();
        let mut reader = Reader::new(1 << 20);
        let mut next = || reader.next(&mut input).ok().flatten();
        assert_eq!(next(), Some(Message::Binary(b"hello".to_vec())));
        assert_eq!(next(), Some(Message::Ping(b"p".to_vec())));
        assert_eq!(next(), Some(Message::Binary(b"fragmented".to_vec())));
        assert_eq!(next(), Some(Message::Binary(vec![7; 300])));
        assert_eq!(next(), Some(Message::Binary(vec![9; 70_000])));
        assert_eq!(next(), Some(Message::Close(Some(status::NORMAL))));
        assert_eq!(next(), None);
    }

    #[test]
    fn protocol_violations_are_errors() {
        let check = |stream: Vec<u8>, expected: u16| {
            let mut reader = Reader::new(1000);
            let mut input = stream.as_slice();
            let mut result = reader.next(&mut input);
            while let Ok(Some(_)) = result {
                result = reader.next(&mut input);
            }
            assert_eq!(status_of(result), Some(expected), "{stream:02x?}");
        };
        let protocol = status::PROTOCOL_ERROR;
        // unmasked
        check(vec![0x82, 0x01, 0x00], protocol);
        check(client(0x80 | 0x40 | opcode::BINARY, b""), protocol);
        check(client(0x80 | 0x3, b""), protocol);
        check(client(0x80 | opcode::CONTINUATION, b"x"), protocol);
        check(client(opcode::PING, b""), protocol);
        check(client(0x80 | opcode::PING, &[0; 126]), protocol);
        check(client(0x80 | opcode::CLOSE, &[3]), protocol);
        check(client(0x80 | opcode::CLOSE, &[3, 0xE8, 0xFF]), protocol);
        // close codes that must not appear on the wire (section 7.4)
        for code in [0_u16, 5, 999, 1004, 1005, 1006, 1012, 1015, 2999, 5000] {
            check(client(0x80 | opcode::CLOSE, &code.to_be_bytes()), protocol);
        }
        let mut nested = client(opcode::BINARY, b"a");
        nested.extend(client(0x80 | opcode::TEXT, b"b"));
        check(nested, protocol);
        // lengths in a longer form than needed
        check(vec![0x82, 0x80 | 0x7E, 0, 5, 0, 0, 0, 0], protocol);
        check(
            vec![0x82, 0x80 | 0x7F, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0],
            protocol,
        );
        check(vec![0x82, 0x80 | 0x7F, 0x80, 0, 0, 0, 0, 0, 0, 0], protocol);
        check(client(0x80 | opcode::BINARY, &[0; 1001]), status::TOO_BIG);
        // the limit counts every fragment of a message
        let mut split = client(opcode::BINARY, &[0; 600]);
        split.extend(client(0x80 | opcode::CONTINUATION, &[0; 600]));
        check(split, status::TOO_BIG);
    }

    #[test]
    fn cut_streams_are_errors_and_a_lying_length_allocates_nothing_ahead() {
        let whole = client(0x80 | opcode::BINARY, b"abcdef");
        for cut in 1..whole.len() {
            let mut input = &whole[..cut];
            assert!(Reader::new(100).next(&mut input).is_err(), "{cut}");
        }
        // an open fragmented message at the end of the stream is cut too
        let open = client(opcode::BINARY, b"a");
        assert!(Reader::new(100).next(&mut open.as_slice()).is_err());
        // claims 2^62 bytes, has 4
        let mut liar = vec![0x82, 0x80 | 0x7F, 0x40, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4];
        liar.extend([0; 4]);
        assert!(Reader::new(u64::MAX).next(&mut liar.as_slice()).is_err());
    }

    #[test]
    fn any_bytes_end_in_a_message_an_end_or_an_error() {
        // a small xorshift generator: the same inputs every run
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut byte = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        };
        for _ in 0..2000 {
            let len = usize::from(byte()) % 64;
            let mut stream: Vec<u8> = (0..len).map(|_| byte()).collect();
            // mostly well-formed heads, so the reader gets past the first checks
            if let Some(first) = stream.first_mut() {
                *first &= 0x8F;
            }
            let mut input = stream.as_slice();
            let mut reader = Reader::new(256);
            let mut steps = 0;
            while let Ok(Some(_)) = reader.next(&mut input) {
                steps += 1;
                assert!(steps <= len, "no progress");
            }
        }
    }

    #[test]
    fn server_frames_are_unmasked_with_minimal_lengths() {
        let mut out = Vec::new();
        let _ = write(&mut out, opcode::BINARY, &[1; 5]);
        assert_eq!(&out[..2], [0x82, 5]);
        out.clear();
        let _ = write(&mut out, opcode::BINARY, &[1; 200]);
        assert_eq!(&out[..4], [0x82, 126, 0, 200]);
        out.clear();
        let _ = write(&mut out, opcode::BINARY, &vec![1; 70_000]);
        assert_eq!(&out[..10], [0x82, 127, 0, 0, 0, 0, 0, 1, 0x11, 0x70]);
        assert_eq!(out.len(), 70_010);
    }
}
