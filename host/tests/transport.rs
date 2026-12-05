//! `strata-host` as a process (spec 20.2, 20.3): HELLO, commands, events, PING, CLOSE, the
//! token and the remote file policy.
#![expect(
    clippy::unwrap_used,
    clippy::disallowed_types,
    clippy::panic,
    reason = "tests fail loudly; the TCP test talks to the host like a client (N7 exception)"
)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use strata_binding::{Batch, ids, read_events};

const HELLO: u8 = 1;
const HELLO_ACK: u8 = 2;
const COMMANDS: u8 = 3;
const EVENTS: u8 = 4;
const PING: u8 = 5;
const PONG: u8 = 6;
const CLOSE: u8 = 7;
const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn send(out: &mut impl Write, kind: u8, payload: &[u8]) {
    let length = u32::try_from(payload.len() + 4).unwrap();
    out.write_all(&length.to_le_bytes()).unwrap();
    out.write_all(&[kind, 0, 0, 0]).unwrap();
    out.write_all(payload).unwrap();
    out.flush().unwrap();
}

/// The next message, or `None` at the end of the stream.
fn receive(input: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    let mut head = [0; 8];
    input.read_exact(&mut head).ok()?;
    let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let mut payload = vec![0; usize::try_from(length).unwrap() - 4];
    input.read_exact(&mut payload).ok()?;
    Some((head[4], payload))
}

fn hello(token: Option<&str>) -> Vec<u8> {
    serde_json::json!({
        "protocol": 1,
        "format_version": 1,
        "schema_version": "1.0.0-draft.2",
        "token": token,
        "client": "strata-host tests",
        "config": { "app_id": "dev.strata.tests.host", "app_name": "Host test", "flags": 2 },
    })
    .to_string()
    .into_bytes()
}

fn ack(payload: &[u8]) -> serde_json::Value {
    serde_json::from_slice(payload).unwrap()
}

/// Reads messages until an EVENTS message carries `BATCH_APPLIED` for `batch`.
fn until_applied(input: &mut impl Read, batch: u32) {
    while let Some((kind, payload)) = receive(input) {
        if kind == EVENTS {
            let (_, events) = read_events(&payload).unwrap();
            if events
                .iter()
                .any(|e| e.ty == ids::event_type::BATCH_APPLIED && e.a == batch)
            {
                return;
            }
        }
    }
    panic!("the host ended before batch {batch} was applied");
}

fn stdio_host() -> (Child, ChildStdin, ChildStdout) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_strata-host"))
        .args(["--listen", "stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    (child, stdin, stdout)
}

#[test]
fn a_stdio_session_applies_commands_answers_pings_and_closes() {
    let (mut child, mut to_host, mut from_host) = stdio_host();
    send(&mut to_host, HELLO, &hello(None));
    let (kind, payload) = receive(&mut from_host).unwrap();
    assert_eq!(kind, HELLO_ACK);
    let answer = ack(&payload);
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["format_version"], 1);
    let mut batch = Batch::new(5, 0);
    batch.create(1, ids::node_type::BOX);
    send(&mut to_host, COMMANDS, &batch.finish());
    until_applied(&mut from_host, 5);
    send(&mut to_host, PING, &[]);
    loop {
        let (kind, _) = receive(&mut from_host).unwrap();
        if kind == PONG {
            break;
        }
    }
    send(&mut to_host, CLOSE, b"done");
    drop(to_host);
    assert!(child.wait().unwrap().success());
}

#[test]
fn the_first_message_must_be_a_valid_hello() {
    let (mut child, mut to_host, mut from_host) = stdio_host();
    let mut text: serde_json::Value = serde_json::from_slice(&hello(None)).unwrap();
    text["format_version"] = 99.into();
    send(&mut to_host, HELLO, text.to_string().as_bytes());
    let (kind, payload) = receive(&mut from_host).unwrap();
    assert_eq!(kind, HELLO_ACK);
    assert_eq!(ack(&payload)["ok"], false);
    assert_eq!(receive(&mut from_host).map(|m| m.0), Some(CLOSE));
    drop(to_host);
    assert!(child.wait().unwrap().success());
}

