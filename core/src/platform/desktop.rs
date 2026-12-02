//! Desktop backend on winit (spec 16, 29.5 step 7): native windows driven by
//! `pump_app_events`, so `strata_frame` keeps control of the loop (spec 02.2).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::window::{
    Fullscreen, Theme, UserAttentionType, Window, WindowAttributes, WindowId, WindowLevel,
};

use super::{
    Backend, PlatformEvent, PlatformInfo, PlatformUnavailable, ThreadBound, Waker, WindowOp,
    WindowRequest, WindowSpec,
};
use crate::schema::enums::{platform, window_kind, window_state, window_theme};

/// winit allows one event loop per process; it is kept here between contexts so that a new
/// `strata_init` after `strata_shutdown` works (spec 02.2).
static EVENT_LOOP: Mutex<Option<ThreadBound<EventLoop<()>>>> = Mutex::new(None);

/// The slot holds no invariant a panic could break, so a poisoned lock is still usable; giving
/// up on it would lose the only event loop of the process.
fn event_loop_slot() -> std::sync::MutexGuard<'static, Option<ThreadBound<EventLoop<()>>>> {
    EVENT_LOOP.lock().unwrap_or_else(PoisonError::into_inner)
}

fn take_event_loop() -> Result<EventLoop<()>, PlatformUnavailable> {
    let mut slot = event_loop_slot();
    if let Some(bound) = slot.take() {
        // an event loop created on another thread cannot be used here
        return bound.into_inner().map_err(|bound| {
            *slot = Some(bound);
            PlatformUnavailable
        });
    }
    let mut builder = EventLoop::<()>::with_user_event();
    allow_any_thread(&mut builder);
    builder.build().map_err(|_| PlatformUnavailable)
}

/// The UI thread is whichever thread calls `strata_init` (spec 02.2), except on macOS.
fn allow_any_thread(builder: &mut winit::event_loop::EventLoopBuilder<()>) {
    #[cfg(target_os = "windows")]
    {
        use winit::platform::windows::EventLoopBuilderExtWindows;
        builder.with_any_thread(true);
    }
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
    {
        use winit::platform::x11::EventLoopBuilderExtX11;
        builder.with_any_thread(true);
    }
    #[cfg(any(target_vendor = "apple", target_os = "android"))]
    let _ = builder;
}

#[derive(Debug)]
struct Native {
    window: Window,
    applied: WindowSpec,
    state: u32,
}

#[derive(Debug, Default)]
struct State {
    windows: HashMap<u32, Native>,
    ids: HashMap<WindowId, u32>,
    queued: Vec<WindowOp>,
    events: Vec<PlatformEvent>,
}

/// Native windows on winit.
#[derive(Debug)]
pub(super) struct Desktop {
    event_loop: Option<EventLoop<()>>,
    proxy: Arc<Mutex<EventLoopProxy<()>>>,
    state: State,
}

impl Desktop {
    pub(super) fn new() -> Result<Self, PlatformUnavailable> {
        let event_loop = take_event_loop()?;
        let proxy = Arc::new(Mutex::new(event_loop.create_proxy()));
        Ok(Self {
            event_loop: Some(event_loop),
            proxy,
            state: State::default(),
        })
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // windows close before the event loop goes back for the next context
        self.state.windows.clear();
        self.state.ids.clear();
        self.state.queued.clear();
        if let Some(mut event_loop) = self.event_loop.take() {
            // some platforms (Windows) only remove a destroyed window once the loop runs again;
            // without this pump it would stay on screen as "not responding"
            let _ = event_loop.pump_app_events(Some(Duration::ZERO), &mut self.state);
            *event_loop_slot() = Some(ThreadBound::new(event_loop));
        }
    }
}

impl Backend for Desktop {
    fn info(&self) -> PlatformInfo {
        let wayland = self.event_loop.as_ref().is_some_and(is_wayland);
        let platform = if cfg!(target_os = "windows") {
            platform::WINDOWS
        } else if cfg!(target_os = "macos") {
            platform::MACOS
        } else if wayland {
            platform::LINUX_WAYLAND
        } else {
            platform::LINUX_X11
        };
        // feature bits: 0 multiple windows, 1 position (not Wayland), 26 full screen,
        // 27 always on top, 28 transparent windows
        let position = if wayland { 0 } else { 1 << 1 };
        PlatformInfo {
            platform,
            features: 1 | position | (1 << 26) | (1 << 27) | (1 << 28),
        }
    }

    fn waker(&self) -> Waker {
        let proxy = Arc::clone(&self.proxy);
        Arc::new(move || {
            if let Ok(p) = proxy.lock() {
                // a closed loop cannot be woken and has nothing left to do
                let _ = p.send_event(());
            }
        })
    }

    fn apply(&mut self, op: WindowOp) {
        self.state.queued.push(op);
    }

