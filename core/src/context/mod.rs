//! The context and frame pipeline (spec 02, 10): ties parser, nodes and style together, queues
//! batches from any thread and delivers events on the UI thread.

pub mod events;
mod kernel;
mod platform_info;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

pub use kernel::{Diagnostic, Kernel};

use crate::parser::{Batch, HeaderError};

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
    /// 0 = default coalescing.
    pub max_event_coalesce_ms: u32,
}

#[derive(Debug, Default)]
struct Pending {
    batches: VecDeque<Batch>,
    shut_down: bool,
}

#[derive(Debug)]
struct Shared {
    pending: Mutex<Pending>,
    wake: Condvar,
    kernel: Mutex<Kernel>,
    ui_thread: ThreadId,
    embedded: bool,
    broken: AtomicBool,
    started: AtomicBool,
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
    shared.wake.notify_all();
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
    /// [`Error::InvalidArgument`] for missing names, [`Error::Platform`] when no windowing
    /// backend is available (only headless mode exists in this version),
    /// [`Error::GpuUnavailable`] when the GPU renderer is required.
    pub fn new(config: &Config) -> Result<Self, Error> {
        if config.app_id.is_empty() || config.app_name.is_empty() {
            return Err(Error::InvalidArgument);
        }
        let headless = config.flags & init_flags::HEADLESS != 0;
        if !headless {
            return Err(Error::Platform);
        }
        // spec 02.2 renderer choice; headless renders with the CPU renderer
        let renderer = match config.renderer {
            0 | 2 => 2,
            1 => return Err(Error::GpuUnavailable),
            _ => return Err(Error::InvalidArgument),
        };
        let shared = Shared {
            pending: Mutex::new(Pending::default()),
            wake: Condvar::new(),
            kernel: Mutex::new(Kernel::new(headless, renderer)),
            ui_thread: std::thread::current().id(),
            embedded: config.flags & init_flags::EMBEDDED != 0,
            broken: AtomicBool::new(false),
            started: AtomicBool::new(false),
        };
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

    /// Marks the context as corrupted after a caught panic (spec 02.4).
    pub fn mark_broken(&self) {
        self.shared.broken.store(true, Ordering::Release);
    }

    fn check_ui_thread(&self) -> Result<(), Error> {
        if std::thread::current().id() == self.shared.ui_thread {
            Ok(())
        } else {
            Err(Error::NotUiThread)
        }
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
        self.check_ui_thread()?;
        if self.shared.broken.load(Ordering::Acquire) {
            return Err(Error::Internal);
        }
        if events.len() < MIN_EVENT_BUFFER {
            return Err(Error::InvalidArgument);
        }
        let timeout_ms = if self.shared.embedded { 0 } else { timeout_ms };
        let deadline = u64::try_from(timeout_ms)
            .ok()
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        if !self.shared.started.swap(true, Ordering::AcqRel) {
            self.kernel()?.startup_events();
        }
        loop {
            let batches = self.take_pending(timeout_ms, deadline)?;
            let mut kernel = self.kernel()?;
            // stage 2: apply pending batches in arrival order (spec 10.1)
            for batch in &batches {
                kernel.apply(batch);
            }
            let has_events = kernel.has_events();
            let timed_out = deadline.is_some_and(|d| Instant::now() >= d);
            if has_events || timeout_ms == 0 || timed_out {
                let written = kernel.write_events(events).ok_or(Error::InvalidArgument)?;
                return Ok(FrameOutput {
                    events: written.count,
                    written: written.bytes,
                });
            }
        }
    }

    /// Takes the queued batches, waiting for new ones when nothing is pending and the caller
    /// asked to block.
    fn take_pending(
        &self,
        timeout_ms: i32,
        deadline: Option<Instant>,
    ) -> Result<Vec<Batch>, Error> {
        let mut pending = self.shared.pending.lock().map_err(|_| Error::Internal)?;
        if pending.shut_down {
            return Err(Error::ShutDown);
        }
        let has_events = self.kernel()?.has_events();
        if pending.batches.is_empty() && timeout_ms != 0 && !has_events {
            pending = match deadline {
                Some(d) => {
                    let wait = d.saturating_duration_since(Instant::now());
                    self.shared
                        .wake
                        .wait_timeout(pending, wait)
                        .map_err(|_| Error::Internal)?
                        .0
                }
                None => self
                    .shared
                    .wake
                    .wait(pending)
                    .map_err(|_| Error::Internal)?,
            };
        }
        Ok(pending.batches.drain(..).collect())
    }

    /// Shuts the context down (spec 02.2). Later submits return [`Error::ShutDown`].
    ///
    /// # Errors
    ///
    /// [`Error::NotUiThread`].
    pub fn shutdown(&self) -> Result<(), Error> {
        self.check_ui_thread()?;
        if let Ok(mut pending) = self.shared.pending.lock() {
            pending.shut_down = true;
            pending.batches.clear();
        }
        self.shared.wake.notify_all();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
