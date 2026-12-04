//! Frames on a host's surface (spec 19.4): an embedded window draws into the native child
//! surface the host passed in `host_surface`, through softbuffer. Today Win32 windows; other
//! surface kinds stay data only (docs/implementation-status.md). On Windows the semantics tree
//! goes to UI Automation through the same child window (spec 19.5).
#![expect(
    unsafe_code,
    reason = "N5: platform is one of the two places where unsafe is allowed"
)]

use std::num::NonZeroIsize;

use winit::raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, Win32WindowHandle, WindowHandle, WindowsDisplayHandle,
};

use crate::render::Frame;
use crate::schema::enums::surface_kind;

/// The raw handles of a host surface.
#[derive(Clone, Copy, Debug)]
pub(super) struct Host {
    window: RawWindowHandle,
    display: RawDisplayHandle,
}

impl HasWindowHandle for Host {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the host keeps its surface alive while the window is attached to it
        // (spec 19.1 step 5: it destroys the window node before the surface; a close
        // alone keeps the attachment); the backend drops this surface on detach and on
        // destroy. softbuffer releases the window's DC on its own thread afterwards, which
        // Win32 tolerates for a window already gone.
        Ok(unsafe { WindowHandle::borrow_raw(self.window) })
    }
}

impl HasDisplayHandle for Host {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        // SAFETY: the Windows display handle carries no pointer; it is valid for as long as
        // the process runs.
        Ok(unsafe { DisplayHandle::borrow_raw(self.display) })
    }
}

/// A host surface frames are shown on.
pub(super) struct HostSurface {
    surface: softbuffer::Surface<Host, Host>,
    #[cfg(target_os = "windows")]
    a11y: Option<Uia>,
}

/// UI Automation on the host's child window: AccessKit subclasses it and answers
/// `WM_GETOBJECT` (spec 19.5: "the platform takes care of this" for native child windows).
#[cfg(target_os = "windows")]
struct Uia {
    adapter: accesskit_windows::SubclassingAdapter,
    latest: super::a11y_bridge::Latest,
}

/// Where actions of assistive technology go (spec 18.3).
pub(super) struct A11ySink {
    pub(super) window: u32,
    pub(super) queue: super::a11y_bridge::Requests,
    pub(super) waker: super::Waker,
}

impl std::fmt::Debug for HostSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostSurface")
    }
}

impl HostSurface {
    /// Attaches to the surface of a `SurfaceHandle` (spec 04.4); `None` for kinds not
    /// supported here or a surface softbuffer cannot use.
    pub(super) fn attach(kind: u32, handle0: u64, _handle1: u64, sink: A11ySink) -> Option<Self> {
        let host = match kind {
            surface_kind::WIN32_HWND if cfg!(target_os = "windows") => {
                // the handle's bits: Win64 handles are sign-extended 32-bit values, and a
                // 32-bit target keeps the low half
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_possible_wrap,
                    reason = "an HWND is the bit pattern of a pointer-sized value"
                )]
                let raw = handle0 as usize as isize;
                let hwnd = NonZeroIsize::new(raw)?;
                Host {
                    window: RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)),
                    display: RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
                }
            }
            _ => return None,
        };
        let context = softbuffer::Context::new(host).ok()?;
        let surface = softbuffer::Surface::new(&context, host).ok()?;
        #[cfg(target_os = "windows")]
        let a11y = uia(host, sink);
        #[cfg(not(target_os = "windows"))]
        drop(sink);
        Some(Self {
            surface,
            #[cfg(target_os = "windows")]
            a11y,
        })
    }

    /// A new semantics tree of the window (spec 18.4).
    pub(super) fn semantics(&mut self, tree: &crate::a11y::SemTree) {
        #[cfg(target_os = "windows")]
        if let Some(uia) = self.a11y.as_mut() {
            let update = super::a11y_bridge::update(tree, f64::from(tree.scale));
            *uia.latest
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(update.clone());
            if let Some(events) = uia.adapter.update_if_active(|| update) {
                events.raise();
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = tree;
    }

    /// Shows a frame (spec 19.4).
    pub(super) fn present(&mut self, frame: &Frame) {
        let (Some(w), Some(h)) = (
            std::num::NonZeroU32::new(u32::from(frame.width)),
            std::num::NonZeroU32::new(u32::from(frame.height)),
        ) else {
            return;
        };
        if self.surface.resize(w, h).is_err() {
            return;
        }
        let Ok(mut buffer) = self.surface.buffer_mut() else {
            return;
        };
        for (dst, px) in buffer.iter_mut().zip(frame.premultiplied().chunks_exact(4)) {
            *dst = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
        }
        let _ = buffer.present();
    }
}

/// AccessKit on the host's window. AccessKit wants a window that is not visible yet, so that
/// no client has asked it for its provider before; a host shows its surface before the core
/// attaches (the show itself attaches), so a visible child window is hidden for the moment it
/// takes to subclass it. Nothing has been drawn on it yet, so nothing flickers.
#[cfg(target_os = "windows")]
fn uia(host: Host, sink: A11ySink) -> Option<Uia> {
    use super::a11y_bridge::{Actions, Activation, Latest};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsWindowVisible, SW_HIDE, SW_SHOWNA, ShowWindow,
    };

    let RawWindowHandle::Win32(handle) = host.window else {
        return None;
    };
    let hwnd = HWND(handle.hwnd.get() as *mut std::ffi::c_void);
    // SAFETY: IsWindowVisible and ShowWindow accept any handle value, including one of a
    // window already gone (they fail then); the core runs on the thread that owns the host's
    // windows (spec 19.1: the host calls strata_frame on its UI thread), so ShowWindow sends
    // no message to a thread that might be waiting for this one.
    let shown = unsafe { IsWindowVisible(hwnd) }.as_bool();
    if shown {
        // SAFETY: see above
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
    }
    // SAFETY: see above
    if unsafe { IsWindowVisible(hwnd) }.as_bool() {
        // AccessKit would panic on a window that stays visible
        return None;
    }
    let latest = Latest::default();
    let adapter = accesskit_windows::SubclassingAdapter::new(
        hwnd,
        Activation(std::sync::Arc::clone(&latest)),
        Actions {
            window: sink.window,
            queue: sink.queue,
            waker: sink.waker,
        },
    );
    if shown {
        // SAFETY: see above; SW_SHOWNA shows the window again without activating it
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNA) };
    }
    Some(Uia { adapter, latest })
}
