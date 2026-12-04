//! Transport of the agent endpoint (spec 18.7): a Unix socket (0600) or a named pipe that only
//! the current user may open, one JSON-RPC message per line. Never a network socket (N7).
//!
//! Connections are read and written on threads of their own; the UI thread takes what
//! arrived with [`Endpoint::take`] and answers with [`Endpoint::send`].
#![cfg_attr(
    target_os = "windows",
    expect(
        unsafe_code,
        reason = "N5: platform is one of the two places where unsafe is allowed"
    )
)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use super::Waker;

/// A line longer than this ends the connection: requests are small JSON objects.
const MAX_LINE: u64 = 1 << 20;

/// What happened on the endpoint since the last [`Endpoint::take`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    /// A client connected.
    Opened(u64),
    /// A line of a client (one JSON-RPC message).
    Line(u64, String),
    /// A client went away.
    Closed(u64),
}

#[derive(Default)]
struct Shared {
    events: Mutex<Vec<AgentEvent>>,
    writers: Mutex<HashMap<u64, Sender<String>>>,
    stop: AtomicBool,
    next: AtomicU64,
}

/// The running endpoint; dropping it stops listening and closes the connections.
pub struct Endpoint {
    shared: Arc<Shared>,
    address: String,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl Endpoint {
    /// Listens for `app_id`; `None` when the platform offers no endpoint or it cannot be
    /// created.
    pub fn start(app_id: &str, waker: Waker) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let name = sanitized(app_id);
        let address = listen(&name, Arc::clone(&shared), waker)?;
        Some(Self { shared, address })
    }

    /// The socket path or pipe name clients connect to.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// What arrived since the last call.
    pub fn take(&self) -> Vec<AgentEvent> {
        std::mem::take(
            &mut *self
                .shared
                .events
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Sends one line (a newline is added) to a connection; a gone connection is ignored.
    pub fn send(&self, connection: u64, line: String) {
        let writers = self
            .shared
            .writers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(writer) = writers.get(&connection) {
            let _ = writer.send(line);
        }
    }

    /// Ends one connection (a denied or failed client).
    pub fn close(&self, connection: u64) {
        self.shared
            .writers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&connection);
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared
            .writers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        unblock(&self.address);
    }
}

/// `app_id` as a file or pipe name: letters, digits, `.`, `-` and `_` only.
fn sanitized(app_id: &str) -> String {
    let name: String = app_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{name}-{}", std::process::id())
}

/// Serves one connection: a reader thread hands lines to the UI thread, a writer thread
/// sends the answers.
fn serve(
    shared: &Arc<Shared>,
    waker: &Waker,
    reader: impl Read + Send + 'static,
    mut writer: impl Write + Send + 'static,
) {
    let id = shared.next.fetch_add(1, Ordering::AcqRel);
    let (tx, rx) = mpsc::channel::<String>();
    shared
        .writers
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id, tx);
    let push = {
        let (shared, waker) = (Arc::clone(shared), Arc::clone(waker));
        move |event: AgentEvent| {
            shared
                .events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(event);
            waker();
        }
    };
    push(AgentEvent::Opened(id));
    thread::spawn(move || {
        for line in rx {
            let ok = writer
                .write_all(line.as_bytes())
                .and_then(|()| writer.write_all(b"\n"))
                .and_then(|()| writer.flush());
            if ok.is_err() {
                break;
            }
        }
    });
    let shared = Arc::clone(shared);
    thread::spawn(move || {
        let mut lines = BufReader::new(reader);
        loop {
            let mut line = String::new();
            match lines.by_ref().take(MAX_LINE).read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) if !line.ends_with('\n') => break,
                Ok(_) => push(AgentEvent::Line(id, line.trim_end().to_owned())),
            }
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
        }
        shared
            .writers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
        push(AgentEvent::Closed(id));
    });
}

