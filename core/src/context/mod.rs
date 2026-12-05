//! The context and frame pipeline (spec 02, 10): ties parser, nodes and style together, queues
//! batches from any thread and delivers events on the UI thread.

pub mod events;
mod kernel;
mod loader;
mod platform_info;
pub mod record;
mod trace;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

pub use kernel::{Diagnostic, Kernel};

use crate::log::Level;
use crate::parser::{Batch, HeaderError};
use crate::platform::{self, Backend, PlatformEvent, ThreadBound, Waker};

/// Longest wait between two frames while animations run: one display interval at 60 Hz.
const ANIMATION_FRAME: Duration = Duration::from_millis(16);

/// Initialization flags (spec 02.1 `StrataInitFlags`).
pub mod init_flags {
    /// Extra checks, lint diagnostics.
    pub const DEBUG: u32 = 1 << 0;
    /// No display, render to memory.
    pub const HEADLESS: u32 = 1 << 1;
    /// The host drives the event loop.
    pub const EMBEDDED: u32 = 1 << 2;
    /// macOS: no standard menu bar.
    pub const NO_SYSTEM_MENU: u32 = 1 << 3;
    /// Web: DOM backend.
    pub const WEB_DOM: u32 = 1 << 4;
}

/// Lines an agent may send while the user has not answered yet (spec 18.7 `mixed`).
#[cfg(not(target_family = "wasm"))]
const MAX_HELD: usize = 32;

/// The agent connections of `agent_access mixed` (spec 18.7).
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Default)]
struct AgentGate {
    /// Allowed by the user, until they disconnect.
    allowed: std::collections::HashSet<u64>,
    /// Asked about, with the lines that came meanwhile.
    waiting: std::collections::HashMap<u64, Vec<String>>,
    /// The `agent_access` these connections were made under.
    mode: u32,
}

/// How often hot reload looks at the watched files.
const WATCH_INTERVAL: Duration = Duration::from_millis(500);

/// Hot reload's view of the watched files (spec 27.4).
#[derive(Debug, Default)]
struct Watch {
    /// The next look; `None` before the first.
    next: Option<Instant>,
    /// The modification time last seen per resource.
    seen: std::collections::HashMap<u32, Option<std::time::SystemTime>>,
}

/// Smallest event buffer `frame` accepts (spec 02.2).
pub const MIN_EVENT_BUFFER: usize = 4096;

/// Errors of the C functions (spec 24.1); [`Error::code`] gives the return code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// `STRATA_E_INVALID_ARGUMENT`.
    InvalidArgument,
    /// `STRATA_E_BAD_MAGIC`.
    BadMagic,
    /// `STRATA_E_UNSUPPORTED_VERSION`.
    UnsupportedVersion,
    /// `STRATA_E_MALFORMED_BUFFER`.
    MalformedBuffer,
    /// `STRATA_E_NOT_UI_THREAD`.
    NotUiThread,
    /// `STRATA_E_SHUT_DOWN`.
    ShutDown,
    /// `STRATA_E_PLATFORM`.
    Platform,
    /// `STRATA_E_OUT_OF_MEMORY`.
    OutOfMemory,
    /// `STRATA_E_GPU_UNAVAILABLE`.
    GpuUnavailable,
    /// `STRATA_E_ALREADY_INITIALIZED`.
    AlreadyInitialized,
    /// `STRATA_E_INTERNAL`.
    Internal,
}

impl Error {
    /// Return code of the C ABI (spec 02.1).
    pub fn code(self) -> i32 {
        match self {
            Self::InvalidArgument => -1,
            Self::BadMagic => -2,
            Self::UnsupportedVersion => -3,
            Self::MalformedBuffer => -4,
            Self::NotUiThread => -5,
            Self::ShutDown => -6,
            Self::Platform => -7,
            Self::OutOfMemory => -8,
            Self::GpuUnavailable => -9,
            Self::AlreadyInitialized => -10,
            Self::Internal => -11,
        }
    }
}

impl From<HeaderError> for Error {
    fn from(e: HeaderError) -> Self {
        match e {
            HeaderError::BadMagic => Self::BadMagic,
            HeaderError::UnsupportedVersion => Self::UnsupportedVersion,
            HeaderError::Malformed => Self::MalformedBuffer,
            HeaderError::OutOfMemory => Self::OutOfMemory,
        }
    }
}

