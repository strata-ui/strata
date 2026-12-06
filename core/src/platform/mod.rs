//! Platform layer (spec 16, 17): native windows, the OS event loop and waking it from other
//! threads. The only module that talks to the operating system or to winit (architecture.md);
//! the rest of the core sees it through [`Backend`].

#[cfg(not(target_family = "wasm"))]
pub mod agent;
pub mod clipboard;
mod headless;
pub mod monitors;
pub mod services;
pub mod shell;
mod thread_bound;

#[cfg(not(target_family = "wasm"))]
mod a11y_bridge;
#[cfg(not(target_family = "wasm"))]
mod desktop;
#[cfg(not(target_family = "wasm"))]
mod host_surface;

use std::sync::Arc;

use crate::render::Frame;
use std::time::Duration;

pub(crate) use thread_bound::ThreadBound;

/// Wakes a blocking [`Backend::pump`] from any thread (spec 02.2: a submit wakes `strata_frame`).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Desired state of a native window, built from the window node's effective properties.
#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the boolean window properties of the schema"
)]
pub struct WindowSpec {
    /// `title`.
    pub title: String,
    /// `window_size`, logical px.
    pub size: [f32; 2],
    /// `window_min_size`.
    pub min_size: [f32; 2],
    /// `window_max_size`; infinite = no limit.
    pub max_size: [f32; 2],
    /// `window_position`; NaN = the system decides.
    pub position: [f32; 2],
    /// `resizable`.
    pub resizable: bool,
    /// `always_on_top`.
    pub always_on_top: bool,
    /// `window_kind` (enum `WindowKind`).
    pub kind: u32,
    /// `window_theme` (enum `WindowTheme`).
    pub theme: u32,
    /// `window_state` (enum `WindowState`).
    pub state: u32,
    /// `transparent`.
    pub transparent: bool,
    /// Shown (`WINDOW_ACTION show`) or hidden.
    pub visible: bool,
    /// `titlebar` (enum `Titlebar`).
    pub titlebar: u32,
    /// `caption_buttons system`: the system's or the core's window buttons are shown.
    pub caption_system: bool,
}

/// Bits naming the [`WindowSpec`] fields a [`WindowOp::Sync`] changes. Only these are applied,
/// so a sync never undoes what the user did to the other ones (resize, move, maximize).
pub mod field {
    /// `title`.
    pub const TITLE: u32 = 1 << 0;
    /// `size`.
    pub const SIZE: u32 = 1 << 1;
    /// `min_size`.
    pub const MIN_SIZE: u32 = 1 << 2;
    /// `max_size`.
    pub const MAX_SIZE: u32 = 1 << 3;
    /// `position`.
    pub const POSITION: u32 = 1 << 4;
    /// `resizable`.
    pub const RESIZABLE: u32 = 1 << 5;
    /// `always_on_top`.
    pub const ALWAYS_ON_TOP: u32 = 1 << 6;
    /// `kind`.
    pub const KIND: u32 = 1 << 7;
    /// `theme`.
    pub const THEME: u32 = 1 << 8;
    /// `state`.
    pub const STATE: u32 = 1 << 9;
    /// `transparent`.
    pub const TRANSPARENT: u32 = 1 << 10;
    /// `visible`.
    pub const VISIBLE: u32 = 1 << 11;
    /// `titlebar` and `caption_system`.
    pub const TITLEBAR: u32 = 1 << 12;
    /// Every field.
    pub const ALL: u32 = (1 << 13) - 1;
}

/// The edge or corner a window is resized at (spec 16.3, resize borders).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    /// Top.
    North,
    /// Bottom.
    South,
    /// Right.
    East,
    /// Left.
    West,
    /// Top right.
    NorthEast,
    /// Top left.
    NorthWest,
    /// Bottom right.
    SouthEast,
    /// Bottom left.
    SouthWest,
}