#[test]
fn tcp_needs_the_token_and_blocks_files() {
    let dir = std::env::temp_dir().join(format!("strata-host-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let token_file = dir.join("token.txt");
    std::fs::write(&token_file, TOKEN).unwrap();
    let mut host = Command::new(env!("CARGO_BIN_EXE_strata-host"))
        .args(["--listen", "tcp://127.0.0.1:0", "--token-file"])
        .arg(&token_file)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(host.stderr.take().unwrap());
    let mut line = String::new();
    log.read_line(&mut line).unwrap();
    let address = line.trim().rsplit("tcp://").next().unwrap().to_owned();

    // a wrong token is refused
    let mut stream = TcpStream::connect(&address).unwrap();
    send(&mut stream, HELLO, &hello(Some("guess")));
    let (kind, payload) = receive(&mut stream).unwrap();
    assert_eq!(kind, HELLO_ACK);
    assert_eq!(ack(&payload)["error"], "wrong token");

    // the right token connects; a resource by path is blocked over the network
    let mut stream = TcpStream::connect(&address).unwrap();
    send(&mut stream, HELLO, &hello(Some(TOKEN)));
    let (kind, payload) = receive(&mut stream).unwrap();
    assert_eq!(
        (kind, ack(&payload)["ok"].clone()),
        (HELLO_ACK, true.into())
    );
    let mut batch = Batch::new(7, 0);
    batch.create(1, ids::node_type::BOX);
    send(&mut stream, COMMANDS, &batch.finish());
    until_applied(&mut stream, 7);
    let mut batch = Batch::new(8, 0);
    let path = token_file.to_string_lossy().into_owned();
    let [offset, length] = batch.data(path.as_bytes());
    batch.record(
        ids::op::RESOURCE_CREATE,
        0,
        2,
        ids::resource_kind::IMAGE,
        ids::resource_flags::DATA_IS_PATH,
        [offset, length, 0, 0],
    );
    send(&mut stream, COMMANDS, &batch.finish());
    let closed = loop {
        match receive(&mut stream) {
            Some((CLOSE, reason)) => break String::from_utf8(reason).unwrap(),
            Some(_) => {}
            None => panic!("the host ended without CLOSE"),
        }
    };
    assert!(closed.contains("data_is_path"), "{closed}");
    host.kill().unwrap();
    let _ = host.wait();
    let _ = std::fs::remove_dir_all(dir);
}

/// A WebSocket client frame: `fin` set, masked (RFC 6455 section 5.3).
fn ws_send(out: &mut impl Write, opcode: u8, payload: &[u8]) {
    let mask = [0xA1, 0x07, 0x5C, 0xE2];
    let mut frame = vec![0x80 | opcode];
    match payload.len() {
        n @ 0..126 => frame.push(0x80 | u8::try_from(n).unwrap()),
        n @ 126..65536 => {
            frame.push(0x80 | 0x7E);
            frame.extend(u16::try_from(n).unwrap().to_be_bytes());
        }
        n => {
            frame.push(0x80 | 0x7F);
            frame.extend(u64::try_from(n).unwrap().to_be_bytes());
        }
    }
    frame.extend(mask);
    frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out.write_all(&frame).unwrap();
}

/// The next server frame: opcode and payload; `None` at the end of the stream.
fn ws_receive(input: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    let mut head = [0; 2];
    input.read_exact(&mut head).ok()?;
    assert_eq!(head[1] & 0x80, 0, "server frames are not masked");
    let length = match head[1] & 0x7F {
        126 => {
            let mut b = [0; 2];
            input.read_exact(&mut b).ok()?;
            u64::from(u16::from_be_bytes(b))
        }
        127 => {
            let mut b = [0; 8];
            input.read_exact(&mut b).ok()?;
            u64::from_be_bytes(b)
        }
        n => u64::from(n),
    };
    let mut payload = vec![0; usize::try_from(length).unwrap()];
    input.read_exact(&mut payload).ok()?;
    Some((head[0] & 0x0F, payload))
}

/// One protocol message as one binary WebSocket message (spec 20.3).
fn ws_message(out: &mut impl Write, kind: u8, payload: &[u8]) {
    let mut message = Vec::new();
    send(&mut message, kind, payload);
    ws_send(out, 2, &message);
}

/// The next protocol message; every binary message holds exactly one.
fn ws_protocol(input: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    loop {
        let (opcode, payload) = ws_receive(input)?;
        match opcode {
            2 => {
                let mut bytes = payload.as_slice();
                let message = receive(&mut bytes).unwrap();
                assert!(bytes.is_empty(), "one protocol message per binary message");
                return Some(message);
            }
            8 => return None,
            _ => {}
        }
    }
}

fn ws_connect(address: &str, request: &str) -> (TcpStream, String) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
        head.push(byte[0]);
    }
    (stream, String::from_utf8(head).unwrap())
}