/// Configuration (spec 02.1 `StrataConfig`), with strings already copied.
#[derive(Clone, Debug, Default)]
pub struct Config {
    /// `StrataInitFlags`.
    pub flags: u32,
    /// `StrataRenderer`.
    pub renderer: u32,
    /// Reverse-DNS application ID.
    pub app_id: String,
    /// Display name.
    pub app_name: String,
    /// Version text.
    pub app_version: Option<String>,
    /// Root for relative resource paths.
    pub resource_root: Option<String>,
    /// 0 = coalesce per frame, 1 = no coalescing (spec 08.3).
    pub max_event_coalesce_ms: u32,
}

#[derive(Debug, Default)]
struct Pending {
    batches: VecDeque<Batch>,
    shut_down: bool,
}

/// `last_batch` before the first batch.
const NO_BATCH: u64 = u64::MAX;

/// Calls of UI-thread functions from other threads, reported as `WRONG_THREAD` on the next
/// frame (spec 24.3).
#[derive(Debug, Default)]
struct WrongThread {
    /// Calls since the last report.
    count: u32,
    /// The function of the first of them.
    first: &'static str,
}

/// State shared between the UI thread and submitting threads.
struct Shared {
    pending: Mutex<Pending>,
    kernel: Mutex<Kernel>,
    /// The windowing backend; `None` after shutdown. Only usable on the UI thread.
    backend: Mutex<Option<ThreadBound<Box<dyn Backend>>>>,
    waker: Waker,
    ui_thread: ThreadId,
    embedded: bool,
    broken: AtomicBool,
    started: AtomicBool,
    /// The ID of the batch applied last, or [`NO_BATCH`]; named by the crash summary (spec 24.5).
    last_batch: AtomicU64,
    /// Calls from the wrong thread not reported yet (spec 24.3).
    wrong_thread: Mutex<WrongThread>,
    /// Reads and decodes resources (spec 05.6).
    loader: loader::Loader,
    /// Images converted for the renderer.
    images: Mutex<crate::render::ImageCache>,
    /// `STRATA_RECORD` (spec 27.4); `None` without one or after a write failed.
    recorder: Mutex<Option<record::Recorder>>,
    /// `STRATA_TRACE` (spec 27.4); `None` without one or after a write failed.
    tracer: Mutex<Option<trace::Tracer>>,
    /// A trace runs: the stages are timed. Off again after a write failed.
    tracing: AtomicBool,
    /// The performance overlay is on (`DEBUG_SET` bit 3): the stages are timed.
    timing: AtomicBool,
    /// The time of each stage of the current frame, for the performance overlay.
    stage_times: Mutex<Vec<(String, f32)>>,
    /// Hot reload (spec 27.4): when to look at the files next, and their last change.
    watch: Mutex<Watch>,
    /// `agent_access mixed` (spec 18.7): connections the user allowed, and the lines of
    /// those still waiting for an answer.
    #[cfg(not(target_family = "wasm"))]
    agent_gate: Mutex<AgentGate>,
    /// The agent endpoint while `agent_access` allows it (spec 18.7).
    #[cfg(not(target_family = "wasm"))]
    endpoint: Mutex<Option<platform::agent::Endpoint>>,
    /// App ID and name of the configuration, for the endpoint.
    names: (String, String),
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("ui_thread", &self.ui_thread)
            .finish_non_exhaustive()
    }
}

/// Result of one `frame` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameOutput {
    /// Number of events written.
    pub events: u32,
    /// Bytes written.
    pub written: usize,
}

/// A Strata context (spec 02). Create it on the thread that becomes the UI thread.
#[derive(Clone, Debug)]
pub struct Context {
    shared: Arc<Shared>,
}

/// A cheap handle for submitting from other threads (spec 02.2 `strata_submit`).
#[derive(Clone, Debug)]
pub struct Submitter {
    shared: Arc<Shared>,
}

