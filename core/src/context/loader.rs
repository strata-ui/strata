//! Loading resources off the frame (spec 05.6 step 2): reads files and decodes data on a
//! background thread and wakes `strata_frame` when a result is ready.
//!
//! Headless contexts decode right away in the frame that applied the `RESOURCE_CREATE`, so
//! tests see `RESOURCE_READY` at a fixed point (spec 27.1).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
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
}

struct Worker {
    jobs: Sender<LoadJob>,
    done: Arc<Mutex<VecDeque<LoadResult>>>,
}

impl std::fmt::Debug for Loader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loader")
            .field("threaded", &self.worker.is_some())
            .finish_non_exhaustive()
    }
}

/// Reads the data of a resource. Native contexts support files and `file:` URLs; the core
/// opens no network connection (rule N7).
fn read(root: Option<&Path>, source: &Source) -> Result<Arc<[u8]>, LoadError> {
    let path = match source {
        Source::Bytes(bytes) => return Ok(Arc::clone(bytes)),
        Source::Path(p) => PathBuf::from(p),
        Source::Url(url) => match url.strip_prefix("file://") {
            // file:///C:/x on Windows, file:///x elsewhere
            Some(rest) if cfg!(windows) => PathBuf::from(rest.trim_start_matches('/')),
            Some(rest) => PathBuf::from(rest),
            None => {
                return Err(LoadError::Unsupported(format!(
                    "only file: URLs are supported natively, not {url}"
                )));
            }
        },
    };
    let path = match root {
        Some(root) if path.is_relative() => root.join(path),
        _ => path,
    };
    let fail = |e: std::io::Error| LoadError::Decode(format!("{}: {e}", path.display()));
    let len = std::fs::metadata(&path).map_err(fail)?.len();
    if len > MAX_ENCODED as u64 {
        return Err(LoadError::Limit);
    }
    std::fs::read(&path).map(Arc::from).map_err(fail)
}

fn run(root: Option<&Path>, job: &LoadJob) -> LoadResult {
    // a decoder that panics must not take the context down (rule N6)
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        read(root, &job.source).and_then(|bytes| resource::decode(job.kind, &bytes))
    }))
    .unwrap_or_else(|_| Err(LoadError::Decode("the decoder failed".into())));
    LoadResult {
        id: job.id,
        generation: job.generation,
        result,
    }
}

impl Loader {
    /// A loader; `threaded` decodes on a background thread.
    pub(super) fn new(root: Option<PathBuf>, threaded: bool, waker: Waker) -> Self {
        let worker = threaded
            .then(|| Worker::spawn(waker.clone(), root.clone()))
            .flatten();
        Self {
            root,
            worker,
            waker,
        }
    }

    /// Starts jobs; with a worker the results arrive later through [`Loader::finished`].
    pub(super) fn start(&self, jobs: Vec<LoadJob>, now: &mut Vec<LoadResult>) {
        for job in jobs {
            match &self.worker {
                Some(w) => {
                    // a worker that is gone (it panicked) leaves the job to this thread
                    if let Err(mpsc::SendError(job)) = w.jobs.send(job) {
                        now.push(run(self.root.as_deref(), &job));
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
        self.worker.as_ref().map_or_else(Vec::new, |w| {
            w.done
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .drain(..)
                .collect()
        })
    }
}

impl Worker {
    fn spawn(waker: Waker, root: Option<PathBuf>) -> Option<Self> {
        let (jobs, rx) = mpsc::channel::<LoadJob>();
        let done = Arc::new(Mutex::new(VecDeque::new()));
        let out = Arc::clone(&done);
        std::thread::Builder::new()
            .name("strata-loader".into())
            .spawn(move || {
                // ends when the loader and with it the sender is dropped
                for job in rx {
                    let result = run(root.as_deref(), &job);
                    out.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push_back(result);
                    waker();
                }
            })
            .ok()?;
        Some(Self { jobs, done })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::schema::enums::resource_kind;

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
                },
                LoadJob {
                    id: 2,
                    generation: 2,
                    kind: resource_kind::IMAGE,
                    source: Source::Url("https://example.invalid/x.png".into()),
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