    fn pump(&mut self, timeout: Option<Duration>, out: &mut Vec<PlatformEvent>) {
        if let Some(event_loop) = self.event_loop.as_mut()
            && let PumpStatus::Exit(_) = event_loop.pump_app_events(timeout, &mut self.state)
        {
            // the OS ended the loop (for example at logout); report every window as closing
            for &id in self.state.windows.keys() {
                self.state.events.push(PlatformEvent::CloseRequested(id));
            }
        }
        out.append(&mut self.state.events);
    }
}

#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
fn is_wayland(event_loop: &EventLoop<()>) -> bool {
    use winit::platform::wayland::EventLoopExtWayland;
    event_loop.is_wayland()
}

#[cfg(not(all(unix, not(target_vendor = "apple"), not(target_os = "android"))))]
fn is_wayland(_: &EventLoop<()>) -> bool {
    false
}

fn finite2(v: [f32; 2]) -> Option<[f64; 2]> {
    (v[0].is_finite() && v[1].is_finite()).then(|| [f64::from(v[0]), f64::from(v[1])])
}

fn size(v: [f32; 2]) -> Option<LogicalSize<f64>> {
    finite2(v).map(|[w, h]| LogicalSize::new(w.max(1.0), h.max(1.0)))
}

fn limit(v: [f32; 2], none_when: f32) -> Option<LogicalSize<f64>> {
    if v.iter().all(|x| x.to_bits() == none_when.to_bits()) {
        None
    } else {
        size(v.map(|x| if x.is_finite() { x } else { 1.0e6 }))
    }
}

fn theme(value: u32) -> Option<Theme> {
    match value {
        window_theme::LIGHT => Some(Theme::Light),
        window_theme::DARK => Some(Theme::Dark),
        _ => None,
    }
}

fn level(on_top: bool) -> WindowLevel {
    if on_top {
        WindowLevel::AlwaysOnTop
    } else {
        WindowLevel::Normal
    }
}

fn attributes(spec: &WindowSpec) -> WindowAttributes {
    let mut attrs = Window::default_attributes()
        .with_title(spec.title.clone())
        .with_resizable(spec.resizable)
        .with_min_inner_size(limit(spec.min_size, 0.0).unwrap_or(LogicalSize::new(1.0, 1.0)))
        .with_window_level(level(spec.always_on_top))
        .with_theme(theme(spec.theme))
        .with_transparent(spec.transparent)
        .with_decorations(spec.kind != window_kind::SPLASH)
        // spec 16.1: shown only after the platform state is applied
        .with_visible(false);
    if let Some(s) = size(spec.size) {
        attrs = attrs.with_inner_size(s);
    }
    if let Some(s) = limit(spec.max_size, f32::INFINITY) {
        attrs = attrs.with_max_inner_size(s);
    }
    if let Some([x, y]) = finite2(spec.position) {
        attrs = attrs.with_position(LogicalPosition::new(x, y));
    }
    #[cfg(target_os = "windows")]
    {
        use winit::platform::windows::WindowAttributesExtWindows;
        // spec 16.6: utility and splash windows have no taskbar entry
        attrs = attrs.with_skip_taskbar(matches!(
            spec.kind,
            window_kind::UTILITY | window_kind::SPLASH
        ));
    }
    attrs
}

fn apply_state(window: &Window, state: u32) {
    match state {
        window_state::MINIMIZED => window.set_minimized(true),
        window_state::MAXIMIZED => window.set_maximized(true),
        window_state::FULLSCREEN => window.set_fullscreen(Some(Fullscreen::Borderless(None))),
        _ => {
            window.set_fullscreen(None);
            window.set_maximized(false);
            window.set_minimized(false);
        }
    }
}

fn logical_size(window: &Window) -> ([f32; 2], f32) {
    let scale = window.scale_factor();
    let s = window.inner_size().to_logical::<f64>(scale);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "logical px fit f32 (spec 04.1 lengths are f32)"
    )]
    ([s.width as f32, s.height as f32], scale as f32)
}

fn current_state(window: &Window) -> u32 {
    if window.fullscreen().is_some() {
        window_state::FULLSCREEN
    } else if window.is_minimized() == Some(true) {
        window_state::MINIMIZED
    } else if window.is_maximized() {
        window_state::MAXIMIZED
    } else {
        window_state::NORMAL
    }
}