fn submit_to(shared: &Shared, buffer: &[u8]) -> Result<(), Error> {
    if shared.broken.load(Ordering::Acquire) {
        return Err(Error::Internal);
    }
    // spec 02.2: only the header is checked synchronously; the buffer is copied
    let batch = Batch::new(buffer)?;
    let mut pending = shared.pending.lock().map_err(|_| Error::Internal)?;
    if pending.shut_down {
        return Err(Error::ShutDown);
    }
    // spec 10.1: the queue position under this lock is the global arrival order
    pending.batches.push_back(batch);
    drop(pending);
    // spec 02.2: a submit wakes a blocking strata_frame
    (shared.waker)();
    Ok(())
}

impl Submitter {
    /// Queues a command buffer (spec 02.2).
    ///
    /// # Errors
    ///
    /// Header errors, [`Error::ShutDown`] after shutdown, [`Error::Internal`] after a panic.
    pub fn submit(&self, buffer: &[u8]) -> Result<(), Error> {
        submit_to(&self.shared, buffer)
    }
}

impl Context {
    /// Creates a context; the calling thread becomes the UI thread (spec 02.2).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] for missing names or an unknown renderer,
    /// [`Error::Platform`] when no display or event loop is available,
    /// [`Error::GpuUnavailable`] when the GPU renderer is required (no GPU renderer yet).
    pub fn new(config: &Config) -> Result<Self, Error> {
        if config.app_id.is_empty() || config.app_name.is_empty() {
            return Err(Error::InvalidArgument);
        }
        // spec 02.2 renderer choice; only the CPU renderer exists so far
        let renderer = match config.renderer {
            0 | 2 => 2,
            1 => return Err(Error::GpuUnavailable),
            _ => return Err(Error::InvalidArgument),
        };
        // spec 19.1: in embedded mode the core opens no event loop of its own. Pumping winit
        // would also take the host's window messages, so embedded windows draw on the host's
        // surfaces (spec 19.4) and the host forwards their input.
        let backend = if config.flags & init_flags::HEADLESS != 0 {
            platform::headless()
        } else if config.flags & init_flags::EMBEDDED != 0 {
            platform::embedded()
        } else {
            platform::native().map_err(|_| {
                log!(Level::Error, "no display or event loop available");
                Error::Platform
            })?
        };
        let headless = backend.info().platform == crate::schema::enums::platform::HEADLESS;
        let loader = loader::Loader::new(
            config.resource_root.as_ref().map(std::path::PathBuf::from),
            !headless,
            backend.waker(),
        );
        let recorder = start_recording(config);
        let tracer = std::env::var("STRATA_TRACE")
            .ok()
            .filter(|p| !p.is_empty())
            .and_then(|p| trace::Tracer::create(&p));
        let mut kernel = Kernel::new(backend.info(), renderer);
        // spec 24: STRATA_INIT_DEBUG reports lint diagnostics
        kernel.set_lint_always(config.flags & init_flags::DEBUG != 0);
        kernel.set_event_coalescing(config.max_event_coalesce_ms);
        // spec 27.4: in debug mode templates and styles loaded by path reload on change
        kernel.set_hot_reload(config.flags & init_flags::DEBUG != 0);
        // spec 27.4: STRATA_INSPECT=1 opens the Inspector
        // only with windows of its own: headless and embedded contexts show none
        let native = config.flags & (init_flags::HEADLESS | init_flags::EMBEDDED) == 0;
        kernel.set_inspect(native && std::env::var("STRATA_INSPECT").is_ok_and(|v| v == "1"));
        if recorder.is_some() {
            kernel.start_recording();
        }
        kernel.set_clipboard(platform::clipboard::for_context(headless));
        let shared = Shared {
            pending: Mutex::new(Pending::default()),
            kernel: Mutex::new(kernel),
            waker: backend.waker(),
            backend: Mutex::new(Some(ThreadBound::new(backend))),
            ui_thread: std::thread::current().id(),
            embedded: config.flags & init_flags::EMBEDDED != 0,
            broken: AtomicBool::new(false),
            started: AtomicBool::new(false),
            last_batch: AtomicU64::new(NO_BATCH),
            wrong_thread: Mutex::default(),
            loader,
            images: Mutex::default(),
            recorder: Mutex::new(recorder),
            tracing: AtomicBool::new(tracer.is_some()),
            timing: AtomicBool::new(false),
            stage_times: Mutex::default(),
            watch: Mutex::default(),
            #[cfg(not(target_family = "wasm"))]
            agent_gate: Mutex::default(),
            #[cfg(not(target_family = "wasm"))]
            endpoint: Mutex::new(None),
            names: (config.app_id.clone(), config.app_name.clone()),
            tracer: Mutex::new(tracer),
        };
        log!(
            Level::Info,
            "context created: app {}, flags {:#x}, platform {}",
            config.app_id,
            config.flags,
            std::env::consts::OS
        );
        Ok(Self {
            shared: Arc::new(shared),
        })
    }

