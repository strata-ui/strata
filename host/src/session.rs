//! One connection, one context (spec 20.2, 20.3): HELLO, then commands in and events out.

use std::io::{self, Read, Write};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use strata::context::init_flags;
use strata::schema::{FORMAT_VERSION, SCHEMA_VERSION};
use strata::{Config, Context, Submitter};

use crate::policy::Policy;
use crate::protocol::{self, kind};

/// Spec 20.3: the protocol version of HELLO.
const PROTOCOL: u64 = 1;
/// Spec 20.3: the host reads at most this much unprocessed command data ahead.
const MAX_BACKLOG: usize = 64 << 20;
/// Spec 20.3: a connection check at least every 15 s.
const PING_EVERY: Duration = Duration::from_secs(15);
/// Spec 20.3: from this much undelivered event data on, the host stops taking frames, so the
/// core keeps coalescing (spec 08) until the client reads again.
const MAX_UNSENT: usize = 16 << 20;
/// A frame waits at most this long, so the read-ahead limit and PING are looked at often.
const FRAME_WAIT_MS: i32 = 250;
/// A connection that says no HELLO in this time is closed (it holds a process).
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// HELLO is a small JSON document.
const MAX_HELLO: u32 = 64 << 10;
const EVENT_BUFFER: usize = 4 << 20;
/// The event buffer grows up to this size for events that do not fit (spec 02.2).
const MAX_EVENT_BUFFER: usize = 256 << 20;
/// Init flags a client may ask for; embedding and the DOM backend need a host of their own.
const CLIENT_FLAGS: u32 = init_flags::DEBUG | init_flags::HEADLESS | init_flags::NO_SYSTEM_MENU;

/// What a session needs to know about its connection.
#[derive(Clone, Debug, Default)]
pub(crate) struct Options {
    /// The token HELLO must carry (spec 20.3: required for TCP and WebSocket).
    pub(crate) token: Option<String>,
    pub(crate) policy: Policy,
}

/// Messages to the client, written by a thread of their own: a client that stops reading
/// blocks that thread only, never the frame loop or the reader (spec 20.3).
#[derive(Clone, Debug)]
struct Output {
    queue: Sender<(u8, Vec<u8>)>,
    unsent: Arc<AtomicUsize>,
    gone: Arc<AtomicBool>,
}

impl Output {
    fn start(mut writer: Box<dyn Write + Send>) -> (Self, JoinHandle<()>) {
        let (queue, messages) = mpsc::channel::<(u8, Vec<u8>)>();
        let unsent = Arc::new(AtomicUsize::new(0));
        let gone = Arc::new(AtomicBool::new(false));
        let thread = {
            let (unsent, gone) = (Arc::clone(&unsent), Arc::clone(&gone));
            thread::spawn(move || {
                for (kind, payload) in messages {
                    let failed = protocol::write(&mut writer, kind, &payload).is_err();
                    unsent.fetch_sub(payload.len(), Ordering::AcqRel);
                    if failed {
                        gone.store(true, Ordering::Release);
                        break;
                    }
                }
            })
        };
        (
            Self {
                queue,
                unsent,
                gone,
            },
            thread,
        )
    }
}

fn send(output: &Output, kind: u8, payload: &[u8]) -> io::Result<()> {
    if output.gone.load(Ordering::Acquire) {
        return Err(io::ErrorKind::BrokenPipe.into());
    }
    output.unsent.fetch_add(payload.len(), Ordering::AcqRel);
    output
        .queue
        .send((kind, payload.to_vec()))
        .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))
}

fn refuse(output: &Output, error: &str) -> io::Result<()> {
    let ack = json!({ "ok": false, "error": error }).to_string();
    send(output, kind::HELLO_ACK, ack.as_bytes())?;
    send(output, kind::CLOSE, error.as_bytes())
}

