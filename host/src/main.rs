//! `strata-host` (spec 20.2): the core in its own process, for languages without usable FFI,
//! scripts and crash isolation.
//!
//! ```text
//! strata-host --listen stdio
//! strata-host --listen tcp://127.0.0.1:8765 --token-file token.txt [--allow-files DIR]
//! strata-host --listen ws://127.0.0.1:8765 --token-file token.txt [--allow-files DIR]
//! strata-host --listen unix:/run/user/1000/strata/app.sock      (Unix)
//! ```
//!
//! The core allows one context per process (spec 02.2), and spec 20.2 gives every connection
//! its own context: a listening host therefore serves each connection in a child process of
//! its own (`--serve-child`) and relays the bytes.
#![expect(
    clippy::disallowed_types,
    reason = "N7: the transport of strata-host is the one place with network access (spec 26.2)"
)]

mod policy;
mod protocol;
mod session;

use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use policy::Policy;
use session::Options;
use strata_host::ws::{frame, handshake};

/// At most this many connections at once: each holds a process.
const MAX_CONNECTIONS: usize = 64;

static CONNECTIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One of [`MAX_CONNECTIONS`]; given back when dropped.
struct Slot;

impl Slot {
    fn take() -> Option<Self> {
        use std::sync::atomic::Ordering;
        CONNECTIONS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_CONNECTIONS).then_some(n + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        CONNECTIONS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// The child learns the token through the environment, not the command line, which other
/// users of the machine can read.
const TOKEN_ENV: &str = "STRATA_HOST_TOKEN";

#[derive(Clone, Debug, Default)]
struct Args {
    listen: Option<String>,
    token_file: Option<PathBuf>,
    allow_files: Option<PathBuf>,
    serve_child: bool,
    remote: bool,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args::default();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--listen" => out.listen = Some(value("--listen")?),
            "--token-file" => out.token_file = Some(PathBuf::from(value("--token-file")?)),
            "--allow-files" => out.allow_files = Some(PathBuf::from(value("--allow-files")?)),
            "--serve-child" => out.serve_child = true,
            "--remote" => out.remote = true,
            "--cert" | "--key" => {
                return Err("TLS (--cert, --key) is not available in this build yet".to_owned());
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(out)
}

fn read_token(path: &PathBuf) -> Result<String, String> {
    let token = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let token = token.trim().to_owned();
    // spec 20.3: at least 128 random bits; 22 characters hold that in base64, 32 in hex
    if token.len() < 22 {
        return Err("the token must have at least 128 bits (22 characters or more)".to_owned());
    }
    Ok(token)
}

fn stdio_session(options: &Options) -> io::Result<()> {
    session::serve(Box::new(io::stdin()), Box::new(io::stdout()), options)
}

/// A child `strata-host --serve-child` for one connection.
fn spawn_child(args: &Args, remote: bool, token: Option<&str>) -> io::Result<Child> {
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("--serve-child");
    if remote {
        command.arg("--remote");
    }
    if let Some(dir) = &args.allow_files {
        command.arg("--allow-files").arg(dir);
    }
    match token {
        Some(token) => command.env(TOKEN_ENV, token),
        None => command.env_remove(TOKEN_ENV),
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
}

/// Copies bytes between a connection and its child until either side ends.
fn relay(
    mut reader: impl Read + Send + 'static,
    mut writer: impl Write,
    mut child: Child,
    on_end: impl FnOnce() + Send + 'static,
) {
    let Some(mut stdin) = child.stdin.take() else {
        return;
    };
    let Some(mut stdout) = child.stdout.take() else {
        return;
    };
    thread::spawn(move || {
        let _ = io::copy(&mut reader, &mut stdin);
        // closing the child's input ends its session
        drop(stdin);
    });
    let _ = io::copy(&mut stdout, &mut writer);
    on_end();
    let _ = child.kill();
    let _ = child.wait();
}

/// The token and a listener on a loopback address, for TCP and WebSocket (spec 20.3).
fn listen_loopback(
    scheme: &str,
    address: &str,
    args: &Args,
) -> Result<(TcpListener, String), String> {
    let token = args
        .token_file
        .as_ref()
        .ok_or("TCP and WebSocket need --token-file (spec 20.3)")
        .and_then(|path| {
            read_token(path).map_err(|_| "TCP and WebSocket need a valid --token-file")
        })
        .map_err(str::to_owned)?;
    let listener =
        TcpListener::bind(address).map_err(|e| format!("cannot listen on {address}: {e}"))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    // spec 20.3: without TLS only loopback addresses
    if !local.ip().is_loopback() {
        return Err(format!(
            "{local} is no loopback address; other addresses need TLS"
        ));
    }
    log(&format!("listening on {scheme}://{local}"));
    Ok((listener, token))
}

fn serve_tcp(address: &str, args: &Args) -> Result<(), String> {
    let (listener, token) = listen_loopback("tcp", address, args)?;
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        // spec 20.3: TCP_NODELAY
        let _ = stream.set_nodelay(true);
        let Some(slot) = Slot::take() else {
            log("too many connections; refused one");
            continue;
        };
        let (Ok(reader), Ok(closer)) = (stream.try_clone(), stream.try_clone()) else {
            continue;
        };
        let child = match spawn_child(args, true, Some(&token)) {
            Ok(child) => child,
            Err(e) => {
                log(&format!("cannot start a session: {e}"));
                continue;
            }
        };
        thread::spawn(move || {
            relay(reader, stream, child, move || {
                let _ = TcpStream::shutdown(&closer, Shutdown::Both);
            });
            drop(slot);
        });
    }
    Ok(())
}

/// The whole WebSocket handshake may take this long; the session's HELLO timeout follows.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// The reading side of a connection with one deadline for everything read until it is
/// lifted: a read timeout alone limits each read, so a client sending a byte now and then
/// would hold its slot for hours.
#[derive(Debug)]
struct Timed {
    stream: TcpStream,
    until: Option<Instant>,
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(until) = self.until {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
        }
        self.stream.read(buf)
    }
}

fn serve_ws(address: &str, args: &Args) -> Result<(), String> {
    let (listener, token) = listen_loopback("ws", address, args)?;
    let args = Arc::new(args.clone());
    let token = Arc::<str>::from(token);
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let _ = stream.set_nodelay(true);
        let Some(slot) = Slot::take() else {
            log("too many connections; refused one");
            continue;
        };
        let (args, token) = (Arc::clone(&args), Arc::clone(&token));
        // the handshake runs on the connection's thread: a slow client holds only its own
        thread::spawn(move || {
            if let Err(e) = ws_connection(&stream, &args, &token) {
                log(&format!("WebSocket connection: {e}"));
            }
            drop(slot);
        });
    }
    Ok(())
}

/// One WebSocket connection: the handshake, then protocol messages as binary messages to and
/// from a child of its own (spec 20.3: "every message is exactly one binary frame").
fn ws_connection(stream: &TcpStream, args: &Args, token: &str) -> io::Result<()> {
    let mut reader = BufReader::new(Timed {
        stream: stream.try_clone()?,
        until: Some(Instant::now() + HANDSHAKE_TIMEOUT),
    });
    let mut writer = stream.try_clone()?;
    let head = handshake::read_head(&mut reader)?;
    let key = match handshake::parse(&head) {
        Ok(key) => key,
        Err(refusal) => {
            writer.write_all(refusal.response().as_bytes())?;
            return Ok(());
        }
    };
    writer.write_all(handshake::accept(&key).as_bytes())?;
    reader.get_mut().until = None;
    stream.set_read_timeout(None)?;
    let mut child = spawn_child(args, true, Some(token))?;
    let (Some(stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Ok(());
    };
    let out = Arc::new(Mutex::new(WsOut {
        stream: writer,
        closed: false,
    }));
    let (accepted, hello) = mpsc::sync_channel(1);
    {
        let out = Arc::clone(&out);
        thread::spawn(move || ws_to_child(reader, stdin, &out, hello));
    }
    // child to client: every protocol message becomes one binary message
    let mut accepted = Some(accepted);
    let mut message = Vec::new();
    let code = loop {
        match protocol::read(&mut stdout) {
            Ok(Some(m)) => {
                // the child's first message answers HELLO
                if let Some(accepted) = accepted.take() {
                    let _ = accepted.send(hello_accepted(&m));
                }
                message.clear();
                protocol::write(&mut message, m.kind, &m.payload)?;
                if WsOut::send(&out, frame::opcode::BINARY, &message).is_err() {
                    break None;
                }
            }
            Ok(None) => break Some(frame::status::NORMAL),
            Err(_) => break Some(frame::status::PROTOCOL_ERROR),
        }
    };
    // a child that ended without answering HELLO ends the other direction too
    drop(accepted);
    if let Some(code) = code {
        let _ = WsOut::close(&out, code);
    }
    let _ = stream.shutdown(Shutdown::Both);
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}

/// The sending side of a WebSocket connection, shared by both directions; nothing goes out
/// after the close frame (RFC 6455 section 5.5.1).
#[derive(Debug)]
struct WsOut {
    stream: TcpStream,
    closed: bool,
}

impl WsOut {
    fn send(out: &Mutex<Self>, code: u8, payload: &[u8]) -> io::Result<()> {
        let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
        if out.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        frame::write(&mut out.stream, code, payload)
    }

    fn close(out: &Mutex<Self>, code: u16) -> io::Result<()> {
        let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
        if std::mem::replace(&mut out.closed, true) {
            return Ok(());
        }
        frame::write_close(&mut out.stream, code)
    }
}

/// Whether `message` is a `HELLO_ACK` with `"ok": true`.
fn hello_accepted(message: &protocol::Message) -> bool {
    message.kind == protocol::kind::HELLO_ACK
        && serde_json::from_slice::<serde_json::Value>(&message.payload)
            .is_ok_and(|ack| ack.get("ok").and_then(serde_json::Value::as_bool) == Some(true))
}

/// Client to child: each binary message must be one whole protocol message. Until the child
/// has accepted HELLO (`hello` says so), nothing larger than a HELLO is held, so a client
/// without the token cannot make the host buffer a 256 MiB message (rule N6).
fn ws_to_child(
    mut reader: impl Read,
    mut stdin: impl Write,
    out: &Mutex<WsOut>,
    hello: mpsc::Receiver<bool>,
) {
    let mut messages = frame::Reader::new(u64::from(session::MAX_HELLO) + 4);
    let mut hello = Some(hello);
    loop {
        let close = match messages.next(&mut reader) {
            Ok(Some(frame::Message::Binary(bytes))) => {
                if !protocol::is_one_message(&bytes) {
                    Some(frame::status::PROTOCOL_ERROR)
                } else if stdin
                    .write_all(&bytes)
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    break;
                } else if let Some(hello) = hello.take() {
                    // the child refused or ended: it closes the connection itself
                    if hello.recv() != Ok(true) {
                        break;
                    }
                    messages = frame::Reader::new(u64::from(protocol::MAX_MESSAGE) + 4);
                    None
                } else {
                    None
                }
            }
            Ok(Some(frame::Message::Ping(payload))) => {
                if WsOut::send(out, frame::opcode::PONG, &payload).is_err() {
                    break;
                }
                None
            }
            Ok(Some(frame::Message::Pong)) => None,
            Ok(Some(frame::Message::Text(_))) => Some(frame::status::UNSUPPORTED_DATA),
            Ok(Some(frame::Message::Close(_))) => Some(frame::status::NORMAL),
            Ok(None) => break,
            Err(e) => match frame::Violation::of(&e) {
                Some(violation) => Some(violation.status),
                None => break,
            },
        };
        if let Some(code) = close {
            let _ = WsOut::close(out, code);
            break;
        }
    }
    // closing the child's input ends its session; its output ends the connection
    drop(stdin);
}

#[cfg(unix)]
fn serve_unix(path: &str, args: &Args) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    use std::os::unix::fs::{DirBuilderExt, FileTypeExt};