#[cfg(unix)]
fn listen(name: &str, shared: Arc<Shared>, waker: Waker) -> Option<String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::os::unix::net::UnixListener;

    // spec 18.7: $XDG_RUNTIME_DIR/strata (Linux), ~/Library/Caches/strata (macOS)
    let base = if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Library/Caches"))
    } else {
        std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from)
    }?;
    let dir = base.join("strata");
    let _ = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir);
    let path = dir.join(format!("{name}.sock"));
    // the socket gets 0600 in a private directory before it becomes reachable
    let private = dir.join(format!(".{name}.tmp"));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&private)
        .ok()?;
    let staged = private.join("socket");
    let listener = UnixListener::bind(&staged).ok().and_then(|l| {
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600)).ok()?;
        std::fs::rename(&staged, &path).ok()?;
        Some(l)
    });
    let _ = std::fs::remove_dir(&private);
    let listener = listener?;
    let address = path.to_string_lossy().into_owned();
    thread::Builder::new()
        .name("strata-agent".into())
        .spawn(move || {
            for stream in listener.incoming() {
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let Ok(reader) = stream.try_clone() else {
                    continue;
                };
                serve(&shared, &waker, reader, stream);
            }
            let _ = std::fs::remove_file(&path);
        })
        .ok()?;
    Some(address)
}

/// Connects to the endpoint once, so a blocking accept sees the stop flag.
#[cfg(unix)]
fn unblock(address: &str) {
    let _ = std::os::unix::net::UnixStream::connect(address);
}

#[cfg(target_os = "windows")]
fn listen(name: &str, shared: Arc<Shared>, waker: Waker) -> Option<String> {
    let address = format!(r"\\.\pipe\strata-{name}");
    // the first instance must exist before start returns, so a client can connect at once
    let first = pipe::create(&address, true)?;
    let pipe_name = address.clone();
    thread::Builder::new()
        .name("strata-agent".into())
        .spawn(move || {
            let mut next = Some(first);
            while !shared.stop.load(Ordering::Acquire) {
                let Some(instance) = next.take().or_else(|| pipe::create(&pipe_name, false)) else {
                    break;
                };
                let Some(file) = pipe::accept(instance) else {
                    continue;
                };
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(reader) = file.try_clone() else {
                    continue;
                };
                // synchronous I/O on one pipe is serialized: a blocked read would hold up
                // every answer, so the reader only reads what is there
                serve(&shared, &waker, pipe::Polled(reader), file);
            }
        })
        .ok()?;
    Some(address)
}

#[cfg(target_os = "windows")]
fn unblock(address: &str) {
    let _ = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(address);
}

#[cfg(not(any(unix, target_os = "windows")))]
fn listen(_: &str, _: Arc<Shared>, _: Waker) -> Option<String> {
    None
}

#[cfg(not(any(unix, target_os = "windows")))]
fn unblock(_: &str) {}

#[cfg(target_os = "windows")]
mod pipe {
    use std::os::windows::io::FromRawHandle;

