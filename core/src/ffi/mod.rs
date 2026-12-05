//! The C ABI (spec 02): argument conversion, version checks and panic catching only.
//!
//! The opaque `StrataContext*` handed to apps is the address of a static slot. Functions look
//! the context up through it, so a `strata_submit` racing with `strata_shutdown` sees either
//! the context or `STRATA_E_SHUT_DOWN`, never freed memory (spec 02.2).
#![expect(
    unsafe_code,
    reason = "N5: the C ABI is one of the two places where unsafe is allowed"
)]

use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

use crate::context::{Config, Context, Error};
use crate::schema::ABI_VERSION;

/// `StrataConfig` (spec 02.1).
#[repr(C)]
#[derive(Debug)]
pub struct StrataConfig {
    /// MUST be `sizeof(StrataConfig)`.
    pub struct_size: u32,
    /// MUST be `STRATA_ABI_VERSION`.
    pub abi_version: u32,
    /// `StrataInitFlags`.
    pub flags: u32,
    /// `StrataRenderer`.
    pub renderer: u32,
    /// UTF-8, required.
    pub app_id: *const c_char,
    /// UTF-8, required.
    pub app_name: *const c_char,
    /// UTF-8 or null.
    pub app_version: *const c_char,
    /// UTF-8 or null.
    pub resource_root: *const c_char,
    /// 0 = default.
    pub max_event_coalesce_ms: u32,
    /// MUST be 0.
    pub reserved: [u32; 7],
}

/// Opaque context type of the C header.
#[derive(Debug)]
pub struct StrataContext {
    _private: u8,
}

/// The one context of the process (spec 02.2) and the handle given out for it.
static SLOT: Mutex<Option<Context>> = Mutex::new(None);
static HANDLE: StrataContext = StrataContext { _private: 0 };

const OK: i32 = 0;

fn handle_ptr() -> *mut StrataContext {
    (&raw const HANDLE).cast_mut()
}

/// Runs `f` with panics caught (spec 02.4); a panic marks the context as broken and writes
/// the crash summary (spec 24.5).
fn guarded(f: impl FnOnce() -> Result<i32, Error>) -> i32 {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(code)) => code,
        Ok(Err(e)) => e.code(),
        Err(payload) => {
            if let Ok(slot) = SLOT.lock()
                && let Some(ctx) = slot.as_ref()
            {
                ctx.mark_broken(payload.as_ref());
            } else {
                // no context, or the panic poisoned the slot: a summary without a batch
                crate::log::crash(None, payload.as_ref());
            }
            Error::Internal.code()
        }
    }
}

fn context(ptr: *mut StrataContext) -> Result<Context, Error> {
    if ptr != handle_ptr() {
        return Err(Error::InvalidArgument);
    }
    let slot = SLOT.lock().map_err(|_| Error::Internal)?;
    slot.as_ref().cloned().ok_or(Error::ShutDown)
}

/// Copies an optional C string.
///
/// # Safety
///
/// `ptr` is null or points to a NUL-terminated string that stays valid during the call.
unsafe fn string(ptr: *const c_char) -> Result<Option<String>, Error> {
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: the caller guarantees a valid NUL-terminated string (spec 02.1).
    let text = unsafe { CStr::from_ptr(ptr) };
    text.to_str()
        .map(|s| Some(s.to_owned()))
        .map_err(|_| Error::InvalidArgument)
}

/// ABI version of the library (spec 02.2). Callable from any thread at any time.
#[unsafe(no_mangle)]
pub extern "C" fn strata_abi_version() -> u32 {
    ABI_VERSION
}

/// Creates the context (spec 02.2).
///
/// # Safety
///
/// `config` points to a valid `StrataConfig` and `out_context` to writable memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn strata_init(
    config: *const StrataConfig,
    out_context: *mut *mut StrataContext,
) -> i32 {
    guarded(|| {
        if config.is_null() || out_context.is_null() {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: checked for null; the caller guarantees a valid StrataConfig.
        let cfg = unsafe { &*config };
        if usize::try_from(cfg.struct_size).ok() != Some(size_of::<StrataConfig>()) {
            return Err(Error::InvalidArgument);
        }
        if cfg.abi_version != ABI_VERSION {
            return Err(Error::UnsupportedVersion);
        }
        if cfg.reserved != [0; 7] {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: the strings in StrataConfig are valid or null (spec 02.1).
        let app_id = unsafe { string(cfg.app_id) }?.ok_or(Error::InvalidArgument)?;
        // SAFETY: as above.
        let app_name = unsafe { string(cfg.app_name) }?.ok_or(Error::InvalidArgument)?;
        // SAFETY: as above.
        let app_version = unsafe { string(cfg.app_version) }?;
        // SAFETY: as above.
        let resource_root = unsafe { string(cfg.resource_root) }?;
        let config = Config {
            flags: cfg.flags,
            renderer: cfg.renderer,
            app_id,
            app_name,
            app_version,
            resource_root,
            max_event_coalesce_ms: cfg.max_event_coalesce_ms,
        };
        let mut slot = SLOT.lock().map_err(|_| Error::Internal)?;
        if slot.is_some() {
            return Err(Error::AlreadyInitialized);
        }
        *slot = Some(Context::new(&config)?);
        // SAFETY: checked for null; the caller provides writable memory.
        unsafe { out_context.write(handle_ptr()) };
        Ok(OK)
    })
}

/// Queues a command buffer (spec 02.2). Callable from any thread.
///
/// # Safety
///
/// `buffer` points to `length` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn strata_submit(
    context_ptr: *mut StrataContext,
    buffer: *const u8,
    length: usize,
) -> i32 {
    guarded(|| {
        let ctx = context(context_ptr)?;
        if buffer.is_null() {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: the caller guarantees `length` readable bytes; the core copies them before
        // returning (spec 02.2).
        let bytes = unsafe { std::slice::from_raw_parts(buffer, length) };
        ctx.submit(bytes).map(|()| OK)
    })
}

/// Runs a frame and writes events (spec 02.2). UI thread only.
///
/// # Safety
///
/// `events` points to `capacity` writable bytes and `written` to a writable `size_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn strata_frame(
    context_ptr: *mut StrataContext,
    timeout_ms: i32,
    events: *mut u8,
    capacity: usize,
    written: *mut usize,
) -> i32 {
    guarded(|| {
        let ctx = context(context_ptr)?;
        if events.is_null() || written.is_null() {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: the caller guarantees `capacity` writable bytes for the call's duration.
        let out = unsafe { std::slice::from_raw_parts_mut(events, capacity) };
        #[cfg(test)]
        tests::maybe_panic();
        let result = ctx.frame(timeout_ms, out)?;
        // SAFETY: checked for null; the caller provides a writable size_t.
        unsafe { written.write(result.written) };
        i32::try_from(result.events).map_err(|_| Error::Internal)
    })
}

/// Closes everything and destroys the context (spec 02.2). UI thread only.
#[unsafe(no_mangle)]
pub extern "C" fn strata_shutdown(context_ptr: *mut StrataContext) {
    let _ = guarded(|| {
        if context_ptr != handle_ptr() {
            return Err(Error::InvalidArgument);
        }
        let mut slot = SLOT.lock().map_err(|_| Error::Internal)?;
        if let Some(ctx) = slot.as_ref() {
            ctx.shutdown()?;
        }
        *slot = None;
        Ok(OK)
    });
}

#[cfg(test)]
mod tests;
