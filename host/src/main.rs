//! `strata-host` (spec 20.2): the core in its own process, for languages without usable FFI,
//! scripts and crash isolation.
//!
//! ```text
//! strata-host --listen stdio
//! strata-host --listen tcp://127.0.0.1:8765 --token-file token.txt [--allow-files DIR]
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

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread;

use policy::Policy;
use session::Options;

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

#[derive(Debug, Default)]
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

/// Copies bytes until `from` ends, through a buffer of its own.
///
/// Not `io::copy`: on Linux it splices a socket into the child's pipe, and the kernel holds the
/// pipe locked while that splice waits for the next bytes, so the child cannot read the HELLO
/// that has already arrived and the session hangs.
fn pump(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buffer = vec![0; 64 << 10];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(buffer.get(..read).unwrap_or_default())?;
        to.flush()?;
    }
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
        let _ = pump(&mut reader, &mut stdin);
        // closing the child's input ends its session
        drop(stdin);
    });
    let _ = pump(&mut stdout, &mut writer);
    on_end();
    let _ = child.kill();
    let _ = child.wait();
}

fn serve_tcp(address: &str, args: &Args) -> Result<(), String> {
    let token = args
        .token_file
        .as_ref()
        .ok_or("TCP needs --token-file (spec 20.3)")
        .and_then(|path| read_token(path).map_err(|_| "TCP needs a valid --token-file"))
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
    log(&format!("listening on tcp://{local}"));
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
fn log(message: &str) {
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
    if listen.starts_with("pipe:") || listen.starts_with("ws://") || listen.starts_with("wss://") {
        return Err(format!(
            "{listen}: not available in this build yet (stdio, tcp, unix)"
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
