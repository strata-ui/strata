//! Platform services (spec 17.5): opening URIs, revealing files, message boxes, file
//! dialogs, taskbar progress and notifications. Dialogs run on a thread of their own, so the
//! frame loop keeps going; their result comes back as [`PlatformEvent::DialogResult`].
//!
//! Windows has native implementations; elsewhere URIs and files open through the desktop's
//! opener and dialogs answer `unsupported` until their platform code exists.

use std::sync::{Arc, Mutex, PoisonError};

use super::PlatformEvent;
use crate::schema::enums::query_status;

/// What a message box shows (spec 04.4 `MessageBoxSpec`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageBoxSpec {
    /// Title.
    pub title: String,
    /// The message.
    pub message: String,
    /// More detail below it.
    pub detail: String,
    /// Button labels; empty: one OK button.
    pub buttons: Vec<String>,
    /// The button Enter picks.
    pub default_button: u32,
    /// The button Escape picks.
    pub cancel_button: u32,
    /// Asked by the core itself (spec 18.7 `mixed`), never by the app: its answer goes to
    /// the core, not to the app. Never set from the app's data.
    pub core: bool,
}

/// What a file dialog asks (spec 04.4 `FileDialogSpec`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDialogSpec {
    /// Title.
    pub title: String,
    /// The folder it starts in; empty for the platform's choice.
    pub start_directory: String,
    /// The suggested file name (`save_file` only).
    pub default_name: String,
    /// Filters: a name and its patterns (`*.png`).
    pub filters: Vec<(String, Vec<String>)>,
}

/// What a notification shows (spec 04.4 `NotificationSpec`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NotificationSpec {
    /// Title.
    pub title: String,
    /// The text below it.
    pub body: String,
    /// The image of the `icon` resource, if it is one and decoded.
    pub icon: Option<super::shell::Icon>,
    /// Flag bit 0: no sound.
    pub silent: bool,
    /// Flag bit 1: stays until the user reacts.
    pub sticky: bool,
    /// Action labels, at most three.
    pub actions: Vec<String>,
    /// The grouping key; empty for none.
    pub tag: String,
}

/// A service request from the kernel.
#[derive(Clone, Debug, PartialEq)]
pub enum ServiceOp {
    /// `OPEN_URI`.
    OpenUri(String),
    /// `REVEAL_IN_FILE_MANAGER`.
    Reveal(String),
    /// `TASKBAR_PROGRESS`: window, enum `TaskbarState`, progress 0..1.
    TaskbarProgress(u32, u32, f32),
    /// `MESSAGE_BOX`: request ID, owner window (0: none), enum `MessageBoxKind`, spec.
    MessageBox(u32, u32, u32, MessageBoxSpec),
    /// `FILE_DIALOG`: request ID, owner window (0: none), enum `FileDialogKind`, spec.
    FileDialog(u32, u32, u32, FileDialogSpec),
    /// A `tray` node to show or change (spec 17.5).
    Tray(u32, super::shell::TraySpec),
    /// A `tray` node that went away.
    TrayRemove(u32),
    /// The badge on the app's taskbar buttons: `app_badge_count` and `app_badge_text`
    /// (0 and empty clear it); the platform shortens them to what it can show.
    Badge(u32, String),
    /// Local documents newly in `app_recent_documents`.
    RecentDocuments(Vec<String>),
    /// `NOTIFY`: notification ID, the app's `app_id` (the `AppUserModelID` on Windows, spec
    /// 28) and what it shows.
    Notify(u32, String, NotificationSpec),
    /// `NOTIFY_WITHDRAW`: notification ID.
    NotifyWithdraw(u32),
}

/// Results of dialogs finished on their threads, for the next pump.
#[derive(Clone, Debug, Default)]
pub(super) struct Results(Arc<Mutex<Vec<PlatformEvent>>>);

