//! Desktop backend on winit (spec 16, 29.5 step 7): native windows driven by
//! `pump_app_events`, so `strata_frame` keeps control of the loop (spec 02.2).

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, Position};
use winit::event::{Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::window::{
    CursorIcon, Fullscreen, ResizeDirection, Theme, UserAttentionType, Window, WindowAttributes,
    WindowId, WindowLevel,
};

use super::a11y_bridge;
use super::{
    Backend, ImeReport, KeyReport, PlatformEvent, PlatformInfo, PlatformUnavailable, PointerReport,
    ResizeEdge, ThreadBound, Waker, WindowOp, WindowRequest, WindowSpec, field,
};
use crate::render::Frame;
use crate::schema::enums::{
    cursor, host_pointer_kind, modifiers, mouse_button, platform, pointer_type, titlebar,
    window_kind, window_state, window_theme,
};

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
    window: Rc<Window>,
    /// Last reported `WindowState`.
    state: u32,
    /// The display last reported for it ([`PlatformEvent::DisplayChanged`]), 0 = unknown.
    display: u32,
    /// Where frames are shown; `None` when softbuffer could not attach (then the window
    /// stays empty, as before rendering existed).
    surface: Option<Surface>,
    /// The last frame, shown again when the OS asks for a redraw.
    frame: Option<Frame>,
    /// The AccessKit adapter (spec 18.4) and the window's latest tree.
    a11y: Option<a11y_bridge::Adapter>,
    a11y_latest: a11y_bridge::Latest,
}

type Surface = softbuffer::Surface<Rc<Window>, Rc<Window>>;

impl Native {
    fn new(window: Window, state: u32) -> Self {
        let window = Rc::new(window);
        let surface = softbuffer::Context::new(Rc::clone(&window))
            .and_then(|ctx| softbuffer::Surface::new(&ctx, Rc::clone(&window)))
            .ok();
        Self {
            window,
            state,
            display: 0,
            surface,
            frame: None,
            a11y: None,
            a11y_latest: a11y_bridge::Latest::default(),
        }
    }

    /// Copies the frame into the window: premultiplied sRGB is already the color over black.
    fn show(&mut self) {
        let (Some(surface), Some(frame)) = (self.surface.as_mut(), self.frame.as_ref()) else {
            return;
        };
        let (Some(w), Some(h)) = (
            NonZeroU32::new(u32::from(frame.width)),
            NonZeroU32::new(u32::from(frame.height)),
        ) else {
            return;
        };
        if surface.resize(w, h).is_err() {
            return;
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };
        for (dst, px) in buffer.iter_mut().zip(frame.premultiplied().chunks_exact(4)) {
            *dst = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
        }
        let _ = buffer.present();
    }
}

