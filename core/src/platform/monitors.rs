//! Displays (spec 04.4 `MonitorList`, query `monitors`, event `MONITORS_CHANGED`).

/// One display as the platform reports it, in logical px of desktop coordinates.
///
/// Desktop coordinates (spec 16) follow the platform: each display's `bounds` and
/// `work_area` are its physical rectangle divided by its own `scale`, and a window's
/// position is its physical position divided by the window's scale (that of the display it
/// is on). With displays of different scale the logical rectangles can therefore overlap or
/// leave gaps, so a point names a display only together with the display it was measured
/// on: the platform reports each window's display (`PlatformEvent::DisplayChanged`), and a
/// restore places the window in physical px of its target display.
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// Stable while the display stays connected; derived from its name.
    pub id: u32,
    /// x, y, width, height.
    pub bounds: [f32; 4],
    /// The bounds without taskbar, dock and panels.
    pub work_area: [f32; 4],
    /// Scale factor.
    pub scale: f32,
    /// Refresh rate in Hz, 0 when unknown.
    pub refresh_hz: f32,
    /// The primary display.
    pub primary: bool,
    /// The name the system gives it.
    pub name: String,
}

/// The display headless windows live on (spec 27.1): one deterministic full HD display.
pub fn headless() -> Vec<Monitor> {
    vec![Monitor {
        id: 1,
        bounds: [0.0, 0.0, 1920.0, 1080.0],
        work_area: [0.0, 0.0, 1920.0, 1080.0],
        scale: 1.0,
        refresh_hz: 60.0,
        primary: true,
        name: "Headless".to_owned(),
    }]
}

/// An ID for a display from its name; equal names get the next free ID. Never 0.
pub fn id_for(name: &str, taken: &[u32]) -> u32 {
    // FNV-1a: the same name gives the same ID in every run
    let mut hash: u32 = 0x811C_9DC5;
    for byte in name.bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    let mut id = hash.max(1);
    while taken.contains(&id) {
        id = id.wrapping_add(1).max(1);
    }
    id
}

/// The work area of the display `handle` names (Win32 `HMONITOR`), in physical px.
#[cfg(target_os = "windows")]
#[expect(
    unsafe_code,
    reason = "N5: platform is one of the two places where unsafe is allowed"
)]
pub(super) fn work_area(handle: isize) -> Option<[i32; 4]> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).ok()?,
        ..MONITORINFO::default()
    };
    // SAFETY: `info` is a local MONITORINFO with cbSize set; an invalid handle only fails.
    let ok = unsafe { GetMonitorInfoW(HMONITOR(handle as *mut _), &raw mut info) };
    ok.as_bool().then(|| {
        let r = info.rcWork;
        [r.left, r.top, r.right - r.left, r.bottom - r.top]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_distinct_and_never_zero() {
        let a = id_for(r"\\.\DISPLAY1", &[]);
        assert_eq!(a, id_for(r"\\.\DISPLAY1", &[]));
        assert_ne!(a, 0);
        let b = id_for(r"\\.\DISPLAY1", &[a]);
        assert_ne!(a, b);
        assert_ne!(id_for("", &[]), 0);
    }
}