impl State {
    fn sync(&mut self, el: &ActiveEventLoop, id: u32, spec: WindowSpec) {
        let Some(native) = self.windows.get_mut(&id) else {
            let Ok(window) = el.create_window(attributes(&spec)) else {
                return;
            };
            apply_state(&window, spec.state);
            window.set_visible(spec.visible);
            let (size, scale) = logical_size(&window);
            self.events.push(PlatformEvent::Resized(id, size, scale));
            self.ids.insert(window.id(), id);
            let state = current_state(&window);
            if state != window_state::NORMAL {
                self.events.push(PlatformEvent::StateChanged(id, state));
            }
            self.windows.insert(
                id,
                Native {
                    window,
                    applied: spec,
                    state,
                },
            );
            return;
        };
        let (w, old) = (&native.window, &native.applied);
        if old.title != spec.title {
            w.set_title(&spec.title);
        }
        if !super::same(old.size, spec.size)
            && let Some(s) = size(spec.size)
        {
            let _ = w.request_inner_size(s);
        }
        if !super::same(old.min_size, spec.min_size) {
            w.set_min_inner_size(limit(spec.min_size, 0.0));
        }
        if !super::same(old.max_size, spec.max_size) {
            w.set_max_inner_size(limit(spec.max_size, f32::INFINITY));
        }
        if !super::same(old.position, spec.position)
            && let Some([x, y]) = finite2(spec.position)
        {
            w.set_outer_position(LogicalPosition::new(x, y));
        }
        if old.resizable != spec.resizable {
            w.set_resizable(spec.resizable);
        }
        if old.always_on_top != spec.always_on_top {
            w.set_window_level(level(spec.always_on_top));
        }
        if old.theme != spec.theme {
            w.set_theme(theme(spec.theme));
        }
        let state_changed = old.state != spec.state;
        if state_changed {
            apply_state(w, spec.state);
        }
        if old.visible != spec.visible {
            w.set_visible(spec.visible);
        }
        native.applied = spec;
        if state_changed {
            self.track_state(id);
        }
    }

    fn request(&mut self, el: &ActiveEventLoop, id: u32, request: WindowRequest) {
        let Some(native) = self.windows.get(&id) else {
            return;
        };
        let w = &native.window;
        match request {
            WindowRequest::Focus => w.focus_window(),
            WindowRequest::Minimize => w.set_minimized(true),
            WindowRequest::Maximize => w.set_maximized(true),
            WindowRequest::Restore => apply_state(w, window_state::NORMAL),
            WindowRequest::EnterFullscreen => w.set_fullscreen(Some(Fullscreen::Borderless(None))),
            WindowRequest::ExitFullscreen => w.set_fullscreen(None),
            WindowRequest::RequestAttention => {
                w.request_user_attention(Some(UserAttentionType::Informational));
            }
            WindowRequest::BeginMove => drop(w.drag_window()),
            WindowRequest::Center => {
                // a window that was just created may not know its monitor yet
                if let Some(monitor) = w.current_monitor().or_else(|| el.primary_monitor()) {
                    let (m, s, o) = (monitor.position(), monitor.size(), w.outer_size());
                    let half = |screen: u32, window: u32| {
                        i32::try_from(screen.saturating_sub(window) / 2).unwrap_or(0)
                    };
                    w.set_outer_position(PhysicalPosition::new(
                        m.x + half(s.width, o.width),
                        m.y + half(s.height, o.height),
                    ));
                }
            }
        }
        self.track_state(id);
    }

    fn track_state(&mut self, id: u32) {
        if let Some(native) = self.windows.get_mut(&id) {
            let state = current_state(&native.window);
            if state != native.state {
                native.state = state;
                native.applied.state = state;
                self.events.push(PlatformEvent::StateChanged(id, state));
            }
        }
    }

    fn run_queued(&mut self, el: &ActiveEventLoop) {
        for op in std::mem::take(&mut self.queued) {
            match op {
                WindowOp::Sync(id, spec) => self.sync(el, id, spec),
                WindowOp::Request(id, request) => self.request(el, id, request),
                WindowOp::Close(id) => {
                    if let Some(native) = self.windows.remove(&id) {
                        self.ids.remove(&native.window.id());
                    }
                }
            }
        }
    }
}

impl ApplicationHandler for State {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        el.set_control_flow(ControlFlow::Wait);
    }

    fn new_events(&mut self, el: &ActiveEventLoop, _cause: winit::event::StartCause) {
        self.run_queued(el);
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, (): ()) {}

    fn window_event(&mut self, _el: &ActiveEventLoop, window_id: WindowId, event: WindowEvent) {
        let Some(&id) = self.ids.get(&window_id) else {
            return;
        };
        let Some(native) = self.windows.get_mut(&id) else {
            return;
        };
        // what the user changed counts as applied, so that the app can set the old value again
        match event {
            WindowEvent::CloseRequested => self.events.push(PlatformEvent::CloseRequested(id)),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                let (size, scale) = logical_size(&native.window);
                native.applied.size = size;
                self.events.push(PlatformEvent::Resized(id, size, scale));
                self.track_state(id);
            }
            WindowEvent::Moved(p) => {
                let l = p.to_logical::<f64>(native.window.scale_factor());
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "desktop coordinates fit f32"
                )]
                let pos = [l.x as f32, l.y as f32];
                native.applied.position = pos;
                self.events.push(PlatformEvent::Moved(id, pos));
            }
            WindowEvent::Focused(active) => {
                self.events.push(PlatformEvent::FocusChanged(id, active));
            }
            WindowEvent::Occluded(occluded) => self
                .events
                .push(PlatformEvent::OcclusionChanged(id, !occluded)),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.run_queued(el);
    }
}
