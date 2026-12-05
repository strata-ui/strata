//! System values of spec 17.1: what `SYSTEM_SETTINGS` reports (spec 04.4) and where the
//! platform reads them. Headless and embedded contexts keep the fixed values of
//! [`SystemSettings::default`], so tests stay reproducible.

use crate::schema::enums::{color_scheme, contrast};

/// The system settings of spec 04.4 `SystemSettings`; enum values are schema constants.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemSettings {
    /// Enum `ColorScheme`.
    pub color_scheme: u32,
    /// The system accent color, straight RGBA.
    pub accent: [f32; 4],
    /// The selection color, straight RGBA.
    pub highlight: [f32; 4],
    /// Enum `Contrast`.
    pub contrast: u32,
    /// "Reduce motion" (Windows: "Animation effects" off).
    pub reduce_motion: bool,
    /// "Reduce transparency" (Windows: "Transparency effects" off).
    pub reduce_transparency: bool,
    /// Text scaling; 1.0 is the default size.
    pub text_scale: f32,
    /// Caret blink interval in ms; 0 = steady.
    pub caret_blink_ms: u32,
    /// Longest time between the clicks of a double click, in ms.
    pub double_click_ms: u32,
    /// Farthest a later click of a double click may lie from the first, in logical px
    /// (Windows: half the larger side of the `SM_CXDOUBLECLK` by `SM_CYDOUBLECLK` rectangle,
    /// which is centred on the first click).
    pub double_click_distance: f32,
    /// Scrollbars overlay the content and hide when idle.
    pub overlay_scrollbars: bool,
    /// BCP 47 locale.
    pub locale: String,
    /// The UI font family.
    pub ui_font_family: String,
    /// The UI font size in logical px.
    pub ui_font_size: f32,
}

impl Default for SystemSettings {
    /// The fixed values headless contexts report.
    fn default() -> Self {
        Self {
            color_scheme: color_scheme::LIGHT,
            accent: crate::resource::style::SYSTEM_ACCENT,
            highlight: [0.0, 0.47, 0.84, 0.35],
            contrast: contrast::NORMAL,
            reduce_motion: false,
            reduce_transparency: false,
            text_scale: 1.0,
            caret_blink_ms: 530,
            double_click_ms: 500,
            double_click_distance: 4.0,
            overlay_scrollbars: false,
            locale: "en-US".to_owned(),
            ui_font_family: "Inter".to_owned(),
            ui_font_size: 14.0,
        }
    }
}

/// Lowest and highest text scale the core applies (Windows "Text size" goes to 225 %).
pub const TEXT_SCALE_RANGE: (f32, f32) = (0.5, 4.0);

impl SystemSettings {
    /// The text scale within [`TEXT_SCALE_RANGE`]; anything not finite is 1.
    pub fn clamped_text_scale(&self) -> f32 {
        if self.text_scale.is_finite() {
            self.text_scale
                .clamp(TEXT_SCALE_RANGE.0, TEXT_SCALE_RANGE.1)
        } else {
            1.0
        }
    }
}

/// The system's current values (the fixed ones where the platform has no code yet).
pub(super) fn read() -> SystemSettings {
    #[cfg(target_os = "windows")]
    {
        windows_impl::read()
    }
    #[cfg(not(target_os = "windows"))]
    {
        SystemSettings::default()
    }
}

/// Starts listening for setting changes on this (UI) thread; `wake` runs when one arrives,
/// then [`take_changed`] answers true once.
pub(super) fn watch(wake: super::Waker) {
    #[cfg(target_os = "windows")]
    windows_impl::watch(wake);
    #[cfg(not(target_os = "windows"))]
    let _ = wake;
}

/// Stops waking the context that called [`watch`].
pub(super) fn unwatch() {
    #[cfg(target_os = "windows")]
    windows_impl::unwatch();
}

/// Whether the system announced a setting change since the last call.
pub(super) fn take_changed() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows_impl::take_changed()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

#[cfg(target_os = "windows")]
#[expect(
    unsafe_code,
    reason = "N5: platform is one of the two places where unsafe is allowed"
)]
mod windows_impl {
    use std::cell::{Cell, RefCell};

