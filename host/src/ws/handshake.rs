//! The opening handshake of RFC 6455 section 4.2, server side.

use std::io::{self, BufRead};

use super::digest::{base64, base64_len, sha1};

/// RFC 6455 section 1.3: appended to the client's key before hashing.
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// The request head may be at most this long; a browser's is well below 2 KiB.
pub const MAX_REQUEST: usize = 8 << 10;
/// At most this many header lines.
const MAX_HEADERS: usize = 64;

/// Why a handshake is refused; becomes the HTTP status of the answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// 400: no valid WebSocket upgrade request.
    BadRequest(&'static str),
    /// 426: a WebSocket version other than 13.
    UpgradeRequired,
}

impl Refusal {
    /// The HTTP response that refuses the upgrade; the connection closes afterwards.
    pub fn response(&self) -> String {
        match self {
            Self::BadRequest(reason) => format!(
                "HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Type: text/plain\r\n\
                 Content-Length: {}\r\n\r\n{reason}",
                reason.len()
            ),
            Self::UpgradeRequired => "HTTP/1.1 426 Upgrade Required\r\nConnection: close\r\n\
                 Sec-WebSocket-Version: 13\r\nContent-Length: 0\r\n\r\n"
                .to_owned(),
        }
    }
}

/// `Sec-WebSocket-Accept` for a client's `Sec-WebSocket-Key` (RFC 6455 section 4.2.2).
pub fn accept_key(key: &str) -> String {
    base64(&sha1(format!("{key}{GUID}").as_bytes()))
}

/// The answer that accepts the upgrade.
pub fn accept(key: &str) -> String {
    format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {}\r\n\r\n",
        accept_key(key)
    )
}

/// Reads the request head up to the empty line, at most [`MAX_REQUEST`] bytes; reads nothing
/// past it, so the first frame stays in `input`.
///
/// # Errors
///
/// I/O errors; `InvalidData` for a head that is too long, `UnexpectedEof` for a cut one.
pub fn read_head(input: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    loop {
        let budget = MAX_REQUEST.saturating_sub(head.len());
        if budget == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request head too long",
            ));
        }
        let before = head.len();
        // a line at a time, never more than the budget
        io::Read::take(&mut *input, budget as u64).read_until(b'\n', &mut head)?;
        if head.len() == before {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if head.ends_with(b"\r\n\r\n") || head == b"\r\n" {
            return Ok(head);
        }
    }
}

/// Checks a request head (RFC 6455 section 4.2.1) and returns the client's key.
///
/// # Errors
///
/// The [`Refusal`] to answer with.
pub fn parse(head: &[u8]) -> Result<String, Refusal> {
    let text = std::str::from_utf8(head).map_err(|_| Refusal::BadRequest("not UTF-8"))?;
    let mut lines = text.split("\r\n");
    let request = lines.next().unwrap_or("");
    let mut parts = request.split(' ');
    let (method, target, version) = (parts.next(), parts.next(), parts.next());
    if method != Some("GET") || parts.next().is_some() {
        return Err(Refusal::BadRequest("a GET request is required"));
    }
    if !target.is_some_and(|t| t.starts_with('/')) {
        return Err(Refusal::BadRequest("bad request target"));
    }
    if version != Some("HTTP/1.1") {
        return Err(Refusal::BadRequest("HTTP/1.1 is required"));
    }
    let (mut upgrade, mut connection, mut ws_version, mut key) = (false, false, None, None);
    for (count, line) in lines.take_while(|l| !l.is_empty()).enumerate() {
        if count >= MAX_HEADERS {
            return Err(Refusal::BadRequest("too many headers"));
        }
        let (name, value) = line
            .split_once(':')
            .ok_or(Refusal::BadRequest("malformed header"))?;
        let value = value.trim();
        let has_token = |token: &str| {
            value
                .split(',')
                .any(|t| t.trim().eq_ignore_ascii_case(token))
        };
        match name.to_ascii_lowercase().as_str() {
            "upgrade" => upgrade |= has_token("websocket"),
            "connection" => connection |= has_token("upgrade"),
            "sec-websocket-version" => ws_version = Some(value),
            "sec-websocket-key" if key.is_some() => {
                return Err(Refusal::BadRequest("Sec-WebSocket-Key twice"));
            }
            "sec-websocket-key" => key = Some(value),
            _ => {}
        }
    }
    if !upgrade || !connection {
        return Err(Refusal::BadRequest("not a WebSocket upgrade"));
    }
    if ws_version != Some("13") {
        return Err(Refusal::UpgradeRequired);
    }
    // the key is 16 random bytes in base64 (section 4.1, item 7)
    match key {
        Some(key) if base64_len(key) == Some(16) => Ok(key.to_owned()),
        _ => Err(Refusal::BadRequest(
            "Sec-WebSocket-Key missing or malformed",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_REQUEST, Refusal, accept_key, parse, read_head};

    const SAMPLE: &str = "GET /chat HTTP/1.1\r\nHost: server.example.com\r\nUpgrade: websocket\r\n\
        Connection: keep-alive, Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
        Origin: http://example.com\r\nSec-WebSocket-Version: 13\r\n\r\n";

    #[test]
    fn the_rfc_sample_is_accepted() {
        // RFC 6455 section 1.3
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        let input = [SAMPLE.as_bytes(), &[0x82, 0x00]].concat();
        let mut reader = input.as_slice();
        let head = read_head(&mut reader).unwrap_or_default();
        assert_eq!(head, SAMPLE.as_bytes());
        // the first frame stays unread
        assert_eq!(reader, [0x82, 0x00]);
        assert_eq!(parse(&head), Ok("dGhlIHNhbXBsZSBub25jZQ==".to_owned()));
    }

    #[test]
    fn bad_requests_are_refused() {
        let with = |from: &str, to: &str| parse(SAMPLE.replace(from, to).as_bytes());
        assert!(matches!(with("GET", "POST"), Err(Refusal::BadRequest(_))));
        assert!(matches!(
            with("HTTP/1.1\r\nHost", "HTTP/1.0\r\nHost"),
            Err(Refusal::BadRequest(_))
        ));
        assert!(matches!(
            with("Upgrade: websocket", "Upgrade: h2c"),
            Err(Refusal::BadRequest(_))
        ));
        assert!(matches!(
            with("keep-alive, Upgrade", "keep-alive"),
            Err(Refusal::BadRequest(_))
        ));
        assert_eq!(
            with("Version: 13", "Version: 8"),
            Err(Refusal::UpgradeRequired)
        );
        assert!(matches!(
            with("dGhlIHNhbXBsZSBub25jZQ==", "c2hvcnQ="),
            Err(Refusal::BadRequest(_))
        ));
        assert!(matches!(
            with(
                "Origin:",
                "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nOrigin:"
            ),
            Err(Refusal::BadRequest(_))
        ));
        assert!(matches!(parse(b"\xFF\xFE"), Err(Refusal::BadRequest(_))));
        assert!(
            Refusal::UpgradeRequired
                .response()
                .starts_with("HTTP/1.1 426")
        );
    }

    #[test]
    fn a_long_or_cut_head_is_an_error() {
        let long = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_REQUEST));
        assert!(read_head(&mut long.as_bytes()).is_err());
        assert!(read_head(&mut b"GET / HTTP/1.1\r\nHost: x\r\n".as_slice()).is_err());
    }
}
