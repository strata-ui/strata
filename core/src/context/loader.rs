//! Loading resources off the frame (spec 05.6 step 2): reads files and decodes data on a
//! background thread and wakes `strata_frame` when a result is ready.
//!
//! Headless contexts decode right away in the frame that applied the `RESOURCE_CREATE`, so
//! tests see `RESOURCE_READY` at a fixed point (spec 27.1).

use std::collections::VecDeque;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use super::kernel::resources::{LoadJob, LoadResult, Source};
use crate::platform::Waker;
use crate::resource::{self, LoadError, MAX_ENCODED};

/// Reads and decodes resources.
pub(super) struct Loader {
    root: Option<PathBuf>,
    /// `None` = decode in the calling thread (headless).
    worker: Option<Worker>,
    waker: Waker,
    /// Jobs sent to the worker whose results were not taken yet.
    in_flight: std::sync::atomic::AtomicUsize,
}

struct Worker {
    /// `None` once the loader is dropped, which ends the thread.
    jobs: Option<Sender<LoadJob>>,
    done: Arc<Mutex<VecDeque<LoadResult>>>,
    /// Set when the context goes: queued jobs are skipped.
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.jobs = None;
        // at most the job that is running is finished; the waker is not called after this
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl std::fmt::Debug for Loader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loader")
            .field("threaded", &self.worker.is_some())
            .finish_non_exhaustive()
    }
}

/// Percent-decoding of a `file:` URL path (RFC 3986).
fn percent_decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            out.push(u8::try_from(hi * 16 + lo).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// The local path of a `file:` URL; `None` for other schemes and remote hosts.
fn file_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    // only an empty host or localhost is local: file://server/x would be network access
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let path = percent_decode(path)?;
    // file:///C:/x on Windows
    Some(PathBuf::from(if cfg!(windows) {
        path.trim_start_matches('/')
    } else {
        &path
    }))
}

/// The local file a path or URL source names, relative to `root` unless absolute; network
/// paths are refused (rule N7).
///
/// # Errors
///
/// `Unsupported` for URLs other than `file:`, network paths and data sources.
pub(super) fn file_of(root: Option<&Path>, source: &Source) -> Result<PathBuf, LoadError> {
    let path = match source {
        Source::Bytes(_) => return Err(LoadError::Unsupported("data has no file".into())),
        Source::Path(p) => PathBuf::from(p),
        Source::Url(url) => file_url(url).ok_or_else(|| {
            LoadError::Unsupported(format!("only local file: URLs are supported, not {url}"))
        })?,
    };
    let path = match root {
        Some(root) if path.is_relative() => root.join(path),
        _ => path,
    };
    let text = path.to_string_lossy();
    if text.starts_with("\\\\") || text.starts_with("//") {
        return Err(LoadError::Unsupported(format!(
            "{text}: network paths are not loaded (rule N7)"
        )));
    }
    Ok(path)
}