    let token = args.token_file.as_ref().map(read_token).transpose()?;
    // only an old socket is replaced, never another file
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {
            let _ = std::fs::remove_file(path);
        }
        Ok(_) => return Err(format!("{path} exists and is no socket")),
        Err(_) => {}
    }
    // spec 20.3: the socket belongs to the current user only. It is made in a private
    // directory and gets 0600 there, so no other user can connect before the mode is set.
    let target = std::path::Path::new(path);
    let private = target.with_file_name(format!(".strata-host-{}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&private)
        .map_err(|e| format!("cannot create {}: {e}", private.display()))?;
    let staged = private.join("socket");
    let listener = UnixListener::bind(&staged)
        .and_then(|l| {
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600))?;
            std::fs::rename(&staged, target)?;
            Ok(l)
        })
        .map_err(|e| format!("cannot listen on {path}: {e}"));
    let _ = std::fs::remove_dir(&private);
    let listener = listener?;
    log(&format!("listening on unix:{path}"));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let Some(slot) = Slot::take() else {
            log("too many connections; refused one");
            continue;
        };
        let (Ok(reader), Ok(closer)) = (stream.try_clone(), stream.try_clone()) else {
            continue;
        };
        let child = match spawn_child(args, false, token.as_deref()) {
            Ok(child) => child,
            Err(e) => {
                log(&format!("cannot start a session: {e}"));
                continue;
            }
        };
        thread::spawn(move || {
            relay(reader, stream, child, move || {
                let _ = closer.shutdown(Shutdown::Both);
            });
            drop(slot);
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn serve_unix(_: &str, _: &Args) -> Result<(), String> {
    Err("unix: sockets exist on Unix only; use stdio or tcp://127.0.0.1:PORT".to_owned())
}

/// Messages for the operator go to standard error; standard output may carry the protocol.
#[expect(
    clippy::print_stderr,
    reason = "the host's only output besides the protocol"
)]
pub(crate) fn log(message: &str) {
    eprintln!("strata-host: {message}");
}

