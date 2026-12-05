//! Drag and drop with other apps (spec 13.5 "With the system") on Windows: an OLE drop target
//! on every native window turns drags from other apps (files from Explorer, text, links) into
//! [`PlatformEvent::SystemDrag`] reports, and answers the other app with the effect the kernel
//! last reported for the target under the pointer ([`super::WindowRequest::DropEffect`]).
//! Dragging out of the app is not implemented yet (docs/implementation-status.md).
//!
//! The answer is never `move`: a target with `drop_effect` `move` answers `copy`. The kernel
//! decides the drop one frame after OLE's `Drop` returns, and a source that moves deletes its
//! data as soon as it hears `move` (Explorer deletes the files whose paths the app only gets
//! then). A drop the kernel turns down at that point (the target went away) must not have
//! cost the source its data.
//!
//! OLE calls the drop target on the UI thread while the event loop dispatches messages, so
//! the reports go into a queue the next pump hands on. The data comes from another app and is
//! untrusted (spec 26.1): each format is capped at `MAX_CLIPBOARD` bytes after conversion,
//! like clipboard reads.

use std::cell::RefCell;
use std::rc::Rc;

use super::PlatformEvent;

/// Drag reports of every window until the next pump.
pub(super) type Queue = Rc<RefCell<Vec<PlatformEvent>>>;

pub(super) use windows_impl::{Registration, register};

#[expect(
    unsafe_code,
    reason = "N5: platform is one of the two places where unsafe is allowed"
)]
mod windows_impl {
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::rc::Rc;

