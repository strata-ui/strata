//! System materials on the platform (spec 17.2): which `Backdrop` values the system shows
//! and putting one behind a native window. Windows 11 build 22621 and later have the DWM
//! system backdrop; everywhere else only `none` is offered and the kernel draws the opaque
//! fallback.

use crate::schema::enums::backdrop;

/// The first Windows build with `DWMWA_SYSTEMBACKDROP_TYPE` (Windows 11 22H2).
#[cfg(target_os = "windows")]
const FIRST_BUILD: u32 = 22_621;

/// Bit n = value n of enum `Backdrop` is shown as a system material (`CAPABILITIES`).
pub(super) fn offered() -> u32 {
    #[cfg(target_os = "windows")]
    if windows_impl::build() >= FIRST_BUILD {
        // `glass` shows as `acrylic` and `sidebar` as Mica Alt (spec 17.2 table)
        return [
            backdrop::NONE,
            backdrop::MICA,
            backdrop::MICA_ALT,
            backdrop::ACRYLIC,
            backdrop::SIDEBAR,
            backdrop::GLASS,
        ]
        .into_iter()
        .fold(0, |mask, b| mask | (1 << b));
    }
    1 << backdrop::NONE
}

#[cfg(target_os = "windows")]
pub(super) use windows_impl::apply;

#[cfg(target_os = "windows")]
#[expect(
    unsafe_code,
    reason = "N5: platform is one of the two places where unsafe is allowed"
)]
mod windows_impl {
    use windows::Win32::Foundation::{ERROR_SUCCESS, HWND};
    use windows::Win32::Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWMSBT_AUTO, DWMSBT_MAINWINDOW, DWMSBT_TABBEDWINDOW,
        DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::Win32::UI::Controls::MARGINS;
    use windows::core::{BOOL, w};

    use crate::schema::enums::backdrop;

    /// The Windows build number (`CurrentBuildNumber`), 0 when it cannot be read.
    /// `GetVersionEx` would report Windows 8 to an executable without a manifest.
    pub(super) fn build() -> u32 {
        let mut text = [0u16; 16];
        let mut size = u32::try_from(size_of_val(&text)).unwrap_or(0);
        // SAFETY: the key and value names are static wide strings; `text` is a local buffer
        // whose size in bytes `size` gives, and the call writes at most that many.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
                w!("CurrentBuildNumber"),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&raw mut size),
            )
        };
        if status != ERROR_SUCCESS {
            return 0;
        }
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        String::from_utf16_lossy(&text[..end]).parse().unwrap_or(0)
    }

    /// The DWM backdrop for a `Backdrop` value (spec 17.2 table).
    fn system_backdrop(value: u32) -> DWM_SYSTEMBACKDROP_TYPE {
        match value {
            backdrop::MICA => DWMSBT_MAINWINDOW,
            backdrop::MICA_ALT | backdrop::SIDEBAR => DWMSBT_TABBEDWINDOW,
            backdrop::ACRYLIC | backdrop::GLASS => DWMSBT_TRANSIENTWINDOW,
            _ => DWMSBT_AUTO,
        }
    }

    /// Puts material `value` (enum `Backdrop`; `none` takes it away) behind window `hwnd`,
    /// light or dark. With a material the frame reaches over the whole client area, so the
    /// material shows wherever the presented pixels are transparent.
    pub(in crate::platform) fn apply(hwnd: isize, value: u32, dark: bool) {
        let hwnd = HWND(hwnd as *mut std::ffi::c_void);
        let inset = if value == backdrop::NONE { 0 } else { -1 };
        let margins = MARGINS {
            cxLeftWidth: inset,
            cxRightWidth: inset,
            cyTopHeight: inset,
            cyBottomHeight: inset,
        };
        // SAFETY: `hwnd` is a live window of this thread; `margins` is a local the call
        // only reads.
        let _ = unsafe { DwmExtendFrameIntoClientArea(hwnd, &raw const margins) };
        let dark = BOOL::from(dark);
        // SAFETY: the attribute takes a BOOL; the pointer and size are those of a local.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                u32::try_from(size_of::<BOOL>()).unwrap_or(0),
            )
        };
        let kind = system_backdrop(value);
        // SAFETY: the attribute takes a DWM_SYSTEMBACKDROP_TYPE; the pointer and size are
        // those of a local. Builds before 22621 refuse the attribute, which changes nothing.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&raw const kind).cast(),
                u32::try_from(size_of::<DWM_SYSTEMBACKDROP_TYPE>()).unwrap_or(0),
            )
        };
    }
}
