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
