//! Transport of the agent endpoint (spec 18.7): a Unix socket (0600) or a named pipe that only
//! the current user may open, one JSON-RPC message per line. Never a network socket (N7).
//!
//! Connections are read and written on threads of their own; the UI thread takes what
//! arrived with [`Endpoint::take`] (a bounded number per frame) and answers with
//! [`Endpoint::send`]. Dropping the endpoint disconnects every client.
#![cfg_attr(
    target_os = "windows",
    expect(
        unsafe_code,
        reason = "N5: platform is one of the two places where unsafe is allowed"
    )
)]

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use super::Waker;

/// A line longer than this ends the connection: requests are small JSON objects.
const MAX_LINE: u64 = 1 << 20;
/// At most this many clients at once; each holds two threads.
const MAX_CONNECTIONS: usize = 8;
/// Answers waiting for a client that does not read; beyond, the client is disconnected.
const MAX_UNSENT: usize = 64;
/// Lines handed to the UI thread per frame; the rest waits for the next frame.
const LINES_PER_FRAME: usize = 32;
/// Lines waiting for the UI thread; beyond, the sending client is disconnected.
const MAX_QUEUED: usize = 1024;

/// What happened on the endpoint since the last [`Endpoint::take`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    /// A client connected, with the name of its program where the platform tells it.
    Opened(u64, Option<String>),
    /// A line of a client (one JSON-RPC message).
    Line(u64, String),
    /// A client went away.
    Closed(u64),
}

/// Connection IDs, counted across every endpoint of the process (spec 18.7 `mixed`: an
/// answer must never fit a later connection).
static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

/// One client: where its answers go and how to cut it off.
struct Client {
    answers: SyncSender<String>,
    disconnect: Box<dyn Fn() + Send>,
}

#[derive(Default)]
struct Shared {
    events: Mutex<VecDeque<AgentEvent>>,
    clients: Mutex<HashMap<u64, Client>>,
    stop: Arc<AtomicBool>,
}

impl Shared {
    fn lock_clients(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Client>> {
        self.clients.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Cuts a client off: its reader sees the end, its writer stops.
    fn drop_client(&self, id: u64) {
        let client = self.lock_clients().remove(&id);
        if let Some(client) = client {
            (client.disconnect)();
        }
    }
}

/// The running endpoint; dropping it stops listening and disconnects every client.
pub struct Endpoint {
    shared: Arc<Shared>,
    address: String,
    waker: Waker,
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
    /// created now (an earlier endpoint of this process is still going away).
    pub fn start(app_id: &str, waker: Waker) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let name = sanitized(app_id);
        let address = listen(&name, Arc::clone(&shared), Arc::clone(&waker))?;
        Some(Self {
            shared,
            address,
            waker,
        })
    }

    /// The socket path or pipe name clients connect to.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// What arrived, at most [`LINES_PER_FRAME`] lines; more wakes the loop again.
    pub fn take(&self) -> Vec<AgentEvent> {
        let mut events = self
            .shared
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut out = Vec::new();
        let mut lines = 0;
        while let Some(event) = events.front() {
            if matches!(event, AgentEvent::Line(..)) {
                if lines == LINES_PER_FRAME {
                    break;
                }
                lines += 1;
            }
            if let Some(event) = events.pop_front() {
                out.push(event);
            }
        }
        if !events.is_empty() {
            (self.waker)();
        }
        out
    }

    /// Cuts one client off (spec 18.7: the user denied it).
    pub fn disconnect(&self, connection: u64) {
        self.shared.drop_client(connection);
    }

    /// Sends one line (a newline is added); a client that does not read its answers is
    /// disconnected.
    pub fn send(&self, connection: u64, line: String) {
        let full = {
            let clients = self.shared.lock_clients();
            matches!(
                clients.get(&connection).map(|c| c.answers.try_send(line)),
                Some(Err(TrySendError::Full(_)))
            )
        };
        if full {
            self.shared.drop_client(connection);
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        let clients: Vec<u64> = self.shared.lock_clients().keys().copied().collect();
        for id in clients {
            self.shared.drop_client(id);
        }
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
/// sends the answers. `disconnect` cuts the connection from outside.
fn serve(
    shared: &Arc<Shared>,
    waker: &Waker,
    reader: impl Read + Send + 'static,
    mut writer: impl Write + Send + 'static,
    disconnect: Box<dyn Fn() + Send>,
    program: Option<String>,
) {
    if shared.lock_clients().len() >= MAX_CONNECTIONS {
        disconnect();
        return;
    }
    // unique for the process: an endpoint started again never reuses an old connection's ID
    let id = NEXT_CONNECTION.fetch_add(1, Ordering::AcqRel);
    let (tx, rx) = mpsc::sync_channel::<String>(MAX_UNSENT);
    shared.lock_clients().insert(
        id,
        Client {
            answers: tx,
            disconnect,
        },
    );
    let push = {
        let (shared, waker) = (Arc::clone(shared), Arc::clone(waker));
        move |event: AgentEvent| -> bool {
            let mut events = shared.events.lock().unwrap_or_else(PoisonError::into_inner);
            let full = events.len() >= MAX_QUEUED;
            if !full {
                events.push_back(event);
            }
            drop(events);
            waker();
            !full
        }
    };
    push(AgentEvent::Opened(id, program));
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
                // a client that floods the queue is cut off
                Ok(_) if !push(AgentEvent::Line(id, line.trim_end().to_owned())) => break,
                Ok(_) => {}
            }
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
        }
        shared.drop_client(id);
        push(AgentEvent::Closed(id));
    });
}