    use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{COLOR_HIGHLIGHT, COLOR_WINDOW, GetSysColor};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, GetCaretBlinkTime, GetSystemMetrics, RegisterClassW,
        SM_CXDOUBLECLK, SM_CYDOUBLECLK, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WINDOW_EX_STYLE,
        WM_DWMCOLORIZATIONCOLORCHANGED, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_THEMECHANGED,
        WNDCLASSW, WS_POPUP,
    };
    use windows::core::{BOOL, PCWSTR, w};

    use super::{SystemSettings, TEXT_SCALE_RANGE};
    use crate::platform::Waker;
    use crate::schema::enums::{color_scheme, contrast};

    const PERSONALIZE: PCWSTR =
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");

    thread_local! {
        /// The hidden window that hears setting broadcasts, made once per thread.
        static WINDOW: Cell<Option<HWND>> = const { Cell::new(None) };
        /// A broadcast arrived since the last look.
        static CHANGED: Cell<bool> = const { Cell::new(false) };
        /// Wakes the context's event loop after a broadcast.
        static WAKE: RefCell<Option<Waker>> = const { RefCell::new(None) };
    }

    /// A `REG_DWORD` value under `HKEY_CURRENT_USER`, `None` when missing.
    fn dword(key: PCWSTR, value: PCWSTR) -> Option<u32> {
        let mut data = 0u32;
        let mut size = 4u32;
        // SAFETY: `key` and `value` are static wide strings; `data` and `size` are locals
        // the call writes, and `size` says that `data` holds four bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                value,
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut data).cast()),
                Some(&raw mut size),
            )
        };
        (status == ERROR_SUCCESS).then_some(data)
    }

    /// A `COLORREF` (`0x00BBGGRR`) or a DWM color (`0xAABBGGRR`) as RGB with alpha `alpha`.
    fn rgb(color: u32, alpha: f32) -> [f32; 4] {
        let channel =
            |shift: u32| f32::from(u8::try_from((color >> shift) & 0xFF).unwrap_or(0)) / 255.0;
        [channel(0), channel(8), channel(16), alpha]
    }

    fn high_contrast() -> bool {
        let mut hc = HIGHCONTRASTW {
            cbSize: u32::try_from(size_of::<HIGHCONTRASTW>()).unwrap_or(0),
            ..HIGHCONTRASTW::default()
        };
        // SAFETY: `hc` is a local `HIGHCONTRASTW` with its size set, as the action wants.
        let read = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                hc.cbSize,
                Some((&raw mut hc).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        read.is_ok() && hc.dwFlags.contains(HCF_HIGHCONTRASTON)
    }

    /// "Animation effects" (client area animations) are on.
    fn animations_on() -> bool {
        let mut on = BOOL(1);
        // SAFETY: `on` is a local BOOL, the type this action writes.
        let read = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut on).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        read.is_err() || on.as_bool()
    }

    pub(super) fn read() -> SystemSettings {
        let mut s = SystemSettings::default();
        let hc = high_contrast();
        if hc {
            s.contrast = contrast::SYSTEM_HIGH_CONTRAST;
            // the high contrast theme decides light or dark through its window color
            // SAFETY: a valid system color index; no pointers.
            let window = rgb(unsafe { GetSysColor(COLOR_WINDOW) }, 1.0);
            let luma = 0.2126 * window[0] + 0.7152 * window[1] + 0.0722 * window[2];
            if luma < 0.5 {
                s.color_scheme = color_scheme::DARK;
            }
        } else if dword(PERSONALIZE, w!("AppsUseLightTheme")) == Some(0) {
            s.color_scheme = color_scheme::DARK;
        }
        if let Some(accent) = dword(w!("Software\\Microsoft\\Windows\\DWM"), w!("AccentColor")) {
            s.accent = rgb(accent, 1.0);
        }
        // SAFETY: a valid system color index; no pointers.
        let highlight = unsafe { GetSysColor(COLOR_HIGHLIGHT) };
        s.highlight = rgb(highlight, s.highlight[3]);
        s.reduce_motion = !animations_on();
        s.reduce_transparency = dword(PERSONALIZE, w!("EnableTransparency")) == Some(0);
        if let Some(percent) = dword(
            w!("Software\\Microsoft\\Accessibility"),
            w!("TextScaleFactor"),
        ) {
            #[expect(clippy::cast_precision_loss, reason = "percentages are small")]
            let scale = percent as f32 / 100.0;
            s.text_scale = scale.clamp(TEXT_SCALE_RANGE.0, TEXT_SCALE_RANGE.1);
        }
        // SAFETY: no arguments.
        let blink = unsafe { GetCaretBlinkTime() };
        // INFINITE: the caret does not blink; 0: the call failed
        s.caret_blink_ms = match blink {
            u32::MAX => 0,
            0 => s.caret_blink_ms,
            ms => ms,
        };
        // SAFETY: no arguments.
        let double = unsafe { GetDoubleClickTime() };
        if double > 0 {
            s.double_click_ms = double;
        }
        // SAFETY: a valid metric index; no pointers.
        let width = unsafe { GetSystemMetrics(SM_CXDOUBLECLK) };
        // SAFETY: a valid metric index; no pointers.
        let height = unsafe { GetSystemMetrics(SM_CYDOUBLECLK) };
        // SAFETY: no arguments.
        let dpi = unsafe { GetDpiForSystem() };
        let side = width.max(height);
        if side > 0 && dpi > 0 {
            // the rectangle is centred on the first click: half a side away still counts
            #[expect(clippy::cast_precision_loss, reason = "metrics and DPI are small")]
            let logical = side as f32 / 2.0 * 96.0 / dpi as f32;
            s.double_click_distance = logical;
        }
        s.overlay_scrollbars =
            dword(w!("Control Panel\\Accessibility"), w!("DynamicScrollbars")) == Some(1);
        s
    }

    /// The hidden window's messages: the broadcasts after a setting changed.
    extern "system" fn window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if matches!(
            msg,
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED
        ) {
            CHANGED.set(true);
            // clone out of the cell: the waker never runs while it is borrowed
            let wake = WAKE.with(|cell| cell.try_borrow().ok().and_then(|w| w.clone()));
            if let Some(wake) = wake {
                wake();
            }
        }
        // SAFETY: the default handling of a message to this window.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub(super) fn watch(wake: Waker) {
        WAKE.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = Some(wake);
            }
        });
        if WINDOW.get().is_some() {
            return;
        }
        // SAFETY: the module handle of this process; nothing is freed.
        let Ok(instance) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("StrataSettings"),
            ..WNDCLASSW::default()
        };
        // SAFETY: `class` is filled and its strings are static; registering twice (another
        // thread) fails harmlessly and the class still exists.
        let _ = unsafe { RegisterClassW(&raw const class) };
        // SAFETY: a hidden top-level window of the registered class: top-level, because
        // only those hear `WM_SETTINGCHANGE`; never shown.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("StrataSettings"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )
        };
        if let Ok(hwnd) = hwnd {
            WINDOW.set(Some(hwnd));
        }
    }

    pub(super) fn unwatch() {
        WAKE.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = None;
            }
        });
        CHANGED.set(false);
    }

    pub(super) fn take_changed() -> bool {
        CHANGED.replace(false)
    }
}