    /// A handle for other threads.
    pub fn submitter(&self) -> Submitter {
        Submitter {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Queues a command buffer (spec 02.2).
    ///
    /// # Errors
    ///
    /// See [`Submitter::submit`].
    pub fn submit(&self, buffer: &[u8]) -> Result<(), Error> {
        submit_to(&self.shared, buffer)
    }

    /// Marks the context as corrupted after a caught panic (spec 02.4) and writes the crash
    /// summary of spec 24.5 with the panic's `payload` to the log.
    pub fn mark_broken(&self, payload: &(dyn std::any::Any + Send)) {
        let last = self.shared.last_batch.load(Ordering::Acquire);
        crate::log::crash(u32::try_from(last).ok(), payload);
        self.shared.broken.store(true, Ordering::Release);
    }

    /// `Ok` on the UI thread; elsewhere [`Error::NotUiThread`], and the call `function` is
    /// reported as `WRONG_THREAD` on the next frame (spec 24.3).
    fn check_ui_thread(&self, function: &'static str) -> Result<(), Error> {
        if std::thread::current().id() == self.shared.ui_thread {
            return Ok(());
        }
        // the WRONG_THREAD diagnostic of the next frame logs at error, once per frame
        log!(Level::Debug, "{function} called outside the UI thread");
        let mut wrong = self
            .shared
            .wrong_thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if wrong.count == 0 {
            wrong.first = function;
        }
        wrong.count = wrong.count.saturating_add(1);
        Err(Error::NotUiThread)
    }

    /// Reports the calls from other threads since the last frame (spec 24.3).
    fn report_wrong_thread(&self, kernel: &mut Kernel) {
        let wrong = std::mem::take(
            &mut *self
                .shared
                .wrong_thread
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        if wrong.count == 0 {
            return;
        }
        let more = match wrong.count - 1 {
            0 => String::new(),
            n => format!(" (and {n} more from other threads)"),
        };
        kernel.push_wrong_thread(&format!(
            "{} called outside the UI thread; it returned STRATA_E_NOT_UI_THREAD{more}",
            wrong.first
        ));
    }

    fn kernel(&self) -> Result<MutexGuard<'_, Kernel>, Error> {
        self.shared.kernel.lock().map_err(|_| Error::Internal)
    }

    /// Runs one frame and writes events into `events` (spec 02.2, 10.2).
    ///
    /// # Errors
    ///
    /// [`Error::NotUiThread`], [`Error::InvalidArgument`] for buffers below
    /// [`MIN_EVENT_BUFFER`] or too small for the next event, [`Error::ShutDown`],
    /// [`Error::Internal`].
    pub fn frame(&self, timeout_ms: i32, events: &mut [u8]) -> Result<FrameOutput, Error> {
        self.check_ui_thread("strata_frame")?;
        if self.shared.broken.load(Ordering::Acquire) {
            return Err(Error::Internal);
        }
        // spec 02.2 defines 0, -1 and positive timeouts only
        if events.len() < MIN_EVENT_BUFFER || timeout_ms < -1 {
            return Err(Error::InvalidArgument);
        }
        let timeout_ms = if self.shared.embedded { 0 } else { timeout_ms };
        let deadline = u64::try_from(timeout_ms)
            .ok()
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        let mut slot = self.shared.backend.lock().map_err(|_| Error::Internal)?;
        let backend = slot
            .as_mut()
            .ok_or(Error::ShutDown)?
            .get_mut()
            .ok_or(Error::NotUiThread)?;
        if !self.shared.started.swap(true, Ordering::AcqRel) {
            self.kernel()?.startup_events();
        }
        let mut reports = Vec::new();
        loop {
            // stage 1: operating system events (spec 10.2)
            backend.pump(Some(Duration::ZERO), &mut reports);
            self.report(&mut reports)?;
            // stage 2: apply pending batches in arrival order (spec 10.1)
            let batches = self.take_pending()?;
            let begin = self.trace_now();
            let mut kernel = self.kernel()?;
            self.report_wrong_thread(&mut kernel);
            for batch in &batches {
                self.shared
                    .last_batch
                    .store(u64::from(batch.header().batch_id), Ordering::Release);
                kernel.apply(batch);
                self.record_commands(&kernel, batch);
            }
            #[cfg(not(target_family = "wasm"))]
            self.serve_agents(&mut kernel);
            #[cfg(not(target_family = "wasm"))]
            self.poll_reloads(&mut kernel, false);
            let timing = kernel.wants_stage_times();
            if timing && !self.shared.timing.swap(true, Ordering::Relaxed) {
                // the overlay starts again: no times from an earlier run
                self.shared
                    .stage_times
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clear();
            } else if !timing {
                self.shared.timing.store(false, Ordering::Relaxed);
            }
            // spec 05.6: loads start now, results arrive in this or a later frame
            let mut done = Vec::new();
            let mut jobs = kernel.take_load_jobs();
            if self.recording() {
                for job in &mut jobs {
                    // a hot reload is a debugging aid, not part of what the app did
                    job.keep_bytes = !job.reload;
                }
            }
            self.shared.loader.start(jobs, &mut done);
            done.extend(self.shared.loader.finished());
            let loaded = done.len();
            for result in done {
                self.record_resource(&result);
                kernel.finish_load(result);
            }
            // spec 27.4: a file is watched from the time it was read, not from the next look
            #[cfg(not(target_family = "wasm"))]
            if loaded > 0 {
                self.seed_watch(&kernel);
            }
            drop(kernel);
            // applying and the loads that finished: nothing to show when both were empty
            if !batches.is_empty() || loaded > 0 {
                self.trace_span("apply", begin);
            }
            let begin = self.trace_now();
            self.flush_ops(backend.as_mut(), &mut reports)?;
            let mut kernel = self.kernel()?;
            // spec 15.5: animations advance to the time of this frame, before layout reads them
            kernel.tick_animations();
            kernel.tick_input();
            kernel.tick_scroll();
            self.trace_span("platform and animation", begin);
            // stage 6: layout; stages 8 and 9: scene and rendering (spec 10.2)
            let begin = self.trace_now();
            kernel.layout();
            self.trace_span("layout", begin);
            let begin = self.trace_now();
            if kernel.wants_stage_times() {
                let times = self
                    .shared
                    .stage_times
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                kernel.set_stage_times(times);
            }
            let drawings = kernel.scenes();
            self.trace_span("scene", begin);
            if !drawings.is_empty() {
                let begin = self.trace_now();
                drop(kernel);
                let mut images = self
                    .shared
                    .images
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                for drawing in &drawings {
                    let frame = drawing.draw(&mut images);
                    if let Some(frame) = self.kernel()?.keep_frame(drawing, frame) {
                        backend.present(drawing.window, frame);
                    }
                }
                images.sweep();
                drop(images);
                self.trace_span("render", begin);
                kernel = self.kernel()?;
            }
            let timed_out = deadline.is_some_and(|d| Instant::now() >= d);
            let animating = kernel.animating();
            let kernel_caret_wait = kernel
                .wake_in()
                // at most a day: a timer never needs more, and Duration cannot hold every f64
                .map(|ms| Duration::from_secs_f64(ms.clamp(1.0, 86_400_000.0) / 1000.0));
            // spec 19.1 step 4: the host calls again at its next display refresh
            // a blinking caret too: the host has no timer of the core's
            if self.shared.embedded
                && (animating || self.shared.loader.busy() || kernel.wake_in().is_some())
            {
                kernel.request_redraws();
            }
            if kernel.has_events() || timeout_ms == 0 || timed_out {
                let written = kernel.write_events(events).ok_or(Error::InvalidArgument)?;
                self.record_events(&kernel);
                self.trace_frame(written.count);
                #[cfg(not(target_family = "wasm"))]
                self.notify_agents(&mut kernel);
                return Ok(FrameOutput {
                    events: written.count,
                    written: written.bytes,
                });
            }
            drop(kernel);
            if self.has_pending()? {
                continue;
            }
            // nothing to deliver: wait for the OS, a submit or the deadline; running animations
            // need the next frame within a display interval (spec 15)
            let wait = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            // a blinking caret or a tooltip delay wakes the loop when it is due only
            let caret = kernel_caret_wait;
            let wait = if animating {
                Some(wait.map_or(ANIMATION_FRAME, |w| w.min(ANIMATION_FRAME)))
            } else if let Some(c) = caret {
                Some(wait.map_or(c, |w| w.min(c)))
            } else {
                wait
            };
            // spec 27.4: watched files are looked at while the app idles too
            let wait = if self.watching() {
                Some(wait.map_or(WATCH_INTERVAL, |w| w.min(WATCH_INTERVAL)))
            } else {
                wait
            };
            backend.pump(wait, &mut reports);
            self.report(&mut reports)?;
        }
    }

    /// Runs `write` on the recorder, if there is one; a failed write ends the recording.
    fn with_recorder(&self, write: impl FnOnce(&mut record::Recorder) -> bool) {
        let mut slot = self
            .shared
            .recorder
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(recorder) = slot.as_mut()
            && !write(recorder)
        {
            log!(
                Level::Warn,
                "STRATA_RECORD: a write failed, the recording ends"
            );
            *slot = None;
        }
    }

    /// The agent endpoint (spec 18.7): opened or closed as `agent_access` says, requests
    /// answered with the kernel's state of this frame.
    #[cfg(not(target_family = "wasm"))]
    fn serve_agents(&self, kernel: &mut Kernel) {
        use crate::schema::enums::checked;
        use platform::agent::{AgentEvent, Endpoint};
        let access = kernel.agent_access();
        let mut slot = self
            .shared
            .endpoint
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut gate = self
            .shared
            .agent_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // every change of mode starts over: the old endpoint and all its connections go, so
        // nobody connected under `true` keeps listening under `mixed` (spec 18.7)
        if gate.mode != access {
            gate.mode = access;
            gate.allowed.clear();
            gate.waiting.clear();
            if slot.take().is_some() {
                kernel.agent_reset();
            }
        }
        if access != checked::TRUE && access != checked::MIXED {
            return;
        }
        let mixed = access == checked::MIXED;
        if slot.is_none() {
            // `None` again while an earlier endpoint of this process is still going away;
            // the next frame tries again
            *slot = Endpoint::start(&self.shared.names.0, self.shared.waker.clone());
            kernel.agent_reset();
            gate.allowed.clear();
            gate.waiting.clear();
        }
        let Some(endpoint) = slot.as_ref() else {
            return;
        };
        let info = kernel::AgentInfo {
            app_id: &self.shared.names.0,
            app_name: &self.shared.names.1,
        };
        // spec 18.7 `mixed`: the user's answers; a connection waits until then
        for (connection, allowed) in kernel.take_agent_answers() {
            let held = gate.waiting.remove(&connection).unwrap_or_default();
            if allowed {
                gate.allowed.insert(connection);
                for line in held {
                    if let Some(answer) = kernel.agent_request(connection, &line, info) {
                        endpoint.send(connection, answer);
                    }
                }
            } else {
                endpoint.disconnect(connection);
            }
        }
        for event in endpoint.take() {
            match event {
                AgentEvent::Opened(connection, program) => {
                    if mixed {
                        if kernel.agent_ask(connection, program.as_deref(), info.app_name) {
                            gate.waiting.insert(connection, Vec::new());
                        } else {
                            // nobody can be asked here: no connection without the user's yes
                            endpoint.disconnect(connection);
                        }
                    }
                }
                AgentEvent::Line(connection, line) => {
                    if mixed && !gate.allowed.contains(&connection) {
                        // held until the user answers; a client that sends a lot meanwhile
                        // is cut off
                        match gate.waiting.get_mut(&connection) {
                            Some(held) if held.len() < MAX_HELD => held.push(line),
                            _ => endpoint.disconnect(connection),
                        }
                        continue;
                    }
                    if let Some(answer) = kernel.agent_request(connection, &line, info) {
                        endpoint.send(connection, answer);
                    }
                }
                AgentEvent::Closed(connection) => {
                    gate.waiting.remove(&connection);
                    gate.allowed.remove(&connection);
                    kernel.agent_closed(connection);
                }
            }
        }
    }

    /// `tree.changed` to the subscribed agents after a frame that changed a tree.
    #[cfg(not(target_family = "wasm"))]
    fn notify_agents(&self, kernel: &mut Kernel) {
        let slot = self
            .shared
            .endpoint
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(endpoint) = slot.as_ref() {
            for connection in kernel.agent_changes() {
                endpoint.send(connection, kernel::tree_changed());
            }
        }
    }

    /// Whether hot reload watches files (the loop then wakes to look at them).
    fn watching(&self) -> bool {
        !self
            .shared
            .watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .seen
            .is_empty()
    }

    /// Notes the modification time of watched resources not looked at yet.
    #[cfg(not(target_family = "wasm"))]
    fn seed_watch(&self, kernel: &Kernel) {
        let watched = kernel.watched_resources();
        if watched.is_empty() {
            return;
        }
        let mut watch = self
            .shared
            .watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (id, source) in watched {
            watch
                .seen
                .entry(id)
                .or_insert_with(|| self.shared.loader.modified(&source));
        }
    }

    /// Hot reload (spec 27.4): every half second, or now with `force`, the files of the
    /// watched templates and styles are looked at; a changed one loads again.
    #[cfg(not(target_family = "wasm"))]
    fn poll_reloads(&self, kernel: &mut Kernel, force: bool) {
        let watched = kernel.watched_resources();
        let mut watch = self
            .shared
            .watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if watched.is_empty() {
            watch.seen.clear();
            return;
        }
        let now = Instant::now();
        if !force && watch.next.is_some_and(|n| now < n) {
            return;
        }
        watch.next = Some(now + WATCH_INTERVAL);
        let mut seen = std::collections::HashMap::new();
        for (id, source) in watched {
            let modified = self.shared.loader.modified(&source);
            // the first look only notes the time
            if watch
                .seen
                .get(&id)
                .is_some_and(|before| *before != modified)
            {
                kernel.reload_resource(id);
            }
            seen.insert(id, modified);
        }
        watch.seen = seen;
    }

    /// The start of a stage, only while a trace runs or the performance overlay is on: no
    /// clock read on the frame path otherwise.
    fn trace_now(&self) -> Option<Instant> {
        (self.shared.tracing.load(Ordering::Relaxed) || self.shared.timing.load(Ordering::Relaxed))
            .then(Instant::now)
    }

    /// One stage of the frame in the trace (spec 27.4 `STRATA_TRACE`).
    fn trace_span(&self, name: &str, begin: Option<Instant>) {
        if let Some(begin) = begin {
            if self.shared.timing.load(Ordering::Relaxed) {
                // spec 06 DEBUG_SET bit 3: the stage's time for the performance overlay
                let ms = begin.elapsed().as_secs_f32() * 1000.0;
                let mut times = self
                    .shared
                    .stage_times
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                match times.iter_mut().find(|(n, _)| n == name) {
                    Some(entry) => entry.1 = ms,
                    None => times.push((name.to_owned(), ms)),
                }
            }
            self.with_tracer(|t| t.span(name, begin));
        }
    }

    /// The end of a frame: its event count, then the trace goes to disk.
    fn trace_frame(&self, events: u32) {
        if self.shared.tracing.load(Ordering::Relaxed) {
            self.with_tracer(|t| t.counter("events", u64::from(events)) && t.flush());
        }
    }

    fn with_tracer(&self, write: impl FnOnce(&mut trace::Tracer) -> bool) {
        let mut slot = self
            .shared
            .tracer
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(tracer) = slot.as_mut()
            && !write(tracer)
        {
            log!(Level::Warn, "STRATA_TRACE: a write failed, the trace ends");
            *slot = None;
            self.shared.tracing.store(false, Ordering::Relaxed);
        }
    }

    fn recording(&self) -> bool {
        self.shared.recorder.lock().is_ok_and(|slot| slot.is_some())
    }

    fn record_commands(&self, kernel: &Kernel, batch: &Batch) {
        self.with_recorder(|r| {
            let bytes = record::redact_commands(batch, kernel.secret_records());
            r.entry(record::kind::COMMANDS, &bytes)
        });
    }

    /// The bytes the loader read for a path resource, in load order (spec 27.5 kind 4).
    fn record_resource(&self, result: &kernel::resources::LoadResult) {
        let Some((path, bytes)) = &result.read else {
            return;
        };
        self.with_recorder(|r| {
            let entry = record::resource_entry(result.id, bytes.as_deref(), path);
            r.entry(record::kind::RESOURCE, &entry)
        });
    }

    fn record_events(&self, kernel: &Kernel) {
        self.with_recorder(|r| {
            r.entry(record::kind::EVENTS, kernel.recorded_events()) && r.flush()
        });
    }

    /// Hands window operations to the platform until none are left; a report can cause new
    /// ones (a close request without `prevent_close` closes the window, spec 16.1).
    fn flush_ops(
        &self,
        backend: &mut dyn Backend,
        reports: &mut Vec<PlatformEvent>,
    ) -> Result<(), Error> {
        loop {
            let ops = self.kernel()?.take_platform_ops();
            if ops.is_empty() {
                return Ok(());
            }
            for op in ops {
                backend.apply(op);
            }
            backend.pump(Some(Duration::ZERO), reports);
            self.report(reports)?;
        }
    }

    fn report(&self, reports: &mut Vec<PlatformEvent>) -> Result<(), Error> {
        if reports.is_empty() {
            return Ok(());
        }
        let mut kernel = self.kernel()?;
        for ev in reports.drain(..) {
            kernel.platform_event(ev);
        }
        Ok(())
    }

    fn take_pending(&self) -> Result<Vec<Batch>, Error> {
        let mut pending = self.shared.pending.lock().map_err(|_| Error::Internal)?;
        if pending.shut_down {
            return Err(Error::ShutDown);
        }
        Ok(pending.batches.drain(..).collect())
    }

    fn has_pending(&self) -> Result<bool, Error> {
        Ok(!self
            .shared
            .pending
            .lock()
            .map_err(|_| Error::Internal)?
            .batches
            .is_empty())
    }

    /// The last frame the headless renderer drew for `window` (spec 27.1 render tests); `None`
    /// for native windows, windows not drawn yet and other threads than the UI thread.
    pub fn window_frame(&self, window: u32) -> Option<crate::render::Frame> {
        self.check_ui_thread("window_frame").ok()?;
        self.kernel().ok()?.frame_of(window).cloned()
    }

    /// Closes all windows and shuts the context down (spec 02.2). Later submits return
    /// [`Error::ShutDown`].
    ///
    /// # Errors
    ///
    /// [`Error::NotUiThread`].
    pub fn shutdown(&self) -> Result<(), Error> {
        self.check_ui_thread("strata_shutdown")?;
        log!(Level::Info, "context shut down");
        // a recording keeps what came after the last frame (spec 27.4)
        self.with_recorder(record::Recorder::flush);
        // both locks guard plain data, so a panic elsewhere must not stop the shutdown: a
        // backend left behind would keep native windows open and the event loop taken
        let mut pending = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        pending.shut_down = true;
        pending.batches.clear();
        drop(pending);
        // dropping the backend on the UI thread closes its native windows
        let backend = self
            .shared
            .backend
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(backend);
        (self.shared.waker)();
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// Starts a recording when `STRATA_RECORD` names a file (spec 27.4) and writes the
/// configuration as its first entry.
fn start_recording(config: &Config) -> Option<record::Recorder> {
    let path = std::env::var("STRATA_RECORD")
        .ok()
        .filter(|p| !p.is_empty())?;
    let mut recorder = record::Recorder::create(&path)?;
    let text = |value: Option<&str>| value.map_or_else(|| "null".to_owned(), json_string);
    let json = format!(
        "{{\"app_id\":{},\"app_name\":{},\"app_version\":{},\"resource_root\":{},\"flags\":{},\"renderer\":{}}}",
        json_string(&config.app_id),
        json_string(&config.app_name),
        text(config.app_version.as_deref()),
        text(config.resource_root.as_deref()),
        config.flags,
        config.renderer,
    );
    recorder
        .entry(record::kind::CONFIG, json.as_bytes())
        .then_some(recorder)
}

/// A JSON string literal.
fn json_string(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