#[cfg(unix)]
fn listen(name: &str, shared: Arc<Shared>, waker: Waker) -> Option<String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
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
    // the socket this endpoint made; a later endpoint's socket at the same path stays
    let made = std::fs::symlink_metadata(&path).ok().map(|m| m.ino());
    let address = path.to_string_lossy().into_owned();
    thread::Builder::new()
        .name("strata-agent".into())
        .spawn(move || {
            for stream in listener.incoming() {
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let (Ok(reader), Ok(closer)) = (stream.try_clone(), stream.try_clone()) else {
                    continue;
                };
                let disconnect = Box::new(move || {
                    let _ = closer.shutdown(std::net::Shutdown::Both);
                });
                serve(&shared, &waker, reader, stream, disconnect, None);
            }
            if std::fs::symlink_metadata(&path).ok().map(|m| m.ino()) == made {
                let _ = std::fs::remove_file(&path);
            }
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
    let descriptor = pipe::user_only()?;
    // the first instance must exist before start returns, so a client can connect at once;
    // FIRST_PIPE_INSTANCE refuses a name another process holds
    let first = pipe::create(&address, &descriptor, true)?;
    let pipe_name = address.clone();
    thread::Builder::new()
        .name("strata-agent".into())
        .spawn(move || {
            let mut waiting = Some(first);
            while !shared.stop.load(Ordering::Acquire) {
                let Some(instance) = waiting.take() else {
                    break;
                };
                // the next instance exists before this one connects or goes, so the name
                // never lapses and nobody else can take it over
                waiting = pipe::create(&pipe_name, &descriptor, false);
                let Some(file) = pipe::accept(instance) else {
                    continue;
                };
                if shared.stop.load(Ordering::Acquire) {
                    break;
                }
                let (Ok(reader), Ok(closer)) = (file.try_clone(), file.try_clone()) else {
                    continue;
                };
                let stop = Arc::clone(&shared.stop);
                let program = pipe::client_program(&file);
                let disconnect = Box::new(move || pipe::disconnect(&closer));
                // synchronous I/O on one pipe is serialized: a blocked read would hold up
                // every answer, so the reader only reads what is there
                serve(
                    &shared,
                    &waker,
                    pipe::Polled(reader, stop),
                    file,
                    disconnect,
                    program,
                );
            }
        })
        .ok()?;
    Some(address)
}

#[cfg(target_os = "windows")]
fn unblock(address: &str) {
    // the listener waits in ConnectNamedPipe; a busy pipe is retried for a moment
    for _ in 0..50 {
        let opened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(address);
        match opened {
            // ERROR_PIPE_BUSY
            Err(e) if e.raw_os_error() == Some(231) => {
                thread::sleep(std::time::Duration::from_millis(10));
            }
            _ => return,
        }
    }
}

#[cfg(not(any(unix, target_os = "windows")))]
fn listen(_: &str, _: Arc<Shared>, _: Waker) -> Option<String> {
    None
}

#[cfg(not(any(unix, target_os = "windows")))]
fn unblock(_: &str) {}

#[cfg(target_os = "windows")]
mod pipe {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree,
    };
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        PeekNamedPipe,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::core::{HSTRING, PWSTR};

    /// The SDDL of the pipe: full access for the user this process runs as, nobody else.
    pub(super) struct Descriptor(HSTRING);

    /// `D:P(A;;GA;;;<SID of this process's user>)`. Not `OW` (owner rights): an elevated
    /// process's default owner is the Administrators group, which would let every elevated
    /// admin in and keep the user's own unelevated tools out.
    pub(super) fn user_only() -> Option<Descriptor> {
        let mut token = HANDLE::default();
        // SAFETY: no preconditions; the pseudo handle of this process needs no closing.
        let process = unsafe { GetCurrentProcess() };
        // SAFETY: the token handle is an out parameter into a local and is closed below.
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) }.ok()?;
        let mut needed = 0u32;
        // SAFETY: the first call only asks for the size.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &raw mut needed) };
        let mut buffer = vec![0u64; usize::try_from(needed).unwrap_or(0).div_ceil(8)];
        // SAFETY: the buffer has at least `needed` bytes, 8-byte aligned for TOKEN_USER.
        let read = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                needed,
                &raw mut needed,
            )
        };
        // SAFETY: the token handle was opened above and is closed once.
        let _ = unsafe { CloseHandle(token) };
        read.ok()?;
        // SAFETY: GetTokenInformation filled the buffer with a TOKEN_USER.
        let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
        let mut text = PWSTR::null();
        // SAFETY: the SID points into `buffer`, alive here; the string is freed below.
        unsafe { ConvertSidToStringSidW(user.User.Sid, &raw mut text) }.ok()?;
        // SAFETY: ConvertSidToStringSidW returned a NUL-terminated wide string.
        let sid = unsafe { text.to_string() }.ok();
        // SAFETY: the string was allocated by ConvertSidToStringSidW with LocalAlloc.
        let _ = unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
        Some(Descriptor(HSTRING::from(format!("D:P(A;;GA;;;{})", sid?))))
    }

    /// A raw pipe instance not yet connected; closed when dropped unconnected.
    pub(super) struct Instance(HANDLE);

    // SAFETY: a pipe handle may be used and closed from any thread.
    unsafe impl Send for Instance {}

    impl Drop for Instance {
        fn drop(&mut self) {
            // SAFETY: the instance still owns its handle (accept takes it over first).
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// A new instance of pipe `name`; `first` refuses a name some other process holds.
    pub(super) fn create(name: &str, sddl: &Descriptor, first: bool) -> Option<Instance> {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: an SDDL string valid for the call and an out pointer to a local; the
        // descriptor is freed below with LocalFree, as the function's contract demands.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &sddl.0,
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
        // returns; the returned handle is owned by `Instance`.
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
    pub(super) fn accept(instance: Instance) -> Option<std::fs::File> {
        let handle = instance.0;
        // the File takes the handle over; the instance must not close it as well
        std::mem::forget(instance);
        // SAFETY: the handle is a pipe instance this module created and still owns.
        let connected = unsafe { ConnectNamedPipe(handle, None) };
        let ok = connected.is_ok()
            || connected.is_err_and(|e| e.code() == ERROR_PIPE_CONNECTED.to_hresult());
        // SAFETY: the handle is valid and owned; File takes it over and closes it once, also
        // when the connection failed and the file is dropped here.
        let file = unsafe { std::fs::File::from_raw_handle(handle.0) };
        ok.then_some(file)
    }

    /// The path of the program on the other end of a connected pipe (for the question of
    /// spec 18.7 `mixed`).
    pub(super) fn client_program(file: &std::fs::File) -> Option<String> {
        let mut pid = 0u32;
        // SAFETY: the handle belongs to the File, alive for the call; `pid` is a local.
        unsafe { GetNamedPipeClientProcessId(HANDLE(file.as_raw_handle()), &raw mut pid) }.ok()?;
        // SAFETY: only limited query rights are asked for; the handle is closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let mut buffer = [0u16; 1024];
        let mut len = u32::try_from(buffer.len()).unwrap_or(0);
        // SAFETY: `buffer` holds `len` u16; the call writes at most that many.
        let named = unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &raw mut len,
            )
        };
        // SAFETY: the handle came from OpenProcess above and is closed once.
        let _ = unsafe { CloseHandle(process) };
        named.ok()?;
        // the whole path: a file name alone is easy to fake from a temporary folder
        Some(String::from_utf16_lossy(buffer.get(..len as usize)?))
    }

    /// Ends a client's connection: its reads fail and the polling reader stops.
    pub(super) fn disconnect(file: &std::fs::File) {
        // SAFETY: the handle belongs to the File, which stays alive during the call.
        let _ = unsafe { DisconnectNamedPipe(HANDLE(file.as_raw_handle())) };
    }

    /// Reads a pipe only when bytes are there (`PeekNamedPipe`), so the read never blocks
    /// the writes on the same pipe; a broken pipe or a stopping endpoint reads as the end.
    pub(super) struct Polled(pub(super) std::fs::File, pub(super) Arc<AtomicBool>);

    impl std::io::Read for Polled {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            loop {
                if self.1.load(Ordering::Acquire) {
                    return Ok(0);
                }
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
}

#[cfg(all(test, any(unix, target_os = "windows")))]
mod tests {
    use super::{AgentEvent, Endpoint};
    use std::io::{BufRead, BufReader, Read, Write};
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

    #[cfg(unix)]
    fn connect(address: &str) -> std::io::Result<std::os::unix::net::UnixStream> {
        std::os::unix::net::UnixStream::connect(address)
    }

    #[cfg(target_os = "windows")]
    fn connect(address: &str) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(address)
    }

    #[test]
    fn lines_go_in_answers_come_back_and_drop_disconnects() {
        let Some(endpoint) = Endpoint::start("dev.strata.tests.agent/x", Arc::new(|| {})) else {
            // no XDG_RUNTIME_DIR on this machine: nothing to test
            return;
        };
        assert!(endpoint.address().contains("dev.strata.tests.agent_x-"));
        let Ok(mut client) = connect(endpoint.address()) else {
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
        if let Ok(mut reader) = client.try_clone().map(BufReader::new) {
            let _ = reader.read_line(&mut reply);
        }
        assert_eq!(reply, "answer\n");
        // dropping the endpoint ends the connection; the name is free again
        let address = endpoint.address().to_owned();
        drop(endpoint);
        let mut rest = Vec::new();
        assert!(matches!(client.read_to_end(&mut rest), Ok(0) | Err(_)));
        let again = (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            Endpoint::start("dev.strata.tests.agent/x", Arc::new(|| {}))
        });
        assert_eq!(
            again.as_ref().map(Endpoint::address),
            Some(address.as_str())
        );
    }
}