    use windows::Win32::Foundation::{
        E_NOINTERFACE, E_POINTER, HGLOBAL, HWND, POINT, POINTL, S_OK,
    };
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::System::Com::{
        DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL,
    };
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::{
        CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
        IDropTarget, IDropTarget_Vtbl, OleInitialize, RegisterDragDrop, ReleaseStgMedium,
        RevokeDragDrop,
    };
    use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
    use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, w};

    use super::Queue;
    use crate::parser::formats::encode_string_list;
    use crate::platform::clipboard::{ClipItem, MAX_CLIPBOARD};
    use crate::platform::{PlatformEvent, SystemDrag, Waker};
    use crate::schema::enums::{clipboard_format, drop_effect};

    /// The most files one drag reports; a longer list is cut there.
    const MAX_FILES: u32 = 1 << 16;

    thread_local! {
        /// Whether OLE is initialized on this thread; it stays so for the thread's life.
        static OLE: Cell<bool> = const { Cell::new(false) };
    }

    /// The drop target of window `window`; revoked when dropped, before the window goes.
    #[derive(Debug)]
    pub(in crate::platform) struct Registration {
        hwnd: HWND,
        /// Enum `DropEffect` of what lies under the pointer, as the kernel last reported it.
        effect: Rc<Cell<u32>>,
    }

    impl Registration {
        /// What a drop does now (enum `DropEffect`), from the kernel.
        pub(in crate::platform) fn set_effect(&self, effect: u32) {
            self.effect.set(effect);
        }
    }

    impl Drop for Registration {
        fn drop(&mut self) {
            // SAFETY: the window registered by `register` on this thread; revoking twice or
            // after the window is gone fails harmlessly.
            let _ = unsafe { RevokeDragDrop(self.hwnd) };
        }
    }

    /// OLE on this thread (drag and drop needs the single-threaded OLE apartment); false
    /// when the thread is already in another apartment.
    fn ole() -> bool {
        OLE.with(|ready| {
            // SAFETY: the reserved argument is null; OLE counts the calls per thread and
            // stays initialized for the thread's life.
            if !ready.get() && unsafe { OleInitialize(None) }.is_ok() {
                ready.set(true);
            }
            ready.get()
        })
    }

    /// Makes window `hwnd` (node `window`) a drop target for other apps; its reports go to
    /// `queue` and `wake` wakes the loop. `None` when OLE refuses.
    pub(in crate::platform) fn register(
        hwnd: isize,
        window: u32,
        queue: &Queue,
        wake: Waker,
    ) -> Option<Registration> {
        if !ole() {
            return None;
        }
        let hwnd = HWND(hwnd as *mut c_void);
        let effect = Rc::new(Cell::new(drop_effect::NONE));
        let raw = Box::into_raw(Box::new(Target {
            vtbl: &VTBL,
            refs: Cell::new(1),
            window,
            hwnd,
            queue: Rc::clone(queue),
            wake,
            effect: Rc::clone(&effect),
            allowed: Cell::new(DROPEFFECT_NONE),
            at: Cell::new(None),
        }));
        // SAFETY: `raw` is a `Target` with one reference, which `target` now owns and
        // releases when it goes out of scope.
        let target = unsafe { IDropTarget::from_raw(raw.cast::<c_void>()) };
        // SAFETY: a window of this thread; OLE keeps its own reference until revoked.
        unsafe { RegisterDragDrop(hwnd, &target) }.ok()?;
        Some(Registration { hwnd, effect })
    }

    /// The COM object: the vtable first, as COM expects, then the state.
    #[repr(C)]
    struct Target {
        vtbl: &'static IDropTarget_Vtbl,
        refs: Cell<u32>,
        window: u32,
        hwnd: HWND,
        queue: Queue,
        wake: Waker,
        effect: Rc<Cell<u32>>,
        /// The effects the other app allows, as it said last.
        allowed: Cell<DROPEFFECT>,
        /// The last position reported, so a drag that rests reports no movement.
        at: Cell<Option<[f32; 2]>>,
    }

    static VTBL: IDropTarget_Vtbl = IDropTarget_Vtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: query_interface,
            AddRef: add_ref,
            Release: release,
        },
        DragEnter: drag_enter,
        DragOver: drag_over,
        DragLeave: drag_leave,
        Drop: drop_data,
    };

    impl Target {
        fn report(&self, drag: SystemDrag) {
            // OLE never calls in while the pump hands the queue on; if it ever did, the report
            // is lost rather than the thread
            if let Ok(mut queue) = self.queue.try_borrow_mut() {
                queue.push(PlatformEvent::SystemDrag(self.window, drag));
            }
            (self.wake)();
        }

        /// A screen point in the window's content area, logical px.
        fn local(&self, pt: POINTL) -> [f32; 2] {
            let mut p = POINT { x: pt.x, y: pt.y };
            // SAFETY: a window of this thread and a valid point; on failure `p` stays.
            let _ = unsafe { ScreenToClient(self.hwnd, &raw mut p) };
            // SAFETY: any window handle; 0 for an invalid one.
            let dpi = unsafe { GetDpiForWindow(self.hwnd) };
            let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 };
            #[expect(clippy::cast_possible_truncation, reason = "window coordinates")]
            let at = [p.x, p.y].map(|v| (f64::from(v) / scale) as f32);
            at
        }

        /// Writes the answer to the other app: the kernel's effect if it allows it, `copy` for
        /// `move` (module docs).
        fn answer(&self, out: *mut DROPEFFECT) {
            let wanted = match self.effect.get() {
                drop_effect::COPY | drop_effect::MOVE => DROPEFFECT_COPY,
                drop_effect::LINK => DROPEFFECT_LINK,
                _ => DROPEFFECT_NONE,
            };
            let effect = if self.allowed.get().contains(wanted) {
                wanted
            } else {
                DROPEFFECT_NONE
            };
            if !out.is_null() {
                // SAFETY: OLE passes a valid in-out pointer.
                unsafe { out.write(effect) };
            }
        }

        /// Takes the effects the other app allows from the in-out pointer.
        fn allow(&self, effects: *mut DROPEFFECT) {
            let allowed = if effects.is_null() {
                DROPEFFECT_NONE
            } else {
                // SAFETY: OLE passes a valid in-out pointer.
                unsafe { effects.read() }
            };
            self.allowed.set(allowed);
        }
    }

    /// The `Target` behind a COM `this` pointer.
    ///
    /// # Safety
    ///
    /// `this` comes from OLE calling a method of a live `Target`.
    unsafe fn target<'a>(this: *mut c_void) -> &'a Target {
        // SAFETY: the caller guarantees a live `Target`.
        unsafe { &*this.cast::<Target>() }
    }

    unsafe extern "system" fn query_interface(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if out.is_null() || iid.is_null() {
            return E_POINTER;
        }
        // SAFETY: COM passes a valid interface ID.
        let iid = unsafe { iid.read() };
        if iid == IUnknown::IID || iid == IDropTarget::IID {
            // SAFETY: `this` is a live `Target`; the new reference goes to the caller.
            unsafe { add_ref(this) };
            // SAFETY: a valid out pointer, checked above.
            unsafe { out.write(this) };
            S_OK
        } else {
            // SAFETY: a valid out pointer, checked above.
            unsafe { out.write(std::ptr::null_mut()) };
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: COM calls this on a live `Target`.
        let t = unsafe { target(this) };
        let refs = t.refs.get().saturating_add(1);
        t.refs.set(refs);
        refs
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: COM calls this on a live `Target`.
        let t = unsafe { target(this) };
        let refs = t.refs.get().saturating_sub(1);
        t.refs.set(refs);
        if refs == 0 {
            // SAFETY: the last reference is gone; the box made in `register` is freed once.
            drop(unsafe { Box::from_raw(this.cast::<Target>()) });
        }
        refs
    }

    unsafe extern "system" fn drag_enter(
        this: *mut c_void,
        data: *mut c_void,
        _keys: MODIFIERKEYS_FLAGS,
        pt: POINTL,
        effect: *mut DROPEFFECT,
    ) -> HRESULT {
        // SAFETY: OLE calls this on a live `Target`.
        let t = unsafe { target(this) };
        t.allow(effect);
        // a new drag: nothing takes it until the kernel says so
        t.effect.set(drop_effect::NONE);
        // SAFETY: OLE passes the drag's data object for the duration of the call.
        let items = unsafe { IDataObject::from_raw_borrowed(&data) }.map_or_else(Vec::new, read);
        let at = t.local(pt);
        t.at.set(Some(at));
        t.report(SystemDrag::Enter(at, items));
        t.answer(effect);
        S_OK
    }

    unsafe extern "system" fn drag_over(
        this: *mut c_void,
        _keys: MODIFIERKEYS_FLAGS,
        pt: POINTL,
        effect: *mut DROPEFFECT,
    ) -> HRESULT {
        // SAFETY: OLE calls this on a live `Target`.
        let t = unsafe { target(this) };
        t.allow(effect);
        let at = t.local(pt);
        // OLE also asks while the pointer rests
        if t.at.get() != Some(at) {
            t.at.set(Some(at));
            t.report(SystemDrag::Over(at));
        }
        t.answer(effect);
        S_OK
    }

    unsafe extern "system" fn drag_leave(this: *mut c_void) -> HRESULT {
        // SAFETY: OLE calls this on a live `Target`.
        let t = unsafe { target(this) };
        t.at.set(None);
        t.effect.set(drop_effect::NONE);
        t.report(SystemDrag::Leave);
        S_OK
    }

    unsafe extern "system" fn drop_data(
        this: *mut c_void,
        data: *mut c_void,
        _keys: MODIFIERKEYS_FLAGS,
        pt: POINTL,
        effect: *mut DROPEFFECT,
    ) -> HRESULT {
        // SAFETY: OLE calls this on a live `Target`.
        let t = unsafe { target(this) };
        t.allow(effect);
        // SAFETY: OLE passes the drag's data object for the duration of the call.
        let items = unsafe { IDataObject::from_raw_borrowed(&data) }.map_or_else(Vec::new, read);
        let at = t.local(pt);
        // the answer is what the kernel said during the drag; it decides the drop itself
        // in the next frame
        t.answer(effect);
        t.at.set(None);
        t.effect.set(drop_effect::NONE);
        t.report(SystemDrag::Drop(at, items));
        S_OK
    }

    /// The drag's data in the formats Strata knows: files (`CF_HDROP`), a link
    /// (`UniformResourceLocatorW`) and plain text (`CF_UNICODETEXT`).
    fn read(data: &IDataObject) -> Vec<ClipItem> {
        let mut out = Vec::new();
        let mut item = |format: u32, data: Vec<u8>| {
            out.push(ClipItem {
                format,
                mime: String::new(),
                data,
            });
        };
        if let Some(files) = files(data).and_then(|f| capped(encode_string_list(&f))) {
            item(clipboard_format::FILE_LIST, files);
        }
        // SAFETY: a static wide string; registering a known name returns its ID.
        let url = unsafe { RegisterClipboardFormatW(w!("UniformResourceLocatorW")) };
        if let Some(url) = u16::try_from(url)
            .ok()
            .and_then(|f| wide_text(data, f))
            .filter(|url| !url.is_empty())
            .and_then(|url| capped(encode_string_list(&[url])))
        {
            item(clipboard_format::URI_LIST, url);
        }
        if let Some(text) = wide_text(data, CF_UNICODETEXT.0).and_then(|t| capped(t.into_bytes())) {
            item(clipboard_format::TEXT, text);
        }
        out
    }

    /// `bytes` if they fit the string limit of spec 05.7, as clipboard reads.
    fn capped(bytes: Vec<u8>) -> Option<Vec<u8>> {
        (bytes.len() <= MAX_CLIPBOARD).then_some(bytes)
    }

    /// A storage medium from `GetData`, released when dropped.
    struct Medium(STGMEDIUM);

    impl Drop for Medium {
        fn drop(&mut self) {
            // SAFETY: a medium `GetData` handed over; released once.
            unsafe { ReleaseStgMedium(&raw mut self.0) };
        }
    }

    /// The data in clipboard format `format` as global memory.
    fn global(data: &IDataObject, format: u16) -> Option<(Medium, HGLOBAL)> {
        if format == 0 {
            return None;
        }
        let tymed = TYMED_HGLOBAL.0.cast_unsigned();
        let request = FORMATETC {
            cfFormat: format,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed,
        };
        // SAFETY: a valid request; the medium is ours and `Medium` releases it.
        let medium = Medium(unsafe { data.GetData(&raw const request) }.ok()?);
        if medium.0.tymed != tymed {
            return None;
        }
        // SAFETY: with `TYMED_HGLOBAL` the union holds `hGlobal`.
        let handle = unsafe { medium.0.u.hGlobal };
        Some((medium, handle))
    }

    /// NUL-terminated UTF-16 text in format `format`; `None` when absent or too large.
    fn wide_text(data: &IDataObject, format: u16) -> Option<String> {
        let (_medium, handle) = global(data, format)?;
        // SAFETY: the medium's global memory, alive while `_medium` is.
        let size = unsafe { GlobalSize(handle) };
        if size > MAX_CLIPBOARD.saturating_mul(2) {
            return None;
        }
        // SAFETY: locks the medium's memory; unlocked below.
        let ptr = unsafe { GlobalLock(handle) }.cast::<u16>();
        if ptr.is_null() {
            return None;
        }
        // SAFETY: the locked block holds `size` bytes at `ptr`; global memory is aligned
        // for u16, and the slice ends before the unlock.
        let units = unsafe { std::slice::from_raw_parts(ptr, size / 2) };
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(units.get(..end).unwrap_or_default());
        // SAFETY: locked above; the result only says whether locks remain.
        let _ = unsafe { GlobalUnlock(handle) };
        Some(text)
    }

    /// The paths of a `CF_HDROP`; `None` when absent or too large.
    fn files(data: &IDataObject) -> Option<Vec<String>> {
        let (_medium, handle) = global(data, CF_HDROP.0)?;
        let drop = HDROP(handle.0);
        // SAFETY: the medium's HDROP, alive while `_medium` is; u32::MAX asks for the count.
        let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
        let mut out = Vec::new();
        let mut total = 0usize;
        for i in 0..count.min(MAX_FILES) {
            // SAFETY: an index below the count; without a buffer it returns the length.
            let len = unsafe { DragQueryFileW(drop, i, None) } as usize;
            total = total.saturating_add(len);
            if total > MAX_CLIPBOARD / 2 {
                return None;
            }
            let mut name = vec![0u16; len + 1];
            // SAFETY: `name` holds the path and its NUL.
            let got = unsafe { DragQueryFileW(drop, i, Some(&mut name)) } as usize;
            out.push(String::from_utf16_lossy(
                name.get(..got.min(len)).unwrap_or_default(),
            ));
        }
        Some(out)
    }
}