#[derive(Debug, Default)]
struct State {
    windows: HashMap<u32, Native>,
    ids: HashMap<WindowId, u32>,
    queued: Vec<WindowOp>,
    events: Vec<PlatformEvent>,
    /// Last cursor position per window, logical px.
    cursor: HashMap<u32, [f32; 2]>,
    /// Current keyboard modifiers as `Modifiers` flags.
    modifiers: u32,
    /// Actions of assistive technology until the next pump.
    a11y_queue: a11y_bridge::Requests,
    /// Wakes the loop when assistive technology asks for something.
    proxy: Option<Arc<Mutex<EventLoopProxy<()>>>>,
    /// Results of dialogs running on their own threads (spec 17.5).
    services: super::services::Results,
    /// The displays reported last, and when they were looked at.
    monitors: Option<(Vec<super::monitors::Monitor>, std::time::Instant)>,
    /// The handles of those displays with their IDs, to name the display of a window.
    monitor_ids: Vec<(winit::monitor::MonitorHandle, u32)>,
    /// The badge (count and text), for windows opened later and buttons made again.
    badge: Option<(u32, String)>,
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
        let mut desktop = Self {
            event_loop: Some(event_loop),
            proxy,
            state: State::default(),
        };
        desktop.state.proxy = Some(Arc::clone(&desktop.proxy));
        Ok(desktop)
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        // tray icons go with the context
        super::shell::clear();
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
        // bits 6 tray and 9 app badge: Windows has the code (spec 17.5)
        let shell = if cfg!(target_os = "windows") {
            (1 << 6) | (1 << 9)
        } else {
            0
        };
        PlatformInfo {
            platform,
            features: 1 | position | shell | (1 << 26) | (1 << 27) | (1 << 28),
            monitors: true,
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

    fn present(&mut self, window: u32, frame: Frame) {
        if let Some(native) = self.state.windows.get_mut(&window) {
            native.frame = Some(frame);
            native.show();
        }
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
        // spec 17.5: dialogs that ended on their threads
        self.state.services.drain_into(out);
        // spec 18.3: what assistive technology asked for since the last pump
        let requests = std::mem::take(
            &mut *self
                .state
                .a11y_queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        out.extend(
            requests
                .into_iter()
                .map(|(window, node, req)| PlatformEvent::A11yAction(window, node, req)),
        );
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

/// Where a window goes: a restored position in physical px of its target display (the
/// window's own scale may still be another display's), else in logical px of the window.
/// macOS has one logical desktop in points and winit turns physical px back into points
/// with the window's current scale, so there the logical position is already right.
fn position(spec: &WindowSpec) -> Option<Position> {
    position_at(spec.position, spec.position_scale)
}

/// [`position`] of `position` with the target display's `scale`, `None` for a window's own.
fn position_at(position: [f32; 2], scale: Option<f32>) -> Option<Position> {
    let [x, y] = finite2(position)?;
    Some(match scale {
        Some(scale) if !cfg!(target_os = "macos") && scale.is_finite() && scale > 0.0 => {
            let scale = f64::from(scale);
            PhysicalPosition::new((x * scale).round(), (y * scale).round()).into()
        }
        _ => LogicalPosition::new(x, y).into(),
    })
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

/// Whether the system draws a frame: not for splash windows, and outside macOS not with a title
/// bar of the app's own (spec 16.3; macOS keeps the frame with a full-size content view).
fn decorated(spec: &WindowSpec) -> bool {
    spec.kind != window_kind::SPLASH
        && (cfg!(target_os = "macos") || spec.titlebar == titlebar::NATIVE)
}

/// Largest edge of a window icon handed to the system; larger images are sampled down (the
/// title bar and taskbar show at most 256 px).
const MAX_ICON_EDGE: u32 = 256;

/// The winit icon of `icon`; `None`, the system's default icon, without an image.
fn window_icon(icon: Option<&super::shell::Icon>) -> Option<winit::window::Icon> {
    let (rgba, w, h) = icon_rgba(icon?)?;
    winit::window::Icon::from_rgba(rgba, w, h).ok()
}

/// The pixels of `icon` (premultiplied RGBA) in straight alpha, sampled down to
/// [`MAX_ICON_EDGE`], with their width and height.
fn icon_rgba(icon: &super::shell::Icon) -> Option<(Vec<u8>, u32, u32)> {
    let (w, h) = (icon.width, icon.height);
    if w == 0 || h == 0 {
        return None;
    }
    let edge = w.max(h);
    let (tw, th) = if edge > MAX_ICON_EDGE {
        let fit = |v: u32| (u64::from(v) * u64::from(MAX_ICON_EDGE) / u64::from(edge)).max(1);
        (
            u32::try_from(fit(w)).unwrap_or(MAX_ICON_EDGE),
            u32::try_from(fit(h)).unwrap_or(MAX_ICON_EDGE),
        )
    } else {
        (w, h)
    };
    // edges are at most 16384 (spec 05.7), so these products fit
    let (sw, sh, dw, dh) = (w as usize, h as usize, tw as usize, th as usize);
    let mut premul = Vec::with_capacity(dw * dh * 4);
    for y in 0..dh {
        // nearest sample
        let sy = y * sh / dh;
        for x in 0..dw {
            let sx = x * sw / dw;
            let at = (sy * sw + sx) * 4;
            premul.extend_from_slice(icon.pixels.get(at..at + 4)?);
        }
    }
    Some((crate::render::unpremultiply(&premul), tw, th))
}

fn attributes(spec: &WindowSpec) -> WindowAttributes {
    let icon = window_icon(spec.icon.as_ref());
    let mut attrs = Window::default_attributes()
        .with_title(spec.title.clone())
        .with_window_icon(icon.clone())
        .with_resizable(spec.resizable)
        .with_min_inner_size(limit(spec.min_size, 0.0).unwrap_or(LogicalSize::new(1.0, 1.0)))
        .with_window_level(level(spec.always_on_top))
        .with_theme(theme(spec.theme))
        .with_transparent(spec.transparent)
        .with_decorations(decorated(spec))
        // spec 16.1: shown only after the platform state is applied
        .with_visible(false);
    if let Some(s) = size(spec.size) {
        attrs = attrs.with_inner_size(s);
    }
    if let Some(s) = limit(spec.max_size, f32::INFINITY) {
        attrs = attrs.with_max_inner_size(s);
    }
    if let Some(p) = position(spec) {
        attrs = attrs.with_position(p);
    }
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::WindowAttributesExtMacOS;
        // spec 16.3: content up to the top edge, the traffic lights stay
        if spec.titlebar != titlebar::NATIVE {
            attrs = attrs
                .with_titlebar_transparent(true)
                .with_fullsize_content_view(true)
                .with_title_hidden(true)
                .with_titlebar_buttons_hidden(!spec.caption_system);
        }
    }
    #[cfg(target_os = "windows")]
    {
        use winit::platform::windows::WindowAttributesExtWindows;
        // spec 16.6: utility and splash windows have no taskbar entry
        attrs = attrs.with_skip_taskbar(matches!(
            spec.kind,
            window_kind::UTILITY | window_kind::SPLASH
        ));
        // winit's window icon is ICON_SMALL (title bar); taskbar and Alt+Tab show ICON_BIG
        attrs = attrs.with_taskbar_icon(icon);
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

/// The winit icon of a `Cursor` value (spec 13.6); `none` hides the cursor instead.
fn cursor_icon(c: u32) -> CursorIcon {
    match c {
        cursor::POINTER => CursorIcon::Pointer,
        cursor::TEXT => CursorIcon::Text,
        cursor::VERTICAL_TEXT => CursorIcon::VerticalText,
        cursor::CROSSHAIR => CursorIcon::Crosshair,
        cursor::MOVE => CursorIcon::Move,
        cursor::GRAB => CursorIcon::Grab,
        cursor::GRABBING => CursorIcon::Grabbing,
        cursor::NOT_ALLOWED => CursorIcon::NotAllowed,
        cursor::WAIT => CursorIcon::Wait,
        cursor::PROGRESS => CursorIcon::Progress,
        cursor::HELP => CursorIcon::Help,
        cursor::CONTEXT_MENU => CursorIcon::ContextMenu,
        cursor::CELL => CursorIcon::Cell,
        cursor::COPY => CursorIcon::Copy,
        cursor::ALIAS => CursorIcon::Alias,
        cursor::NO_DROP => CursorIcon::NoDrop,
        cursor::ZOOM_IN => CursorIcon::ZoomIn,
        cursor::ZOOM_OUT => CursorIcon::ZoomOut,
        cursor::EW_RESIZE => CursorIcon::EwResize,
        cursor::NS_RESIZE => CursorIcon::NsResize,
        cursor::NESW_RESIZE => CursorIcon::NeswResize,
        cursor::NWSE_RESIZE => CursorIcon::NwseResize,
        cursor::COL_RESIZE => CursorIcon::ColResize,
        cursor::ROW_RESIZE => CursorIcon::RowResize,
        cursor::ALL_SCROLL => CursorIcon::AllScroll,
        _ => CursorIcon::Default,
    }
}

/// Spec 04.5: the character without modifiers (letters lowercase), or a named key.
fn logical_key(key: &Key) -> u32 {
    const UNKNOWN: u32 = 0x0011_FFFF;
    const NAMED: [NamedKey; 36] = [
        NamedKey::Enter,
        NamedKey::Tab,
        NamedKey::Backspace,
        NamedKey::Escape,
        NamedKey::Delete,
        NamedKey::Insert,
        NamedKey::Home,
        NamedKey::End,
        NamedKey::PageUp,
        NamedKey::PageDown,
        NamedKey::Space,
        NamedKey::Clear,
        NamedKey::ArrowLeft,
        NamedKey::ArrowRight,
        NamedKey::ArrowUp,
        NamedKey::ArrowDown,
        NamedKey::CapsLock,
        NamedKey::NumLock,
        NamedKey::ScrollLock,
        NamedKey::PrintScreen,
        NamedKey::Pause,
        NamedKey::BrowserBack,
        NamedKey::BrowserForward,
        NamedKey::Help,
        NamedKey::ContextMenu,
        NamedKey::Shift,
        NamedKey::Control,
        NamedKey::Alt,
        NamedKey::Super,
        NamedKey::MediaPlayPause,
        NamedKey::MediaStop,
        NamedKey::MediaTrackNext,
        NamedKey::MediaTrackPrevious,
        NamedKey::AudioVolumeUp,
        NamedKey::AudioVolumeDown,
        NamedKey::AudioVolumeMute,
    ];
    const F_KEYS: [NamedKey; 24] = [
        NamedKey::F1,
        NamedKey::F2,
        NamedKey::F3,
        NamedKey::F4,
        NamedKey::F5,
        NamedKey::F6,
        NamedKey::F7,
        NamedKey::F8,
        NamedKey::F9,
        NamedKey::F10,
        NamedKey::F11,
        NamedKey::F12,
        NamedKey::F13,
        NamedKey::F14,
        NamedKey::F15,
        NamedKey::F16,
        NamedKey::F17,
        NamedKey::F18,
        NamedKey::F19,
        NamedKey::F20,
        NamedKey::F21,
        NamedKey::F22,
        NamedKey::F23,
        NamedKey::F24,
    ];
    let index = |list: &[NamedKey], n: &NamedKey| {
        list.iter()
            .position(|k| k == n)
            .and_then(|i| u32::try_from(i).ok())
    };
    match key {
        // the space bar produces the character as well (spec 04.5)
        Key::Named(NamedKey::Space) => 0x20,
        // the logo key is Meta (index 28) whatever the platform calls it
        Key::Named(NamedKey::Meta) => 0x0011_001C,
        Key::Named(n) => index(&NAMED, n)
            .map(|i| 0x0011_0000 + i)
            .or_else(|| index(&F_KEYS, n).map(|i| 0x0011_0100 + i))
            .unwrap_or(UNKNOWN),
        // the key without modifiers; letters are lowercase in spec 04.5
        Key::Character(s) => s
            .chars()
            .next()
            .map_or(UNKNOWN, |c| u32::from(c.to_lowercase().next().unwrap_or(c))),
        _ => UNKNOWN,
    }
}

/// Spec 04.5: the USB HID usage of a key on page 7 (keyboard), 0 when not mapped.
fn physical_key(key: PhysicalKey) -> u32 {
    const LETTERS: [KeyCode; 26] = [
        KeyCode::KeyA,
        KeyCode::KeyB,
        KeyCode::KeyC,
        KeyCode::KeyD,
        KeyCode::KeyE,
        KeyCode::KeyF,
        KeyCode::KeyG,
        KeyCode::KeyH,
        KeyCode::KeyI,
        KeyCode::KeyJ,
        KeyCode::KeyK,
        KeyCode::KeyL,
        KeyCode::KeyM,
        KeyCode::KeyN,
        KeyCode::KeyO,
        KeyCode::KeyP,
        KeyCode::KeyQ,
        KeyCode::KeyR,
        KeyCode::KeyS,
        KeyCode::KeyT,
        KeyCode::KeyU,
        KeyCode::KeyV,
        KeyCode::KeyW,
        KeyCode::KeyX,
        KeyCode::KeyY,
        KeyCode::KeyZ,
    ];
    // HID usages 0x1E to 0x31 and 0x33 to 0x53 in order (0x32, "non-US #", has no winit
    // code), then the modifiers 0xE0 to 0xE7
    const FROM_1E: [KeyCode; 20] = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
        KeyCode::Digit9,
        KeyCode::Digit0,
        KeyCode::Enter,
        KeyCode::Escape,
        KeyCode::Backspace,
        KeyCode::Tab,
        KeyCode::Space,
        KeyCode::Minus,
        KeyCode::Equal,
        KeyCode::BracketLeft,
        KeyCode::BracketRight,
        KeyCode::Backslash,
    ];
    const FROM_33: [KeyCode; 51] = [
        KeyCode::Semicolon,
        KeyCode::Quote,
        KeyCode::Backquote,
        KeyCode::Comma,
        KeyCode::Period,
        KeyCode::Slash,
        KeyCode::CapsLock,
        KeyCode::F1,
        KeyCode::F2,
        KeyCode::F3,
        KeyCode::F4,
        KeyCode::F5,
        KeyCode::F6,
        KeyCode::F7,
        KeyCode::F8,
        KeyCode::F9,
        KeyCode::F10,
        KeyCode::F11,
        KeyCode::F12,
        KeyCode::PrintScreen,
        KeyCode::ScrollLock,
        KeyCode::Pause,
        KeyCode::Insert,
        KeyCode::Home,
        KeyCode::PageUp,
        KeyCode::Delete,
        KeyCode::End,
        KeyCode::PageDown,
        KeyCode::ArrowRight,
        KeyCode::ArrowLeft,
        KeyCode::ArrowDown,
        KeyCode::ArrowUp,
        KeyCode::NumLock,
        KeyCode::NumpadDivide,
        KeyCode::NumpadMultiply,
        KeyCode::NumpadSubtract,
        KeyCode::NumpadAdd,
        KeyCode::NumpadEnter,
        KeyCode::Numpad1,
        KeyCode::Numpad2,
        KeyCode::Numpad3,
        KeyCode::Numpad4,
        KeyCode::Numpad5,
        KeyCode::Numpad6,
        KeyCode::Numpad7,
        KeyCode::Numpad8,
        KeyCode::Numpad9,
        KeyCode::Numpad0,
        KeyCode::NumpadDecimal,
        KeyCode::IntlBackslash,
        KeyCode::ContextMenu,
    ];
    // HID 0x68 to 0x73
    const F13_TO_F24: [KeyCode; 12] = [
        KeyCode::F13,
        KeyCode::F14,
        KeyCode::F15,
        KeyCode::F16,
        KeyCode::F17,
        KeyCode::F18,
        KeyCode::F19,
        KeyCode::F20,
        KeyCode::F21,
        KeyCode::F22,
        KeyCode::F23,
        KeyCode::F24,
    ];
    const MODIFIERS: [KeyCode; 8] = [
        KeyCode::ControlLeft,
        KeyCode::ShiftLeft,
        KeyCode::AltLeft,
        KeyCode::SuperLeft,
        KeyCode::ControlRight,
        KeyCode::ShiftRight,
        KeyCode::AltRight,
        KeyCode::SuperRight,
    ];
    let PhysicalKey::Code(code) = key else {
        return 0;
    };
    let usage = |list: &[KeyCode], first: u32| {
        list.iter()
            .position(|k| *k == code)
            .and_then(|i| u32::try_from(i).ok())
            .map(|i| first + i)
    };
    usage(&LETTERS, 0x04)
        .or_else(|| usage(&FROM_1E, 0x1E))
        .or_else(|| usage(&FROM_33, 0x33))
        .or_else(|| usage(&F13_TO_F24, 0x68))
        .or_else(|| usage(&MODIFIERS, 0xE0))
        .map_or(0, |u| 0x0007_0000 | u)
}

fn modifiers(m: ModifiersState) -> u32 {
    let mut out = 0;
    for (on, bit) in [
        (m.shift_key(), modifiers::SHIFT),
        (m.control_key(), modifiers::CTRL),
        (m.alt_key(), modifiers::ALT),
        (m.super_key(), modifiers::META),
    ] {
        if on {
            out |= bit;
        }
    }
    // spec 13.4: primary is Cmd on Apple platforms, Ctrl elsewhere
    let primary = if cfg!(target_vendor = "apple") {
        m.super_key()
    } else {
        m.control_key()
    };
    if primary {
        out |= modifiers::PRIMARY;
    }
    out
}

fn button_of(b: MouseButton) -> u32 {
    match b {
        MouseButton::Left => mouse_button::PRIMARY,
        MouseButton::Right => mouse_button::SECONDARY,
        MouseButton::Middle => mouse_button::MIDDLE,
        MouseButton::Back => mouse_button::BACK,
        MouseButton::Forward => mouse_button::FORWARD,
        MouseButton::Other(_) => mouse_button::NONE,
    }
}

impl State {
    fn pointer(&mut self, window: u32, kind: u32, button: u32, wheel: [f32; 2]) {
        let position = self.cursor.get(&window).copied().unwrap_or_default();
        self.events.push(PlatformEvent::Pointer(
            window,
            PointerReport {
                kind,
                pointer_type: pointer_type::MOUSE,
                button,
                modifiers: self.modifiers,
                position,
                wheel,
            },
        ));
    }

    fn sync(&mut self, el: &ActiveEventLoop, id: u32, spec: &WindowSpec, fields: u32) {
        let Some(native) = self.windows.get_mut(&id) else {
            let Ok(window) = el.create_window(attributes(spec)) else {
                return;
            };
            apply_state(&window, spec.state);
            // AccessKit needs its adapter before the window shows (spec 18.4)
            let latest = a11y_bridge::Latest::default();
            let adapter = self.proxy.clone().map(|proxy| {
                let waker: Waker = Arc::new(move || {
                    if let Ok(p) = proxy.lock() {
                        let _ = p.send_event(());
                    }
                });
                a11y_bridge::Adapter::new(
                    el,
                    &window,
                    a11y_bridge::Activation(Arc::clone(&latest)),
                    a11y_bridge::Actions {
                        window: id,
                        queue: Arc::clone(&self.a11y_queue),
                        waker,
                    },
                    a11y_bridge::Deactivation,
                )
            });
            window.set_visible(spec.visible);
            // the state first: a maximized size is not the window's normal size
            let state = current_state(&window);
            if state != window_state::NORMAL {
                self.events.push(PlatformEvent::StateChanged(id, state));
            }
            let (size, scale) = logical_size(&window);
            self.events.push(PlatformEvent::Resized(id, size, scale));
            self.ids.insert(window.id(), id);
            let mut native = Native::new(window, state);
            native.a11y = adapter;
            native.a11y_latest = latest;
            self.windows.insert(id, native);
            self.track_display(id);
            // the badge goes on once the taskbar button exists (spec 17.5)
            if let Some(hwnd) = self.hwnd_of(id) {
                super::shell::watch_taskbar_button(hwnd);
            }
            return;
        };
        // only what the app changed: the other fields keep what the user did to them
        let w = &native.window;
        let has = |bit: u32| fields & bit != 0;
        if has(field::TITLE) {
            w.set_title(&spec.title);
        }
        if has(field::ICON) {
            let icon = window_icon(spec.icon.as_ref());
            // winit's window icon is ICON_SMALL (title bar); taskbar and Alt+Tab show ICON_BIG
            #[cfg(target_os = "windows")]
            {
                use winit::platform::windows::WindowExtWindows;
                w.set_taskbar_icon(icon.clone());
            }
            w.set_window_icon(icon);
        }
        if has(field::SIZE)
            && let Some(s) = size(spec.size)
        {
            let _ = w.request_inner_size(s);
        }
        if has(field::MIN_SIZE) {
            w.set_min_inner_size(limit(spec.min_size, 0.0));
        }
        if has(field::MAX_SIZE) {
            w.set_max_inner_size(limit(spec.max_size, f32::INFINITY));
        }
        if has(field::POSITION)
            && let Some(p) = position(spec)
        {
            w.set_outer_position(p);
        }
        if has(field::RESIZABLE) {
            w.set_resizable(spec.resizable);
        }
        if has(field::ALWAYS_ON_TOP) {
            w.set_window_level(level(spec.always_on_top));
        }
        if has(field::THEME) {
            w.set_theme(theme(spec.theme));
        }
        // macOS takes the title bar style only when the window is created
        if has(field::TITLEBAR) {
            w.set_decorations(decorated(spec));
        }
        if has(field::STATE) {
            apply_state(w, spec.state);
        }
        if has(field::VISIBLE) {
            w.set_visible(spec.visible);
        }
        if has(field::STATE) {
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
            WindowRequest::BeginResize(edge) => drop(w.drag_resize_window(match edge {
                ResizeEdge::North => ResizeDirection::North,
                ResizeEdge::South => ResizeDirection::South,
                ResizeEdge::East => ResizeDirection::East,
                ResizeEdge::West => ResizeDirection::West,
                ResizeEdge::NorthEast => ResizeDirection::NorthEast,
                ResizeEdge::NorthWest => ResizeDirection::NorthWest,
                ResizeEdge::SouthEast => ResizeDirection::SouthEast,
                ResizeEdge::SouthWest => ResizeDirection::SouthWest,
            })),
            WindowRequest::ShowMenu([x, y]) => {
                w.show_window_menu(LogicalPosition::new(f64::from(x), f64::from(y)));
            }
            WindowRequest::SetCursor(c) => {
                w.set_cursor_visible(c != cursor::NONE);
                w.set_cursor(cursor_icon(c));
            }
            WindowRequest::ImeAllowed(on) => w.set_ime_allowed(on),
            WindowRequest::ImePassword(on) => w.set_ime_purpose(if on {
                winit::window::ImePurpose::Password
            } else {
                winit::window::ImePurpose::Normal
            }),
            WindowRequest::ImeArea([x, y, width, height]) => w.set_ime_cursor_area(
                LogicalPosition::new(f64::from(x), f64::from(y)),
                LogicalSize::new(f64::from(width), f64::from(height)),
            ),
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

    /// Reports the display the window is on when it changed (winit `current_monitor`).
    fn track_display(&mut self, id: u32) {
        let Some(native) = self.windows.get_mut(&id) else {
            return;
        };
        let display = native
            .window
            .current_monitor()
            .and_then(|h| self.monitor_ids.iter().find(|(m, _)| *m == h))
            .map_or(0, |(_, display)| *display);
        if display != native.display {
            native.display = display;
            self.events.push(PlatformEvent::DisplayChanged(id, display));
        }
    }

    fn track_state(&mut self, id: u32) {
        if let Some(native) = self.windows.get_mut(&id) {
            let state = current_state(&native.window);
            if state != native.state {
                native.state = state;
                self.events.push(PlatformEvent::StateChanged(id, state));
            }
        }
    }

    /// Reports the displays on the first pass and when they changed; looked at again at
    /// most once a second, since winit has no event for it.
    fn check_monitors(&mut self, el: &ActiveEventLoop) {
        let now = std::time::Instant::now();
        if let Some((_, at)) = &self.monitors
            && now.duration_since(*at) < Duration::from_secs(1)
        {
            return;
        }
        let primary = el.primary_monitor();
        let mut list: Vec<super::monitors::Monitor> = Vec::new();
        let mut ids = Vec::new();
        for handle in el.available_monitors() {
            let scale = handle.scale_factor();
            let (p, s) = (handle.position(), handle.size());
            #[expect(
                clippy::cast_possible_truncation,
                reason = "desktop coordinates fit f32"
            )]
            let logical = |x: f64| (x / scale) as f32;
            let bounds = [
                logical(f64::from(p.x)),
                logical(f64::from(p.y)),
                logical(f64::from(s.width)),
                logical(f64::from(s.height)),
            ];
            #[cfg(target_os = "windows")]
            let work_area = {
                use winit::platform::windows::MonitorHandleExtWindows;
                super::monitors::work_area(handle.hmonitor())
                    .map_or(bounds, |r| r.map(|v| logical(f64::from(v))))
            };
            #[cfg(not(target_os = "windows"))]
            let work_area = bounds;
            let name = handle.name().unwrap_or_default();
            let taken: Vec<u32> = list.iter().map(|m| m.id).collect();
            #[expect(clippy::cast_possible_truncation, reason = "scale factors are small")]
            let monitor = super::monitors::Monitor {
                id: super::monitors::id_for(&name, &taken),
                bounds,
                work_area,
                scale: scale as f32,
                refresh_hz: handle
                    .refresh_rate_millihertz()
                    .map_or(0.0, |mhz| (f64::from(mhz) / 1000.0) as f32),
                primary: primary.as_ref() == Some(&handle),
                name,
            };
            ids.push((handle, monitor.id));
            list.push(monitor);
        }
        // Wayland names no primary display: the first one is
        if !list.iter().any(|m| m.primary)
            && let Some(first) = list.first_mut()
        {
            first.primary = true;
        }
        let changed = self.monitors.as_ref().is_none_or(|(old, _)| *old != list);
        if changed {
            self.events.push(PlatformEvent::Monitors(list.clone()));
        }
        self.monitors = Some((list, now));
        self.monitor_ids = ids;
        // the displays of the windows, after the list that names them
        if changed {
            let windows: Vec<u32> = self.windows.keys().copied().collect();
            for id in windows {
                self.track_display(id);
            }
        }
    }

    /// The native handle of window `id`.
    fn hwnd_of(&self, id: u32) -> Option<isize> {
        self.windows.get(&id).and_then(|native| {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match native.window.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
                _ => None,
            }
        })
    }

    /// Puts the badge on window `id`'s taskbar button (spec 17.5).
    fn badge_window(&self, id: u32) {
        if let (Some(hwnd), Some((count, text))) = (self.hwnd_of(id), self.badge.clone()) {
            super::services::run(
                super::services::ServiceOp::Badge(count, text),
                Some(hwnd),
                &self.services,
                || {},
            );
        }
    }

    /// A platform service (spec 17.5), owned by the window it names.
    fn service(&mut self, op: super::services::ServiceOp) {
        use super::services::ServiceOp;
        // the badge goes on every window's taskbar button, now and when one opens
        if let ServiceOp::Badge(count, text) = &op {
            self.badge = Some((*count, text.clone()));
            let ids: Vec<u32> = self.windows.keys().copied().collect();
            for id in ids {
                self.badge_window(id);
            }
            return;
        }
        let window = match &op {
            ServiceOp::TaskbarProgress(w, ..)
            | ServiceOp::MessageBox(_, w, ..)
            | ServiceOp::FileDialog(_, w, ..) => *w,
            ServiceOp::OpenUri(_)
            | ServiceOp::Reveal(_)
            | ServiceOp::Tray(..)
            | ServiceOp::TrayRemove(_)
            | ServiceOp::Badge(..)
            | ServiceOp::RecentDocuments(_) => 0,
        };
        let hwnd = self.windows.get(&window).and_then(|native| {
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match native.window.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
                _ => None,
            }
        });
        let proxy = self.proxy.clone();
        let wake = move || {
            if let Some(Ok(p)) = proxy.as_ref().map(|p| p.lock()) {
                let _ = p.send_event(());
            }
        };
        super::services::run(op, hwnd, &self.services, wake);
    }

    fn run_queued(&mut self, el: &ActiveEventLoop) {
        for op in std::mem::take(&mut self.queued) {
            match op {
                WindowOp::Sync(id, spec, fields) => self.sync(el, id, &spec, fields),
                WindowOp::Request(id, request) => self.request(el, id, request),
                WindowOp::Close(id) => {
                    if let Some(native) = self.windows.remove(&id) {
                        self.ids.remove(&native.window.id());
                    }
                }
                // embedded surfaces belong to the embedded backend
                WindowOp::Attach(..) | WindowOp::Detach(_) => {}
                WindowOp::Service(service) => self.service(service),
                WindowOp::Semantics(id, tree) => {
                    if let Some(native) = self.windows.get_mut(&id) {
                        let update = a11y_bridge::update(&tree, native.window.scale_factor());
                        *native
                            .a11y_latest
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner) = Some(update.clone());
                        if let Some(adapter) = native.a11y.as_mut() {
                            adapter.0.update_if_active(|| update);
                        }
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
        if let Some(adapter) = native.a11y.as_mut() {
            adapter.0.process_event(&native.window, &event);
        }
        match event {
            WindowEvent::RedrawRequested => native.show(),
            WindowEvent::CloseRequested => self.events.push(PlatformEvent::CloseRequested(id)),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                let (size, scale) = logical_size(&native.window);
                // the state first: a maximized size is not the window's normal size
                self.track_state(id);
                self.events.push(PlatformEvent::Resized(id, size, scale));
                self.track_display(id);
            }
            WindowEvent::Moved(p) => {
                self.track_state(id);
                let Some(native) = self.windows.get(&id) else {
                    return;
                };
                let l = p.to_logical::<f64>(native.window.scale_factor());
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "desktop coordinates fit f32"
                )]
                let pos = [l.x as f32, l.y as f32];
                self.events.push(PlatformEvent::Moved(id, pos));
                self.track_display(id);
            }
            WindowEvent::Focused(active) => {
                self.events.push(PlatformEvent::FocusChanged(id, active));
            }
            WindowEvent::Occluded(occluded) => self
                .events
                .push(PlatformEvent::OcclusionChanged(id, !occluded)),
            WindowEvent::ModifiersChanged(m) => self.modifiers = modifiers(m.state()),
            // synthetic presses (keys held while the window gains focus) are no input
            // spec 08.5 stage 1: the IME composes; positions arrive in bytes
            WindowEvent::Ime(ime) => {
                let report = match ime {
                    // winit clears the preedit before every commit
                    Ime::Preedit(text, _) if text.is_empty() => Some(ImeReport::PreeditCleared),
                    Ime::Preedit(text, cursor) => {
                        // byte offsets off a character boundary count from the one before
                        let cp = |b: usize| {
                            let mut b = b.min(text.len());
                            while !text.is_char_boundary(b) {
                                b -= 1;
                            }
                            u32::try_from(text[..b].chars().count()).unwrap_or(u32::MAX)
                        };
                        let cursor = cursor.map(|(a, b)| (cp(a), cp(b)));
                        Some(ImeReport::Preedit(text, cursor))
                    }
                    Ime::Commit(text) => Some(ImeReport::Commit(text)),
                    Ime::Disabled => Some(ImeReport::Disabled),
                    Ime::Enabled => None,
                };
                if let Some(report) = report {
                    self.events.push(PlatformEvent::Ime(id, report));
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                // spec 04.5: the key without modifiers (no Shift, AltGr or Option)
                let unmodified = event.key_without_modifiers();
                self.events.push(PlatformEvent::Key(
                    id,
                    KeyReport {
                        logical: logical_key(&unmodified),
                        physical: physical_key(event.physical_key),
                        location: match event.location {
                            KeyLocation::Left => 1,
                            KeyLocation::Right => 2,
                            KeyLocation::Numpad => 3,
                            KeyLocation::Standard => 0,
                        },
                        modifiers: self.modifiers,
                        pressed: event.state.is_pressed(),
                        repeat: event.repeat,
                    },
                ));
                // the text the press typed; control characters (Backspace, Enter, Ctrl+A)
                // are keys, not text, and so is a chord with Ctrl or Cmd except AltGr
                let chord = self.modifiers & (modifiers::CTRL | modifiers::META) != 0
                    && self.modifiers & modifiers::ALT == 0;
                if let Some(text) = event.text.as_ref().filter(|_| event.state.is_pressed())
                    && !chord
                    && !text.chars().any(char::is_control)
                {
                    self.events.push(PlatformEvent::Text(id, text.to_string()));
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let l = position.to_logical::<f64>(native.window.scale_factor());
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "window coordinates fit f32"
                )]
                let at = [l.x as f32, l.y as f32];
                self.cursor.insert(id, at);
                self.pointer(id, host_pointer_kind::MOVE, mouse_button::NONE, [0.0; 2]);
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer(id, host_pointer_kind::LEAVE, mouse_button::NONE, [0.0; 2]);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let kind = if state.is_pressed() {
                    host_pointer_kind::DOWN
                } else {
                    host_pointer_kind::UP
                };
                self.pointer(id, kind, button_of(button), [0.0; 2]);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = native.window.scale_factor();
                #[expect(clippy::cast_possible_truncation, reason = "wheel deltas fit f32")]
                let d = match delta {
                    // a line is 40 logical px, as in browsers
                    MouseScrollDelta::LineDelta(x, y) => [x * 40.0, y * 40.0],
                    MouseScrollDelta::PixelDelta(p) => {
                        let l = p.to_logical::<f64>(scale);
                        [l.x as f32, l.y as f32]
                    }
                };
                self.pointer(id, host_pointer_kind::WHEEL, mouse_button::NONE, d);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.run_queued(el);
        self.check_monitors(el);
        // taskbar buttons made (or made again after explorer restarted) get the badge
        let made = super::shell::take_new_buttons();
        if self.badge.is_some() && !made.is_empty() {
            let ids: Vec<u32> = self
                .windows
                .keys()
                .copied()
                .filter(|id| self.hwnd_of(*id).is_some_and(|h| made.contains(&h)))
                .collect();
            for id in ids {
                self.badge_window(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_positions_are_physical_px_of_the_target_display() {
        let logical = Some(LogicalPosition::new(1060.0, 50.0).into());
        let expected = if cfg!(target_os = "macos") {
            logical
        } else {
            Some(PhysicalPosition::new(2120.0, 100.0).into())
        };
        assert_eq!(position_at([1060.0, 50.0], Some(2.0)), expected);
        assert_eq!(position_at([1060.0, 50.0], None), logical);
        // no usable scale: the window's own logical px
        for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(position_at([1060.0, 50.0], Some(scale)), logical);
        }
        // no usable position: the platform places the window
        assert_eq!(position_at([f32::NAN, 50.0], Some(2.0)), None);
        assert_eq!(position_at([1060.0, f32::INFINITY], None), None);
    }

    fn icon(width: u32, height: u32, pixels: Vec<u8>) -> super::super::shell::Icon {
        super::super::shell::Icon {
            id: 1,
            width,
            height,
            pixels: Arc::new(pixels),
        }
    }

    #[test]
    fn window_icons_are_straight_alpha_and_at_most_256_px() {
        // premultiplied half-transparent red becomes straight red
        let (rgba, w, h) = icon_rgba(&icon(1, 1, vec![128, 0, 0, 128])).unwrap();
        assert_eq!((rgba, w, h), (vec![255, 0, 0, 128], 1, 1));
        // a large image keeps its aspect ratio within 256 px
        let (rgba, w, h) = icon_rgba(&icon(1024, 512, vec![255; 1024 * 512 * 4])).unwrap();
        assert_eq!((w, h, rgba.len()), (256, 128, 256 * 128 * 4));
        // no pixels or too few: the default icon
        assert!(icon_rgba(&icon(0, 4, Vec::new())).is_none());
        assert!(icon_rgba(&icon(2, 2, vec![0; 4])).is_none());
    }
}