/// Constant-time comparison of the token's bytes (spec 20.3); the length is not secret.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// The configuration HELLO asks for, or why it is refused.
fn hello_config(payload: &[u8], options: &Options) -> Result<(Config, Option<String>), String> {
    let hello: Value =
        serde_json::from_slice(payload).map_err(|e| format!("HELLO is no JSON: {e}"))?;
    if hello.get("protocol").and_then(Value::as_u64) != Some(PROTOCOL) {
        return Err(format!("protocol {PROTOCOL} expected"));
    }
    if hello.get("format_version").and_then(Value::as_u64) != Some(u64::from(FORMAT_VERSION)) {
        return Err(format!("format_version {FORMAT_VERSION} expected"));
    }
    if let Some(token) = &options.token {
        let given = hello.get("token").and_then(Value::as_str).unwrap_or("");
        if !same_token(given, token) {
            return Err("wrong token".to_owned());
        }
    }
    let config = hello.get("config");
    let text = |name: &str| {
        config
            .and_then(|c| c.get(name))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let flags = config
        .and_then(|c| c.get("flags"))
        .and_then(Value::as_u64)
        .and_then(|f| u32::try_from(f).ok())
        .unwrap_or(0);
    if flags & !CLIENT_FLAGS != 0 {
        return Err(format!(
            "init flags {flags:#x} are not available over a transport"
        ));
    }
    // spec 20.3: a different schema connects; the client hears about it in HELLO_ACK
    let warning = hello
        .get("schema_version")
        .and_then(Value::as_str)
        .filter(|v| *v != SCHEMA_VERSION)
        .map(|v| format!("the client's schema {v} differs from the host's {SCHEMA_VERSION}"));
    Ok((
        Config {
            flags,
            app_id: text("app_id").unwrap_or_else(|| "dev.strata.remote".to_owned()),
            app_name: text("app_name").unwrap_or_else(|| "Strata".to_owned()),
            app_version: text("app_version"),
            ..Config::default()
        },
        warning,
    ))
}

/// Command data submitted but not yet taken by a frame (spec 20.3 back pressure).
#[derive(Debug, Default)]
struct Backlog {
    bytes: Mutex<usize>,
    taken: Condvar,
}

/// Serves one connection on this thread, which becomes the context's UI thread.
///
/// # Errors
///
/// I/O errors of the connection; a refused HELLO is no error.
pub(crate) fn serve(
    input: Box<dyn Read + Send>,
    output: Box<dyn Write + Send>,
    options: &Options,
) -> io::Result<()> {
    let (out, writer) = Output::start(output);
    let result = session(input, &out, options);
    // the writer ends after the last message once every sender is gone
    drop(out);
    let _ = writer.join();
    result
}

#[expect(
    clippy::exit,
    reason = "a connection without HELLO holds a whole process; ending it is the only way out \
              of a blocking read"
)]
fn hello_deadline(said: Arc<AtomicBool>) {
    thread::spawn(move || {
        thread::sleep(HELLO_TIMEOUT);
        if !said.load(Ordering::Acquire) {
            std::process::exit(1);
        }
    });
}

fn session(mut input: Box<dyn Read + Send>, output: &Output, options: &Options) -> io::Result<()> {
    let said = Arc::new(AtomicBool::new(false));
    hello_deadline(Arc::clone(&said));
    let hello = protocol::read_limited(&mut input, MAX_HELLO);
    said.store(true, Ordering::Release);
    let Some(hello) = hello? else {
        return Ok(());
    };
    if hello.kind != kind::HELLO {
        return refuse(output, "the first message must be HELLO");
    }
    let (config, warning) = match hello_config(&hello.payload, options) {
        Ok(found) => found,
        Err(error) => return refuse(output, &error),
    };
    let context = match Context::new(&config) {
        Ok(context) => context,
        Err(error) => return refuse(output, &format!("the core refused: {error:?}")),
    };
    let mut ack = json!({
        "ok": true,
        "kernel_version": env!("CARGO_PKG_VERSION"),
        "format_version": FORMAT_VERSION,
        "schema_version": SCHEMA_VERSION,
    });
    if let Some(warning) = warning {
        ack["warning"] = Value::String(warning);
    }
    send(output, kind::HELLO_ACK, ack.to_string().as_bytes())?;

    let closed = Arc::new(AtomicBool::new(false));
    let backlog = Arc::new(Backlog::default());
    {
        let (submitter, output, closed, backlog) = (
            context.submitter(),
            output.clone(),
            Arc::clone(&closed),
            Arc::clone(&backlog),
        );
        let policy = options.policy.clone();
        thread::spawn(move || read_loop(input, &output, &submitter, &policy, &closed, &backlog));
    }
    let result = frame_loop(&context, output, &closed, &backlog);
    // spec 20.2: when the connection ends, the host closes all windows of its context
    let _ = context.shutdown();
    result
}