fn run(args: &Args) -> Result<(), String> {
    let allow_files = args
        .allow_files
        .as_ref()
        .map(|dir| {
            dir.canonicalize()
                .map_err(|e| format!("--allow-files {}: {e}", dir.display()))
        })
        .transpose()?;
    if args.serve_child {
        let options = Options {
            token: std::env::var(TOKEN_ENV).ok(),
            policy: Policy {
                remote: args.remote,
                allow_files,
            },
        };
        return stdio_session(&options).map_err(|e| e.to_string());
    }
    let listen = args.listen.as_deref().ok_or("--listen is required")?;
    if listen == "stdio" {
        let options = Options {
            token: args.token_file.as_ref().map(read_token).transpose()?,
            policy: Policy {
                remote: false,
                allow_files,
            },
        };
        return stdio_session(&options).map_err(|e| e.to_string());
    }
    if let Some(address) = listen.strip_prefix("tcp://") {
        return serve_tcp(address, args);
    }
    if let Some(path) = listen.strip_prefix("unix:") {
        return serve_unix(path, args);
    }
    if let Some(address) = listen.strip_prefix("ws://") {
        // the request path is not looked at: one host serves one app
        return serve_ws(address.trim_end_matches('/'), args);
    }
    if listen.starts_with("pipe:") || listen.starts_with("wss://") {
        return Err(format!(
            "{listen}: not available in this build yet (stdio, tcp, ws, unix)"
        ));
    }
    Err(format!("unknown --listen {listen}"))
}

fn main() -> ExitCode {
    match parse(std::env::args().skip(1)).and_then(|args| run(&args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            log(&message);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::Timed;

    /// A client that sends a byte now and then still meets the handshake deadline.
    #[test]
    fn the_deadline_covers_all_reads() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let client = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            for _ in 0..40 {
                if stream.write_all(b"G").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let (stream, _) = listener.accept().unwrap();
        let start = Instant::now();
        let mut timed = Timed {
            stream,
            until: Some(start + Duration::from_millis(300)),
        };
        let mut byte = [0; 1];
        let error = loop {
            match timed.read(&mut byte) {
                Ok(0) => panic!("the client ended first"),
                Ok(_) => {}
                Err(e) => break e,
            }
        };
        assert!(start.elapsed() < Duration::from_millis(1500));
        assert!(matches!(
            error.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ));
        drop(timed);
        client.join().unwrap();
    }
}
