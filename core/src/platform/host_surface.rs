//! Frames on a host's surface (spec 19.4): an embedded window draws into the native child
//! surface the host passed in `host_surface`, through softbuffer. Today Win32 windows; other
//! surface kinds stay data only (docs/implementation-status.md).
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
pub(super) struct HostSurface(softbuffer::Surface<Host, Host>);

impl std::fmt::Debug for HostSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostSurface")
    }
}

impl HostSurface {
    /// Attaches to the surface of a `SurfaceHandle` (spec 04.4); `None` for kinds not
    /// supported here or a surface softbuffer cannot use.
    pub(super) fn attach(kind: u32, handle0: u64, _handle1: u64) -> Option<Self> {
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
        softbuffer::Surface::new(&context, host).ok().map(Self)
    }

    /// Shows a frame (spec 19.4).
    pub(super) fn present(&mut self, frame: &Frame) {
        let (Some(w), Some(h)) = (
            std::num::NonZeroU32::new(u32::from(frame.width)),
            std::num::NonZeroU32::new(u32::from(frame.height)),
        ) else {
            return;
        };
        if self.0.resize(w, h).is_err() {
            return;
        }
        let Ok(mut buffer) = self.0.buffer_mut() else {
            return;
        };
        for (dst, px) in buffer.iter_mut().zip(frame.premultiplied().chunks_exact(4)) {
            *dst = (u32::from(px[0]) << 16) | (u32::from(px[1]) << 8) | u32::from(px[2]);
        }
        let _ = buffer.present();
    }
}