/// One-shot window actions (spec 06.6); show, hide and close travel as [`WindowOp`]s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowRequest {
    /// Bring to the front and focus.
    Focus,
    /// Minimize.
    Minimize,
    /// Maximize.
    Maximize,
    /// Leave minimized, maximized or full screen.
    Restore,
    /// Borderless full screen on the current display.
    EnterFullscreen,
    /// Leave full screen.
    ExitFullscreen,
    /// Center on the current display.
    Center,
    /// Flash the taskbar entry or bounce the dock icon.
    RequestAttention,
    /// Start moving with the pressed pointer.
    BeginMove,
    /// Start resizing at an edge with the pressed pointer.
    BeginResize(ResizeEdge),
    /// Open the system's window menu at a point in window coordinates (spec 16.4).
    ShowMenu([f32; 2]),
    /// Show this mouse cursor (enum `Cursor`, spec 13.6) over the window's content.
    SetCursor(u32),
    /// Let the IME compose (an input has focus) or not.
    ImeAllowed(bool),
    /// Where the caret is, for the IME's candidate window: x, y, width, height.
    ImeArea([f32; 4]),
    /// The focused input is a password: the IME limits itself to Latin input (spec 12.7).
    ImePassword(bool),
}

/// What the kernel asks the platform to do, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum WindowOp {
    /// Create the native window with the whole spec if needed, otherwise apply the fields
    /// named by the [`field`] bits.
    Sync(u32, WindowSpec, u32),
    /// A one-shot action on an open window.
    Request(u32, WindowRequest),
    /// Destroy the native window; the node keeps existing (spec 16.1).
    Close(u32),
    /// The window's semantics tree changed (spec 18.4).
    Semantics(u32, Box<crate::a11y::SemTree>),
    /// An embedded window shows on the host's surface (spec 19.1): `SurfaceKind` and the two
    /// handle words of its `SurfaceHandle`.
    Attach(u32, u32, u64, u64),
    /// An embedded window leaves its host surface.
    Detach(u32),
    /// A platform service (spec 17.5).
    Service(services::ServiceOp),
}

/// An action assistive technology requests on a node (spec 18.3).
#[derive(Clone, Debug, PartialEq)]
pub enum A11yRequest {
    /// Activate it.
    Click,
    /// Focus it.
    Focus,
    /// Scroll it into view.
    ScrollIntoView,
    /// Another action of enum `A11yActions` by name, with a value for `set_value`.
    Other(&'static str, Option<f32>),
}

/// What the platform reports; node IDs identify the windows.
#[derive(Clone, Debug, PartialEq)]
pub enum PlatformEvent {
    /// The user wants to close the window.
    CloseRequested(u32),
    /// Content size in logical px and the scale factor.
    Resized(u32, [f32; 2], f32),
    /// Outer position in desktop coordinates.
    Moved(u32, [f32; 2]),
    /// New value of enum `WindowState`.
    StateChanged(u32, u32),
    /// Activated (true) or deactivated.
    FocusChanged(u32, bool),
    /// Visible (true) or occluded and minimized.
    OcclusionChanged(u32, bool),
    /// Mouse, pen or touch input in a window.
    Pointer(u32, PointerReport),
    /// One finger on a touchscreen; several can be down at once (spec 13.2).
    Touch(u32, TouchReport),
    /// A two-finger gesture a touchpad recognized itself (spec 13.2 `PINCH`, `ROTATE`).
    Gesture(u32, GestureReport),
    /// A key press or release in a window.
    Key(u32, KeyReport),
    /// Text a key press committed (spec 08.5 stage 2), after its `Key`.
    Text(u32, String),
    /// The IME's composition (spec 08.5 stage 1).
    Ime(u32, ImeReport),
    /// Assistive technology asks for an action on a node of the window.
    A11yAction(u32, u32, A11yRequest),
    /// A `FILE_DIALOG` or `MESSAGE_BOX` ended (spec 08 `DIALOG_RESULT`).
    DialogResult {
        /// The app's request ID.
        request: u32,
        /// Enum `QueryStatus`.
        status: u32,
        /// The chosen button of a message box.
        button: u32,
        /// The chosen paths of a file dialog.
        paths: Vec<String>,
        /// The core asked (spec 18.7 `mixed`); the app hears nothing of it.
        core: bool,
    },
    /// The displays, on the first pump and whenever they change (spec 08 `MONITORS_CHANGED`).
    Monitors(Vec<monitors::Monitor>),
    /// A click on a tray icon (spec 08 `TRAY_EVENT`).
    Tray {
        /// The `tray` node.
        tray: u32,
        /// Enum `TrayEventKind`.
        kind: u32,
        /// Screen position, logical px.
        position: [f32; 2],
    },
    /// An entry of a tray's native menu was chosen.
    TrayMenu {
        /// The `tray` node.
        tray: u32,
        /// The `menu_item` node.
        item: u32,
    },
}

/// What the IME reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeReport {
    /// Preedit text with the IME's caret or selection in it, in code points; `None` hides the
    /// caret. Empty text ends the composition.
    Preedit(String, Option<(u32, u32)>),
    /// The IME took its preedit away (before a commit, or to cancel).
    PreeditCleared,
    /// Text the IME committed.
    Commit(String),
    /// The IME went away.
    Disabled,
}