impl Results {
    pub(super) fn push(&self, event: PlatformEvent) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }

    pub(super) fn drain_into(&self, out: &mut Vec<PlatformEvent>) {
        out.append(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

/// A dialog's answer: status, button and paths; `core` for the core's own questions.
fn answer(request: u32, status: u32, button: u32, paths: Vec<String>) -> PlatformEvent {
    PlatformEvent::DialogResult {
        request,
        status,
        button,
        paths,
        core: false,
    }
}

/// The answer to a message box, marked as the core's when it asked.
fn box_answer(request: u32, status: u32, button: u32, core: bool) -> PlatformEvent {
    PlatformEvent::DialogResult {
        request,
        status,
        button,
        paths: Vec::new(),
        core,
    }
}

/// Runs `op` where no platform code exists: dialogs answer `unsupported` at once.
pub(super) fn unsupported(op: &ServiceOp, results: &Results) {
    match op {
        ServiceOp::MessageBox(request, _, _, spec) => {
            results.push(box_answer(
                *request,
                query_status::UNSUPPORTED,
                0,
                spec.core,
            ));
        }
        ServiceOp::FileDialog(request, ..) => {
            results.push(answer(*request, query_status::UNSUPPORTED, 0, Vec::new()));
        }
        _ => {}
    }
}

/// Runs `op` on the desktop: `hwnd` is the owner window's native handle, if any; `wake`
/// makes the frame loop take a dialog's result.
#[cfg(target_os = "windows")]
pub(super) fn run(
    op: ServiceOp,
    hwnd: Option<isize>,
    results: &Results,
    wake: impl Fn() + Send + 'static,
) {
    match op {
        ServiceOp::OpenUri(uri) => windows_impl::open(&uri),
        ServiceOp::Reveal(path) => {
            // the shell selects the item in Explorer, no command line involved (spec 17.5)
            let _ = std::thread::Builder::new()
                .name("strata-reveal".into())
                .spawn(move || windows_impl::reveal(&path));
        }
        ServiceOp::TaskbarProgress(_, state, value) => {
            if let Some(hwnd) = hwnd {
                windows_impl::progress(hwnd, state, value);
            }
        }
        ServiceOp::MessageBox(request, _, kind, spec) => {
            let worker = results.clone();
            let core = spec.core;
            let spawned = std::thread::Builder::new()
                .name("strata-message-box".into())
                .spawn(move || {
                    let event = match windows_impl::message_box(hwnd, kind, &spec) {
                        Some(button) => box_answer(request, query_status::OK, button, core),
                        None => box_answer(request, query_status::FAILED, 0, core),
                    };
                    worker.push(event);
                    wake();
                });
            if spawned.is_err() {
                results.push(box_answer(request, query_status::FAILED, 0, core));
            }
        }
        ServiceOp::FileDialog(request, _, kind, spec) => {
            let worker = results.clone();
            let spawned = std::thread::Builder::new()
                .name("strata-file-dialog".into())
                .spawn(move || {
                    let event = match windows_impl::file_dialog(hwnd, kind, &spec) {
                        Ok(Some(paths)) => answer(request, query_status::OK, 0, paths),
                        Ok(None) => answer(request, query_status::CANCELLED, 0, Vec::new()),
                        Err(()) => answer(request, query_status::FAILED, 0, Vec::new()),
                    };
                    worker.push(event);
                    wake();
                });
            if spawned.is_err() {
                results.push(answer(request, query_status::FAILED, 0, Vec::new()));
            }
        }
        ServiceOp::Tray(tray, spec) => {
            // the tray menu's thread wakes the frame loop too
            let wake = Mutex::new(wake);
            let wake: super::shell::Wake = Arc::new(move || {
                if let Ok(wake) = wake.lock() {
                    wake();
                }
            });
            super::shell::set_tray(tray, &spec, results, wake);
        }
        ServiceOp::TrayRemove(tray) => super::shell::remove_tray(tray),
        ServiceOp::Badge(count, text) => {
            if let Some(hwnd) = hwnd {
                super::shell::badge(hwnd, super::shell::badge_label(count, &text).as_deref());
            }
        }
        ServiceOp::RecentDocuments(paths) => super::shell::recent(&paths),
        ServiceOp::Notify(id, app_id, spec) => {
            let wake = Mutex::new(wake);
            let wake: super::shell::Wake = Arc::new(move || {
                if let Ok(wake) = wake.lock() {
                    wake();
                }
            });
            super::notifications::show(id, &app_id, &spec, results, wake);
        }
        ServiceOp::NotifyWithdraw(id) => super::notifications::withdraw(id),
    }
}

/// This thread's `ITaskbarList3`, made on first use (badge and progress share it).
#[cfg(target_os = "windows")]
pub(super) fn taskbar_list() -> Option<windows::Win32::UI::Shell::ITaskbarList3> {
    windows_impl::taskbar()
}

/// Runs `op` on macOS and Linux: URIs and files through the desktop's opener; dialogs and
/// taskbar progress have no platform code yet.
#[cfg(not(target_os = "windows"))]
pub(super) fn run(
    op: ServiceOp,
    _hwnd: Option<isize>,
    results: &Results,
    _wake: impl Fn() + Send + 'static,
) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    // the opener's process is waited for on a thread of its own, so none is left behind
    let start = |command: &mut std::process::Command| {
        if let Ok(mut child) = command.spawn() {
            let _ = std::thread::Builder::new()
                .name("strata-opener".into())
                .spawn(move || child.wait());
        }
    };
    match &op {
        ServiceOp::OpenUri(uri) => start(std::process::Command::new(opener).arg(uri)),
        ServiceOp::Reveal(path) => {
            let mut command = std::process::Command::new(opener);
            if cfg!(target_os = "macos") {
                command.arg("-R").arg(path);
            } else {
                // the folder that holds it (spec 17.5: Linux opens the folder)
                let folder = std::path::Path::new(path)
                    .parent()
                    .map_or_else(|| path.clone(), |p| p.to_string_lossy().into_owned());
                command.arg(folder);
            }
            start(&mut command);
        }
        _ => unsupported(&op, results),
    }
}

#[cfg(target_os = "windows")]
#[expect(
    unsafe_code,
    reason = "N5: platform is one of the two places where unsafe is allowed"
)]
mod windows_impl {
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog,
        IFileDialog, IFileOpenDialog, IFileSaveDialog, ILCreateFromPathW, ILFree, IShellItem,
        ITaskbarList3, SHCreateItemFromParsingName, SHOpenFolderAndSelectItems, SIGDN_FILESYSPATH,
        ShellExecuteW, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED,
        TaskbarList,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        IDCANCEL, IDNO, IDOK, IDYES, MB_DEFBUTTON1, MB_DEFBUTTON2, MB_DEFBUTTON3, MB_ICONERROR,
        MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_OKCANCEL, MB_YESNO,
        MB_YESNOCANCEL, MessageBoxW, SW_SHOWNORMAL,
    };
    use windows::core::{HSTRING, Interface, PCWSTR};

    use crate::schema::enums::{file_dialog_kind, message_box_kind, taskbar_state};

    fn owner(hwnd: Option<isize>) -> Option<HWND> {
        hwnd.map(|h| HWND(h as *mut std::ffi::c_void))
    }

    /// `ShellExecuteW` with `open`: the URI's default application.
    pub(super) fn open(uri: &str) {
        let (verb, target) = (HSTRING::from("open"), HSTRING::from(uri));
        // SAFETY: both strings are valid NUL-terminated wide strings for the call's duration;
        // no window handle is passed.
        let _ = unsafe {
            ShellExecuteW(
                None,
                &verb,
                &target,
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
    }

    thread_local! {
        /// The taskbar list of this (UI) thread, made once.
        static TASKBAR: std::cell::OnceCell<Option<ITaskbarList3>> = const { std::cell::OnceCell::new() };
    }

    /// The thread's `ITaskbarList3`, made on first use.
    pub(super) fn taskbar() -> Option<ITaskbarList3> {
        TASKBAR.with(|cell| {
            cell.get_or_init(|| {
                // SAFETY: COM for this thread, once; winit's UI thread is in an STA already,
                // which makes this return S_FALSE (counted once, for the thread's life).
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                // SAFETY: TaskbarList is a registered in-process class.
                let list: ITaskbarList3 =
                    unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) }.ok()?;
                // SAFETY: `list` is a live ITaskbarList3.
                unsafe { list.HrInit() }.ok()?;
                Some(list)
            })
            .clone()
        })
    }

    /// Selects `path` in an Explorer window through the shell (spec 17.5).
    pub(super) fn reveal(path: &str) {
        // SAFETY: a fresh thread gets its own apartment, undone below.
        if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
            return;
        }
        let wide = HSTRING::from(path);
        // SAFETY: `wide` is a NUL-terminated wide string; the item list is freed below.
        let item = unsafe { ILCreateFromPathW(&wide) };
        if !item.is_null() {
            // SAFETY: `item` is a valid absolute item list; no children are named.
            let _ = unsafe { SHOpenFolderAndSelectItems(item, None, 0) };
            // SAFETY: frees the list ILCreateFromPathW made, once.
            unsafe { ILFree(Some(item)) };
        }
        // SAFETY: balances the CoInitializeEx above on the same thread.
        unsafe { CoUninitialize() };
    }

    /// `ITaskbarList3` progress on the window's taskbar button (spec 17.5).
    pub(super) fn progress(hwnd: isize, state: u32, value: f32) {
        let hwnd = HWND(hwnd as *mut std::ffi::c_void);
        let Some(list) = taskbar() else {
            return;
        };
        let flags = match state {
            taskbar_state::NORMAL => TBPF_NORMAL,
            taskbar_state::PAUSED => TBPF_PAUSED,
            taskbar_state::ERROR => TBPF_ERROR,
            taskbar_state::INDETERMINATE => TBPF_INDETERMINATE,
            _ => TBPF_NOPROGRESS,
        };
        // SAFETY: `hwnd` is a top-level window of this process, `list` is initialized.
        let _ = unsafe { list.SetProgressState(hwnd, flags) };
        if matches!(
            state,
            taskbar_state::NORMAL | taskbar_state::PAUSED | taskbar_state::ERROR
        ) {
            let v = if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                0.0
            };
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "0..=1000"
            )]
            let done = (v * 1000.0).round() as u64;
            // SAFETY: as above.
            let _ = unsafe { list.SetProgressValue(hwnd, done, 1000) };
        }
    }

    /// `MessageBoxW`: up to three buttons as OK, OK/Cancel, Yes/No or Yes/No/Cancel (the
    /// labels are the system's); the index of the chosen button.
    pub(super) fn message_box(
        hwnd: Option<isize>,
        kind: u32,
        spec: &crate::platform::services::MessageBoxSpec,
    ) -> Option<u32> {
        let buttons = match spec.buttons.len() {
            0 | 1 => MB_OK,
            // two buttons with Escape on the second: OK and Cancel; else Yes and No
            2 if spec.cancel_button == 1 => MB_OKCANCEL,
            2 => MB_YESNO,
            _ => MB_YESNOCANCEL,
        };
        let icon = match kind {
            message_box_kind::WARNING => MB_ICONWARNING,
            message_box_kind::ERROR => MB_ICONERROR,
            message_box_kind::QUESTION => MB_ICONQUESTION,
            _ => MB_ICONINFORMATION,
        };
        let default = match spec.default_button {
            1 => MB_DEFBUTTON2,
            2 => MB_DEFBUTTON3,
            _ => MB_DEFBUTTON1,
        };
        let mut text = spec.message.clone();
        if !spec.detail.is_empty() {
            text.push_str("\n\n");
            text.push_str(&spec.detail);
        }
        let (text, title) = (HSTRING::from(text), HSTRING::from(spec.title.as_str()));
        // SAFETY: the strings live for the call; the owner is a window of this process or
        // none.
        let id = unsafe { MessageBoxW(owner(hwnd), &text, &title, buttons | icon | default) };
        // 0: the box could not show (a stale owner, no memory)
        Some(match id {
            IDOK | IDYES => 0,
            IDNO => 1,
            // Escape or the close button: the app's cancel button
            IDCANCEL => spec.cancel_button,
            _ if id.0 == 0 => return None,
            _ => spec.cancel_button,
        })
    }

    /// `IFileOpenDialog` or `IFileSaveDialog` on this thread's own apartment; the chosen
    /// paths, `None` when the user cancelled.
    pub(super) fn file_dialog(
        hwnd: Option<isize>,
        kind: u32,
        spec: &crate::platform::services::FileDialogSpec,
    ) -> Result<Option<Vec<String>>, ()> {
        // SAFETY: a fresh thread gets its own single-threaded apartment, undone below.
        if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
            return Err(());
        }
        let result = show(owner(hwnd), kind, spec);
        // SAFETY: balances the CoInitializeEx above on the same thread.
        unsafe { CoUninitialize() };
        result
    }

    fn show(
        hwnd: Option<HWND>,
        kind: u32,
        spec: &crate::platform::services::FileDialogSpec,
    ) -> Result<Option<Vec<String>>, ()> {
        let save = kind == file_dialog_kind::SAVE_FILE;
        let dialog: IFileDialog = if save {
            // SAFETY: FileSaveDialog is a registered in-process class.
            unsafe {
                CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
            }
            .and_then(|d| d.cast())
            .map_err(|_| ())?
        } else {
            // SAFETY: FileOpenDialog is a registered in-process class.
            unsafe {
                CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            }
            .and_then(|d| d.cast())
            .map_err(|_| ())?
        };
        // SAFETY: `dialog` is a live IFileDialog.
        let mut options = unsafe { dialog.GetOptions() }.map_err(|_| ())? | FOS_FORCEFILESYSTEM;
        match kind {
            file_dialog_kind::OPEN_FILES => options |= FOS_ALLOWMULTISELECT,
            file_dialog_kind::OPEN_FOLDER => options |= FOS_PICKFOLDERS,
            _ => {}
        }
        // SAFETY: as above.
        unsafe { dialog.SetOptions(options) }.map_err(|_| ())?;
        if !spec.title.is_empty() {
            let title = HSTRING::from(spec.title.as_str());
            // SAFETY: `title` outlives the call.
            let _ = unsafe { dialog.SetTitle(&title) };
        }
        if save && !spec.default_name.is_empty() {
            let name = HSTRING::from(spec.default_name.as_str());
            // SAFETY: `name` outlives the call.
            let _ = unsafe { dialog.SetFileName(&name) };
        }
        if !spec.start_directory.is_empty() {
            let start = HSTRING::from(spec.start_directory.as_str());
            // SAFETY: `start` outlives the call; the item is released when it drops.
            let folder = unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&start, None) };
            if let Ok(folder) = folder {
                // SAFETY: `folder` is a live shell item.
                let _ = unsafe { dialog.SetFolder(&folder) };
            }
        }
        // the filter strings must outlive SetFileTypes
        let names: Vec<HSTRING> = spec
            .filters
            .iter()
            .map(|(n, _)| HSTRING::from(n.as_str()))
            .collect();
        let patterns: Vec<HSTRING> = spec
            .filters
            .iter()
            .map(|(_, p)| HSTRING::from(p.join(";")))
            .collect();
        let filters: Vec<COMDLG_FILTERSPEC> = names
            .iter()
            .zip(&patterns)
            .map(|(n, p)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(n.as_ptr()),
                pszSpec: PCWSTR(p.as_ptr()),
            })
            .collect();
        if !filters.is_empty() {
            // SAFETY: `filters` points into `names` and `patterns`, alive until the end.
            let _ = unsafe { dialog.SetFileTypes(&filters) };
        }
        // SAFETY: the owner is a window of this process or none; Show blocks this thread only.
        if let Err(e) = unsafe { dialog.Show(hwnd) } {
            // the user's cancel is HRESULT_FROM_WIN32(ERROR_CANCELLED); anything else failed
            return if e.code() == ERROR_CANCELLED.to_hresult() {
                Ok(None)
            } else {
                Err(())
            };
        }
        let mut paths = Vec::new();
        if kind == file_dialog_kind::OPEN_FILES {
            let open: IFileOpenDialog = dialog.cast().map_err(|_| ())?;
            // SAFETY: Show succeeded, so the results exist.
            let items = unsafe { open.GetResults() }.map_err(|_| ())?;
            // SAFETY: `items` is a live IShellItemArray.
            let count = unsafe { items.GetCount() }.map_err(|_| ())?;
            for i in 0..count {
                // SAFETY: `i` is below the count.
                if let Ok(item) = unsafe { items.GetItemAt(i) } {
                    paths.extend(path_of(&item));
                }
            }
        } else {
            // SAFETY: Show succeeded, so the result exists.
            let item = unsafe { dialog.GetResult() }.map_err(|_| ())?;
            paths.extend(path_of(&item));
        }
        Ok(Some(paths))
    }

    fn path_of(item: &IShellItem) -> Option<String> {
        // SAFETY: `item` is live; the returned string is freed with CoTaskMemFree below.
        let raw = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
        // SAFETY: `raw` is a NUL-terminated wide string from the shell.
        let text = unsafe { raw.to_string() }.ok();
        // SAFETY: frees the string the shell allocated, once.
        unsafe { CoTaskMemFree(Some(raw.0.cast_const().cast())) };
        text
    }
}