const UPGRADE: &str = "GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n\
    Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
    Sec-WebSocket-Version: 13\r\n\r\n";

#[test]
fn websocket_carries_the_protocol_in_binary_messages() {
    let dir = std::env::temp_dir().join(format!("strata-host-ws-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let token_file = dir.join("token.txt");
    std::fs::write(&token_file, TOKEN).unwrap();
    let mut host = Command::new(env!("CARGO_BIN_EXE_strata-host"))
        .args(["--listen", "ws://127.0.0.1:0", "--token-file"])
        .arg(&token_file)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(host.stderr.take().unwrap());
    let mut line = String::new();
    log.read_line(&mut line).unwrap();
    let address = line.trim().rsplit("ws://").next().unwrap().to_owned();

    // no upgrade request: refused over HTTP
    let (_, answer) = ws_connect(&address, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");

    // RFC 6455 section 1.3: the accept key of the sample
    let (mut stream, answer) = ws_connect(&address, UPGRADE);
    assert!(answer.starts_with("HTTP/1.1 101"), "{answer}");
    assert!(answer.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
    ws_message(&mut stream, HELLO, &hello(Some("guess")));
    let (kind, payload) = ws_protocol(&mut stream).unwrap();
    assert_eq!(
        (kind, ack(&payload)["error"].clone()),
        (HELLO_ACK, "wrong token".into())
    );

    let (mut stream, _) = ws_connect(&address, UPGRADE);
    ws_message(&mut stream, HELLO, &hello(Some(TOKEN)));
    let (kind, payload) = ws_protocol(&mut stream).unwrap();
    assert_eq!(
        (kind, ack(&payload)["ok"].clone()),
        (HELLO_ACK, true.into())
    );
    let mut batch = Batch::new(9, 0);
    batch.create(1, ids::node_type::BOX);
    ws_message(&mut stream, COMMANDS, &batch.finish());
    loop {
        let (kind, payload) = ws_protocol(&mut stream).unwrap();
        if kind == EVENTS
            && read_events(&payload)
                .unwrap()
                .1
                .iter()
                .any(|e| e.ty == ids::event_type::BATCH_APPLIED && e.a == 9)
        {
            break;
        }
    }
    // a WebSocket ping is answered with a pong carrying its payload
    ws_send(&mut stream, 9, b"are you there");
    loop {
        let (opcode, payload) = ws_receive(&mut stream).unwrap();
        if opcode == 10 {
            assert_eq!(payload, b"are you there");
            break;
        }
    }
    // after HELLO_ACK, messages larger than a HELLO go through
    ws_message(&mut stream, PING, &vec![7; 100 << 10]);
    while ws_protocol(&mut stream).unwrap().0 != PONG {}
    // text frames are not part of the protocol: closed with 1003
    ws_send(&mut stream, 1, b"{}");
    let close = loop {
        let (opcode, payload) = ws_receive(&mut stream).unwrap();
        if opcode == 8 {
            break payload;
        }
    };
    assert_eq!(close, 1003u16.to_be_bytes());

    // before HELLO is accepted, a message larger than a HELLO is refused at its frame head,
    // before its bytes are read: closed with 1009
    let (mut stream, _) = ws_connect(&address, UPGRADE);
    stream
        .write_all(&[0x82, 0x80 | 0x7F, 0, 0, 0, 0, 0x10, 0, 0, 0])
        .unwrap();
    stream.write_all(&[0; 4]).unwrap();
    let close = loop {
        let (opcode, payload) = ws_receive(&mut stream).unwrap();
        if opcode == 8 {
            break payload;
        }
    };
    assert_eq!(close, 1009u16.to_be_bytes());
    host.kill().unwrap();
    let _ = host.wait();
    let _ = std::fs::remove_dir_all(dir);
}