fn frame_loop(
    context: &Context,
    output: &Output,
    closed: &AtomicBool,
    backlog: &Backlog,
) -> io::Result<()> {
    let mut events = vec![0; EVENT_BUFFER];
    let mut last_sent = Instant::now();
    while !closed.load(Ordering::Acquire) && !output.gone.load(Ordering::Acquire) {
        if output.unsent.load(Ordering::Acquire) > MAX_UNSENT {
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        // spec 24.5: a panic in the core ends this context only, never the host process
        let frame = panic::catch_unwind(AssertUnwindSafe(|| {
            context.frame(FRAME_WAIT_MS, &mut events)
        }));
        // the frame took every batch submitted before it (spec 10.1 stage 2), QUIET ones too
        *backlog.bytes.lock().unwrap_or_else(PoisonError::into_inner) = 0;
        backlog.taken.notify_all();
        let frame = match frame {
            Ok(Ok(frame)) => frame,
            // spec 02.2: an event larger than the buffer stays queued; a larger buffer takes it
            Ok(Err(strata::Error::InvalidArgument)) if events.len() < MAX_EVENT_BUFFER => {
                events.resize(events.len() * 2, 0);
                continue;
            }
            // spec 24.5: the host ends the affected context and closes with CLOSE
            Ok(Err(e)) => return close(output, &format!("frame failed: {e:?}")),
            Err(payload) => {
                context.mark_broken(payload.as_ref());
                return close(output, "internal error: the core panicked");
            }
        };
        if closed.load(Ordering::Acquire) {
            break;
        }
        if frame.events > 0 {
            send(
                output,
                kind::EVENTS,
                events.get(..frame.written).unwrap_or(&[]),
            )?;
            last_sent = Instant::now();
        } else if last_sent.elapsed() >= PING_EVERY {
            send(output, kind::PING, &[])?;
            last_sent = Instant::now();
        }
    }
    Ok(())
}

/// Tells the client why the connection ends (spec 24.5, 20.3 `CLOSE`); the error ends the
/// session, which shuts the context down.
fn close(output: &Output, reason: &str) -> io::Result<()> {
    let _ = send(output, kind::CLOSE, reason.as_bytes());
    Err(io::Error::other(reason.to_owned()))
}

/// A command buffer without commands: wakes a waiting frame (spec 02.2) when the connection
/// ends. Not QUIET: its `BATCH_APPLIED` makes the frame return instead of waiting on.
fn empty_batch() -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    out.extend(b"STRA");
    out.extend(FORMAT_VERSION.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(32u32.to_le_bytes());
    out.extend([0; 16]);
    out
}

fn read_loop(
    mut input: Box<dyn Read + Send>,
    output: &Output,
    submitter: &Submitter,
    policy: &Policy,
    closed: &AtomicBool,
    backlog: &Backlog,
) {
    while let Ok(Some(message)) = protocol::read(&mut input) {
        match message.kind {
            kind::COMMANDS => {
                if let Err(reason) = policy.check(&message.payload) {
                    let _ = send(output, kind::CLOSE, reason.as_bytes());
                    break;
                }
                let mut bytes = backlog.bytes.lock().unwrap_or_else(PoisonError::into_inner);
                // spec 20.3: beyond 64 MiB ahead, stop reading until a frame took them
                while *bytes > MAX_BACKLOG && !closed.load(Ordering::Acquire) {
                    bytes = backlog
                        .taken
                        .wait_timeout(bytes, Duration::from_millis(100))
                        .map_or_else(|e| e.into_inner().0, |(guard, _)| guard);
                }
                *bytes += message.payload.len();
                drop(bytes);
                // a buffer the core refuses at the header is the client's error; it hears
                // about it through CLOSE, as strata_submit would return an error
                if let Err(error) = submitter.submit(&message.payload) {
                    let _ = send(
                        output,
                        kind::CLOSE,
                        format!("submit failed: {error:?}").as_bytes(),
                    );
                    break;
                }
            }
            kind::PING => {
                if send(output, kind::PONG, &[]).is_err() {
                    break;
                }
            }
            kind::CLOSE => break,
            // PONG answers our PING; anything else is unknown and skipped
            _ => {}
        }
    }
    closed.store(true, Ordering::Release);
    let _ = submitter.submit(&empty_batch());
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex, PoisonError};

    use strata::context::init_flags;
    use strata::{Config, Context};

    use super::{Backlog, Options, Output, empty_batch, frame_loop, hello_config, same_token};
    use crate::protocol::{self, kind};

    /// A writer whose bytes the test reads afterwards.
    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Spec 24.5: when the core fails a frame, the host closes the connection with CLOSE.
    #[test]
    fn a_failed_frame_closes_the_connection() {
        let config = Config {
            flags: init_flags::HEADLESS,
            app_id: "dev.strata.host-test".to_owned(),
            app_name: "Host test".to_owned(),
            ..Config::default()
        };
        let context = Context::new(&config).unwrap();
        // as after a caught panic: every later frame answers STRATA_E_INTERNAL
        context.mark_broken(&"test panic");
        let sink = Sink::default();
        let (output, writer) = Output::start(Box::new(sink.clone()));
        let result = frame_loop(
            &context,
            &output,
            &AtomicBool::new(false),
            &Backlog::default(),
        );
        assert!(result.is_err());
        drop(output);
        writer.join().unwrap();
        let bytes = sink.0.lock().unwrap().clone();
        let message = protocol::read(&mut bytes.as_slice()).unwrap().unwrap();
        assert_eq!(message.kind, kind::CLOSE);
        assert_eq!(message.payload, b"frame failed: Internal");
        let _ = context.shutdown();
    }

    #[test]
    fn hello_is_checked_before_a_context_exists() {
        let options = Options {
            token: Some("secret".to_owned()),
            ..Options::default()
        };
        let ok = br#"{"protocol":1,"format_version":1,"token":"secret","config":{"app_id":"a.b","flags":2}}"#;
        let (config, warning) = hello_config(ok, &options).unwrap_or_default();
        assert_eq!((config.app_id.as_str(), config.flags), ("a.b", 2));
        assert!(warning.is_none());
        let wrong = br#"{"protocol":1,"format_version":1,"token":"guess"}"#;
        assert_eq!(
            hello_config(wrong, &options).err().as_deref(),
            Some("wrong token")
        );
        assert!(
            hello_config(
                br#"{"protocol":1,"format_version":2,"token":"secret"}"#,
                &options
            )
            .is_err()
        );
        let embedded =
            br#"{"protocol":1,"format_version":1,"token":"secret","config":{"flags":4}}"#;
        assert!(hello_config(embedded, &options).is_err());
        assert!(hello_config(b"not json", &options).is_err());
        assert!(same_token("abc", "abc"));
        assert!(!same_token("abc", "abd"));
        assert!(!same_token("abc", "ab"));
        assert!(strata::parser::Batch::new(&empty_batch()).is_ok());
    }
}