/// Reads the data of a resource. Native contexts support files and `file:` URLs; the core
/// opens no network connection (rule N7), so UNC paths and remote hosts are refused.
fn read(root: Option<&Path>, source: &Source) -> Result<Arc<[u8]>, LoadError> {
    let path = match source {
        Source::Bytes(bytes) => return Ok(Arc::clone(bytes)),
        _ => file_of(root, source)?,
    };
    let fail = |e: std::io::Error| LoadError::Decode(format!("{}: {e}", path.display()));
    let file = std::fs::File::open(&path).map_err(fail)?;
    // devices and pipes (/dev/zero, CON) never end; only regular files are read
    if !file.metadata().map_err(fail)?.is_file() {
        return Err(LoadError::Decode(format!(
            "{}: not a regular file",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    file.take(MAX_ENCODED as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(fail)?;
    if bytes.len() > MAX_ENCODED {
        return Err(LoadError::Limit);
    }
    Ok(Arc::from(bytes))
}

fn run(root: Option<&Path>, job: &LoadJob) -> LoadResult {
    // spec 21.5: the core provides the native components as template resources itself
    if job.kind == crate::schema::enums::resource_kind::TEMPLATE
        && let Source::Path(path) = &job.source
        && resource::template::is_native_path(path)
    {
        return LoadResult {
            id: job.id,
            generation: job.generation,
            result: Ok(resource::Loaded::Template(Arc::new(
                resource::template::data_grid(),
            ))),
            // recorded as unreadable, so a replay keeps the path and resolves it again
            read: job.keep_bytes.then(|| (path.clone(), None)),
        };
    }
    let bytes = read(root, &job.source);
    // what a recording needs to replay without the file (spec 27.5)
    let read_back = match &job.source {
        Source::Path(p) | Source::Url(p) if job.keep_bytes => {
            Some((p.clone(), bytes.as_ref().ok().map(Arc::clone)))
        }
        _ => None,
    };
    // a decoder that panics must not take the context down (rule N6)
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        bytes.and_then(|bytes| resource::decode(job.kind, &bytes))
    }))
    .unwrap_or_else(|_| Err(LoadError::Decode("the decoder failed".into())));
    LoadResult {
        id: job.id,
        generation: job.generation,
        result,
        read: read_back,
    }
}

impl Loader {
    /// The modification time of the file `source` names (hot reload, spec 27.4); `None`
    /// for data, the core's own resources and files that cannot be read.
    pub(super) fn modified(&self, source: &Source) -> Option<std::time::SystemTime> {
        if let Source::Path(p) = source
            && resource::template::is_native_path(p)
        {
            return None;
        }
        let path = file_of(self.root.as_deref(), source).ok()?;
        std::fs::metadata(path).ok()?.modified().ok()
    }

    /// A loader; `threaded` decodes on a background thread.
    pub(super) fn new(root: Option<PathBuf>, threaded: bool, waker: Waker) -> Self {
        let worker = threaded
            .then(|| Worker::spawn(waker.clone(), root.clone()))
            .flatten();
        Self {
            root,
            worker,
            waker,
            in_flight: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Starts jobs; with a worker the results arrive later through [`Loader::finished`].
    pub(super) fn start(&self, jobs: Vec<LoadJob>, now: &mut Vec<LoadResult>) {
        for job in jobs {
            match &self.worker {
                Some(w) => {
                    // a worker that is gone (it panicked) leaves the job to this thread
                    let sent = match &w.jobs {
                        Some(tx) => tx.send(job).map_err(|mpsc::SendError(job)| job),
                        None => Err(job),
                    };
                    match sent {
                        Ok(()) => drop(self.in_flight.fetch_add(1, Ordering::AcqRel)),
                        Err(job) => now.push(run(self.root.as_deref(), &job)),
                    }
                }
                None => now.push(run(self.root.as_deref(), &job)),
            }
        }
        if !now.is_empty() {
            (self.waker)();
        }
    }

    /// Results of the worker since the last call.
    pub(super) fn finished(&self) -> Vec<LoadResult> {
        let done: Vec<LoadResult> = self.worker.as_ref().map_or_else(Vec::new, |w| {
            w.done
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .drain(..)
                .collect()
        });
        // the only thread that takes results: no other change can come in between
        let left = self
            .in_flight
            .load(Ordering::Acquire)
            .saturating_sub(done.len());
        self.in_flight.store(left, Ordering::Release);
        done
    }

    /// Whether loads are still running (spec 19.1 step 4: an embedded host must call again).
    pub(super) fn busy(&self) -> bool {
        self.in_flight.load(Ordering::Acquire) > 0
    }
}

impl Worker {
    fn spawn(waker: Waker, root: Option<PathBuf>) -> Option<Self> {
        let (jobs, rx) = mpsc::channel::<LoadJob>();
        let done = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (out, halt) = (Arc::clone(&done), Arc::clone(&stop));
        let thread = std::thread::Builder::new()
            .name("strata-loader".into())
            .spawn(move || {
                // ends when the loader and with it the sender is dropped
                for job in rx {
                    if halt.load(Ordering::Acquire) {
                        break;
                    }
                    let result = run(root.as_deref(), &job);
                    out.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_back(result);
                    if !halt.load(Ordering::Acquire) {
                        waker();
                    }
                }
            })
            .ok()?;
        Some(Self {
            jobs: Some(jobs),
            done,
            stop,
            thread: Some(thread),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::schema::enums::resource_kind;

    #[test]
    fn file_urls_are_local_only() {
        assert!(
            file_url("file:///tmp/a%20b.png")
                .unwrap()
                .to_string_lossy()
                .ends_with("a b.png")
        );
        assert!(file_url("file://localhost/tmp/x.png").is_some());
        assert!(
            file_url("file://server/share/x.png").is_none(),
            "remote host"
        );
        assert!(file_url("https://example.invalid/x.png").is_none());
        assert!(file_url("file:///bad%zz").is_none());
        let unc = read(None, &Source::Path("//server/share/x.png".into()));
        assert!(matches!(unc, Err(LoadError::Unsupported(_))), "{unc:?}");
    }

    #[test]
    fn the_worker_reads_files_relative_to_the_root() {
        let dir = std::env::temp_dir().join(format!("strata-loader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("one.png"), resource::tests_png()).unwrap();
        let loader = Loader::new(Some(dir.clone()), true, Arc::new(|| {}));
        let mut now = Vec::new();
        loader.start(
            vec![
                LoadJob {
                    id: 1,
                    generation: 1,
                    kind: resource_kind::IMAGE,
                    source: Source::Path("one.png".into()),
                    keep_bytes: false,
                    reload: false,
                },
                LoadJob {
                    id: 2,
                    generation: 2,
                    kind: resource_kind::IMAGE,
                    source: Source::Url("https://example.invalid/x.png".into()),
                    keep_bytes: false,
                    reload: false,
                },
            ],
            &mut now,
        );
        assert!(now.is_empty(), "a worker loads off the calling thread");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut done = Vec::new();
        while done.len() < 2 && Instant::now() < deadline {
            done.extend(loader.finished());
            std::thread::yield_now();
        }
        let _ = std::fs::remove_dir_all(&dir);
        done.sort_by_key(|r| r.id);
        assert!(done[0].result.is_ok(), "{:?}", done[0].result);
        // rule N7: no network access
        assert!(matches!(done[1].result, Err(LoadError::Unsupported(_))));
    }
}
