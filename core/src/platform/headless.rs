//! Headless backend (spec 02.1 `STRATA_INIT_HEADLESS`, spec 27.1): windows are plain data and
//! report deterministic events, so window behavior is testable without a display.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::{Backend, PlatformEvent, PlatformInfo, Waker, WindowOp, WindowRequest, WindowSpec};
use crate::schema::enums::{platform, window_state};

#[derive(Debug, Default)]
struct Signal {
    woken: Mutex<bool>,
    wake: Condvar,
}

/// Headless windows.
#[derive(Debug)]
pub(super) struct Headless {
    windows: HashMap<u32, (WindowSpec, u32)>,
    queued: Vec<WindowOp>,
    signal: Arc<Signal>,
}

impl Headless {
    pub(super) fn new() -> Self {
        Self {
            windows: HashMap::new(),
            queued: Vec::new(),
            signal: Arc::default(),
        }
    }

    fn run(&mut self, op: WindowOp, out: &mut Vec<PlatformEvent>) {
        match op {
            WindowOp::Sync(id, spec) => {
                let size_changed = self
                    .windows
                    .get(&id)
                    .is_none_or(|(old, _)| !super::same(old.size, spec.size));
                if size_changed {
                    // headless windows have scale 1 and exactly the requested size
                    out.push(PlatformEvent::Resized(id, spec.size, 1.0));
                }
                // a changed window_state property is applied like the matching action
                let (old_state, wanted) = match self.windows.get(&id) {
                    Some((old, s)) if old.state == spec.state => (*s, *s),
                    Some((_, s)) => (*s, spec.state),
                    None => (window_state::NORMAL, spec.state),
                };
                if wanted != old_state {
                    out.push(PlatformEvent::StateChanged(id, wanted));
                }
                self.windows.insert(id, (spec, wanted));
            }
            WindowOp::Close(id) => {
                self.windows.remove(&id);
            }
            WindowOp::Request(id, request) => {
                let Some((spec, state)) = self.windows.get_mut(&id) else {
                    return;
                };
                let new_state = match request {
                    WindowRequest::Minimize => window_state::MINIMIZED,
                    WindowRequest::Maximize => window_state::MAXIMIZED,
                    WindowRequest::EnterFullscreen => window_state::FULLSCREEN,
                    WindowRequest::Restore | WindowRequest::ExitFullscreen => window_state::NORMAL,
                    WindowRequest::Focus => {
                        out.push(PlatformEvent::FocusChanged(id, true));
                        return;
                    }
                    WindowRequest::Center
                    | WindowRequest::RequestAttention
                    | WindowRequest::BeginMove => return,
                };
                if *state != new_state {
                    *state = new_state;
                    // like the desktop: the platform's state counts as applied
                    spec.state = new_state;
                    out.push(PlatformEvent::StateChanged(id, new_state));
                }
            }
        }
    }
}

impl Backend for Headless {
    fn info(&self) -> PlatformInfo {
        // feature bits 0 multiple windows, 26 full screen
        PlatformInfo {
            platform: platform::HEADLESS,
            features: 1 | (1 << 26),
        }
    }

    fn waker(&self) -> Waker {
        let signal = Arc::clone(&self.signal);
        Arc::new(move || {
            if let Ok(mut woken) = signal.woken.lock() {
                *woken = true;
            }
            signal.wake.notify_all();
        })
    }

    fn apply(&mut self, op: WindowOp) {
        self.queued.push(op);
    }

    fn pump(&mut self, timeout: Option<Duration>, out: &mut Vec<PlatformEvent>) {
        for op in std::mem::take(&mut self.queued) {
            self.run(op, out);
        }
        if !out.is_empty() || timeout == Some(Duration::ZERO) {
            return;
        }
        let deadline = timeout.map(|t| Instant::now() + t);
        let Ok(mut woken) = self.signal.woken.lock() else {
            return;
        };
        while !*woken {
            let result = match deadline {
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    self.signal
                        .wake
                        .wait_timeout(woken, left)
                        .map(|(guard, _)| guard)
                        .map_err(|_| ())
                }
                None => self.signal.wake.wait(woken).map_err(|_| ()),
            };
            match result {
                Ok(guard) => woken = guard,
                Err(()) => return,
            }
        }
        *woken = false;
    }
}