/// Keyboard input as the platform reports it (spec 04.5 key encoding).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyReport {
    /// Logical key.
    pub logical: u32,
    /// USB HID usage, `(page << 16) | id`; 0 when unknown.
    pub physical: u32,
    /// 0 standard, 1 left, 2 right, 3 numpad.
    pub location: u32,
    /// Flags `Modifiers`.
    pub modifiers: u32,
    /// Pressed (else released).
    pub pressed: bool,
    /// An auto-repeat of a held key.
    pub repeat: bool,
}

/// Pointer input as the platform reports it; the values are schema enums.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerReport {
    /// Enum `HostPointerKind`.
    pub kind: u32,
    /// Enum `PointerType`.
    pub pointer_type: u32,
    /// Enum `MouseButton`.
    pub button: u32,
    /// Flags `Modifiers`.
    pub modifiers: u32,
    /// Position in the window's content area, logical px.
    pub position: [f32; 2],
    /// Wheel delta in the unit of `wheel_mode`.
    pub wheel: [f32; 2],
    /// Enum `WheelDeltaMode`: what the wheel delta counts (px, lines or pages).
    pub wheel_mode: u32,
}

/// One finger on a touchscreen as the platform reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchReport {
    /// The platform's ID of the finger, unique while it touches.
    pub finger: u64,
    /// Enum `HostPointerKind`: `down`, `move`, `up` or `cancel`.
    pub kind: u32,
    /// Flags `Modifiers`.
    pub modifiers: u32,
    /// Position in the window's content area, logical px.
    pub position: [f32; 2],
}

/// A touchpad gesture as the platform reports it, in the units of spec 08.6.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GestureReport {
    /// Event type `PINCH` or `ROTATE`.
    pub ty: u16,
    /// Enum `GesturePhase`.
    pub phase: u32,
    /// `PINCH`: scale since the last report; `ROTATE`: degrees clockwise since the last report.
    pub value: f32,
    /// Position of the mouse cursor in the window's content area, logical px.
    pub position: [f32; 2],
}

/// Platform facts for `CAPABILITIES` (spec 04.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformInfo {
    /// Value of enum `Platform`.
    pub platform: u32,
    /// Feature bits 0 to 63.
    pub features: u64,
    /// The backend reports its displays ([`PlatformEvent::Monitors`]).
    pub monitors: bool,
}

/// Why no platform backend could be created (`STRATA_E_PLATFORM`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformUnavailable;

/// A windowing backend. Used only on the UI thread.
pub trait Backend: std::fmt::Debug {
    /// Facts for `CAPABILITIES`.
    fn info(&self) -> PlatformInfo;
    /// A waker for other threads.
    fn waker(&self) -> Waker;
    /// Queues a window operation; it takes effect in the next [`Backend::pump`].
    fn apply(&mut self, op: WindowOp);
    /// Runs queued operations and OS events, waiting at most `timeout` (None = until woken or
    /// an event arrives), and appends what happened to `out`.
    fn pump(&mut self, timeout: Option<Duration>, out: &mut Vec<PlatformEvent>);
    /// Shows a rendered frame in a window. Backends without a screen ignore it.
    fn present(&mut self, window: u32, frame: Frame) {
        let _ = (window, frame);
    }
}

/// The headless backend: windows exist only as data (spec 27.1).
pub fn headless() -> Box<dyn Backend> {
    Box::new(headless::Headless::new())
}

/// The backend for `STRATA_INIT_EMBEDDED` (spec 19.1): no event loop of its own; windows draw
/// on the host's surfaces (spec 19.4: Win32 so far, other kinds stay data), and
/// `CAPABILITIES` names the real operating system.
pub fn embedded() -> Box<dyn Backend> {
    Box::new(headless::Headless::embedded())
}

/// The native backend of this platform.
///
/// # Errors
///
/// [`PlatformUnavailable`] when no display connection or event loop can be created.
pub fn native() -> Result<Box<dyn Backend>, PlatformUnavailable> {
    #[cfg(not(target_family = "wasm"))]
    {
        desktop::Desktop::new().map(|d| Box::new(d) as Box<dyn Backend>)
    }
    #[cfg(target_family = "wasm")]
    {
        Err(PlatformUnavailable)
    }
}
