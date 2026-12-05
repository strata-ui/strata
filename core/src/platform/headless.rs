//! Headless backend (spec 02.1 `STRATA_INIT_HEADLESS`, spec 27.1): windows are plain data and
//! report deterministic events, so window behavior is testable without a display.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::{
    Backend, PlatformEvent, PlatformInfo, Waker, WindowOp, WindowRequest, WindowSpec, field,
};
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
    /// Reports the operating system instead of `headless` (embedded mode).
    embedded: bool,
    /// The host surfaces embedded windows draw on (spec 19.4).
    #[cfg(not(target_family = "wasm"))]
    hosts: HashMap<u32, super::host_surface::HostSurface>,
    /// Actions of assistive technology on host surfaces, until the next pump (spec 18.3).
    #[cfg(not(target_family = "wasm"))]
    a11y_queue: super::a11y_bridge::Requests,
    /// Results of service dialogs (spec 17.5).
    services: super::services::Results,
    /// The display was reported (headless only; an embedded app has the host's displays).
    monitors_sent: bool,
}

impl Headless {
    pub(super) fn new() -> Self {
        Self {
            windows: HashMap::new(),
            queued: Vec::new(),
            signal: Arc::default(),
            embedded: false,
            #[cfg(not(target_family = "wasm"))]
            hosts: HashMap::new(),
            #[cfg(not(target_family = "wasm"))]
            a11y_queue: super::a11y_bridge::Requests::default(),
            services: super::services::Results::default(),
            monitors_sent: false,
        }
    }

    pub(super) fn embedded() -> Self {
        let mut backend = Self::new();
        backend.embedded = true;
        backend
    }

    fn run(&mut self, op: WindowOp, out: &mut Vec<PlatformEvent>) {
        match op {
            WindowOp::Sync(id, spec, fields) => {
                let (fields, old_state) = match self.windows.get(&id) {
                    Some((_, state)) => (fields, *state),
                    None => (field::ALL, window_state::NORMAL),
                };
                // a changed window_state property is applied like the matching action; the
                // state comes first, as on the desktop, so a size belongs to the new state
                let state = if fields & field::STATE != 0 {
                    spec.state
                } else {
                    old_state
                };
                if state != old_state {
                    out.push(PlatformEvent::StateChanged(id, state));
                }
                if fields & field::SIZE != 0 {
                    // headless windows have scale 1 and exactly the requested size
                    out.push(PlatformEvent::Resized(id, spec.size, 1.0));
                }
                // and exactly the requested position
                if fields & field::POSITION != 0 && spec.position.iter().all(|p| p.is_finite()) {
                    out.push(PlatformEvent::Moved(id, spec.position));
                }
                self.windows.insert(id, (spec, state));
            }
            // assistive technology only on host surfaces; headless windows have no display
            #[cfg(not(target_family = "wasm"))]
            WindowOp::Semantics(id, tree) => {
                if let Some(host) = self.hosts.get_mut(&id) {
                    host.semantics(&tree);
                }
            }
            #[cfg(target_family = "wasm")]
            WindowOp::Semantics(..) => {}
            #[cfg(not(target_family = "wasm"))]
            WindowOp::Attach(id, kind, h0, h1) => {
                if self.embedded {
                    let sink = super::host_surface::A11ySink {
                        window: id,
                        queue: Arc::clone(&self.a11y_queue),
                        waker: self.waker(),
                    };
                    match super::host_surface::HostSurface::attach(kind, h0, h1, sink) {
                        Some(host) => {
                            self.hosts.insert(id, host);
                        }
                        None => {
                            self.hosts.remove(&id);
                        }
                    }
                }
            }
            #[cfg(not(target_family = "wasm"))]
            WindowOp::Detach(id) => {
                self.hosts.remove(&id);
            }
            #[cfg(target_family = "wasm")]
            WindowOp::Attach(..) | WindowOp::Detach(_) => {}
            // spec 17.5: an embedded app has the host's desktop; headless has no display, so
            // its dialogs answer `unsupported`
            #[cfg(not(target_family = "wasm"))]
            WindowOp::Service(op) if self.embedded => {
                let waker = self.waker();
                super::services::run(op, None, &self.services, move || waker());
            }
            WindowOp::Service(op) => super::services::unsupported(&op, &self.services),
            WindowOp::Close(id) => {
                self.windows.remove(&id);
                #[cfg(not(target_family = "wasm"))]
                self.hosts.remove(&id);
            }
            WindowOp::Request(id, request) => {
                let Some((_, state)) = self.windows.get_mut(&id) else {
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
                    | WindowRequest::BeginMove
                    | WindowRequest::BeginResize(_)
                    | WindowRequest::ShowMenu(_)
                    | WindowRequest::ImeAllowed(_)
                    | WindowRequest::ImeArea(_)
                    | WindowRequest::ImePassword(_)
                    | WindowRequest::SetCursor(_) => return,
                };
                if *state != new_state {
                    *state = new_state;
                    out.push(PlatformEvent::StateChanged(id, new_state));
                }
            }
        }
    }
}

/// An embedded app's tray icons go with its context (spec 17.5); its toasts stay, but nobody
/// listens to them any more.
impl Drop for Headless {
    fn drop(&mut self) {
        if self.embedded {
            super::shell::clear();
            #[cfg(target_os = "windows")]
            super::notifications::clear();
        }
    }
}

/// The operating system the host runs on, for embedded mode.
fn host_platform() -> u32 {
    if cfg!(target_os = "windows") {
        platform::WINDOWS
    } else if cfg!(target_os = "macos") {
        platform::MACOS
    } else if cfg!(target_os = "ios") {
        platform::IOS
    } else if cfg!(target_os = "android") {
        platform::ANDROID
    } else if cfg!(target_family = "wasm") {
        platform::WEB_CANVAS
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        // the host's toolkit prefers Wayland when a compositor is running
        platform::LINUX_WAYLAND
    } else {
        platform::LINUX_X11
    }
}

impl Backend for Headless {
    fn info(&self) -> PlatformInfo {
        if self.embedded {
            // no window of its own can appear yet, so no window features
            return PlatformInfo {
                platform: host_platform(),
                features: 0,
                monitors: false,
            };
        }
        // feature bits 0 multiple windows, 26 full screen
        PlatformInfo {
            platform: platform::HEADLESS,
            features: 1 | (1 << 26),
            monitors: true,
        }
    }

    /// An embedded window's frame goes to its host surface (spec 19.4).
    #[cfg(not(target_family = "wasm"))]
    fn present(&mut self, window: u32, frame: crate::render::Frame) {
        if let Some(host) = self.hosts.get_mut(&window) {
            host.present(&frame);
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
        if !self.embedded && !self.monitors_sent {
            self.monitors_sent = true;
            out.push(PlatformEvent::Monitors(super::monitors::headless()));
        }
        for op in std::mem::take(&mut self.queued) {
            self.run(op, out);
        }
        self.services.drain_into(out);
        // spec 18.3: what assistive technology asked for on host surfaces
        #[cfg(not(target_family = "wasm"))]
        out.extend(
            std::mem::take(
                &mut *self
                    .a11y_queue
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
            .into_iter()
            .map(|(window, node, req)| PlatformEvent::A11yAction(window, node, req)),
        );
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