    use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, PeekNamedPipe,
    };

    /// Reads a pipe only when bytes are there (`PeekNamedPipe`), so the read never blocks
    /// the writes on the same pipe; a broken pipe reads as its end.
    pub(super) struct Polled(pub(super) std::fs::File);

    impl std::io::Read for Polled {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            use std::os::windows::io::AsRawHandle;
            loop {
                let mut available = 0u32;
                // SAFETY: the handle belongs to the File this struct owns; only the count
                // is written, into a local.
                let peeked = unsafe {
                    PeekNamedPipe(
                        HANDLE(self.0.as_raw_handle()),
                        None,
                        0,
                        None,
                        Some(&raw mut available),
                        None,
                    )
                };
                if peeked.is_err() {
                    return Ok(0);
                }
                if available > 0 {
                    let n = buf
                        .len()
                        .min(usize::try_from(available).unwrap_or(usize::MAX));
                    return self.0.read(&mut buf[..n]);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
    use windows::core::{HSTRING, w};

    /// A raw pipe instance not yet connected.
    pub(super) struct Instance(HANDLE);

    // SAFETY: a pipe handle may be used and closed from any thread.
    unsafe impl Send for Instance {}

    /// A new instance of pipe `name`; `first` refuses a name some other process holds.
    pub(super) fn create(name: &str, first: bool) -> Option<Instance> {
        // spec 18.7: only the current user (the owner) may open the pipe; P: no inheritance
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a static SDDL string and an out pointer to a local; the descriptor is freed
        // below with LocalFree, as the function's contract demands.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;;GA;;;OW)"),
                SDDL_REVISION_1,
                &raw mut descriptor,
                None,
            )
        }
        .ok()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let mut open = PIPE_ACCESS_DUPLEX;
        if first {
            open |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        // SAFETY: the name is a valid wide string for the call; the attributes live until it
        // returns; the returned handle is owned by `Instance` or closed by `File`.
        let handle = unsafe {
            CreateNamedPipeW(
                &HSTRING::from(name),
                open,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                0,
                Some(&raw const attributes),
            )
        };
        // SAFETY: the descriptor was allocated by ConvertStringSecurity...W above.
        let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
        (!handle.is_invalid()).then_some(Instance(handle))
    }

    /// Waits for a client on `instance`; the connected pipe as a `File`.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "the instance is handed over: the File owns its handle afterwards"
    )]
    pub(super) fn accept(instance: Instance) -> Option<std::fs::File> {
        let Instance(handle) = instance;
        // SAFETY: the handle is a pipe instance this module created and still owns.
        let connected = unsafe { ConnectNamedPipe(handle, None) };
        let ok = connected.is_ok()
            || connected.is_err_and(|e| e.code() == ERROR_PIPE_CONNECTED.to_hresult());
        // SAFETY: the handle is valid and owned; File takes it over and closes it once, also
        // when the connection failed and the file is dropped here.
        let file = unsafe { std::fs::File::from_raw_handle(handle.0) };
        ok.then_some(file)
    }
}

#[cfg(all(test, any(unix, target_os = "windows")))]
mod tests {
    use super::{AgentEvent, Endpoint};
    use std::io::{BufRead, BufReader, Write};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn wait_for(endpoint: &Endpoint, want: impl Fn(&[AgentEvent]) -> bool) -> Vec<AgentEvent> {
        let mut seen = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !want(&seen) {
            seen.extend(endpoint.take());
            std::thread::sleep(Duration::from_millis(5));
        }
        seen
    }

    #[test]
    fn lines_go_in_and_answers_come_back() {
        let Some(endpoint) = Endpoint::start("dev.strata.tests.agent/x", Arc::new(|| {})) else {
            // no XDG_RUNTIME_DIR on this machine: nothing to test
            return;
        };
        assert!(endpoint.address().contains("dev.strata.tests.agent_x-"));
        #[cfg(unix)]
        let client = std::os::unix::net::UnixStream::connect(endpoint.address());
        #[cfg(target_os = "windows")]
        let client = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(endpoint.address());
        let Ok(mut client) = client else {
            panic!("cannot connect to {}", endpoint.address());
        };
        let _ = client.write_all(b"{\"jsonrpc\":\"2.0\"}\n");
        let seen = wait_for(&endpoint, |s| {
            s.iter().any(|e| matches!(e, AgentEvent::Line(..)))
        });
        let Some(AgentEvent::Line(id, line)) =
            seen.iter().find(|e| matches!(e, AgentEvent::Line(..)))
        else {
            panic!("no line: {seen:?}");
        };
        assert_eq!(line, "{\"jsonrpc\":\"2.0\"}");
        endpoint.send(*id, "answer".to_owned());
        let mut reply = String::new();
        let reader = client.try_clone().map(BufReader::new);
        if let Ok(mut reader) = reader {
            let _ = reader.read_line(&mut reply);
        }
        assert_eq!(reply, "answer\n");
    }
}
