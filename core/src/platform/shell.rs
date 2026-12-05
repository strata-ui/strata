//! Shell integration (spec 17.5): tray icons, the badge on the app's taskbar button,
//! recently used documents and the jump list's tasks. Windows has platform code; elsewhere
//! these do nothing yet.

use std::sync::Arc;

/// An icon's pixels: RGBA8, premultiplied alpha, rows top to bottom (spec 14.4).
#[derive(Clone, Debug)]
pub struct Icon {
    /// The image's identity: a new decode or write gets a new one.
    pub id: u64,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub pixels: Arc<Vec<u8>>,
}

impl PartialEq for Icon {
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.width, self.height) == (other.id, other.width, other.height)
    }
}

/// One entry of a native menu (spec 07, group Menu).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuEntry {
    /// The `menu_item` node.
    pub item: u32,
    /// `item_label`; & marks the access key.
    pub label: String,
    /// Enum `MenuItemKind`.
    pub kind: u32,
    /// `item_checked`.
    pub checked: bool,
    /// `item_enabled`.
    pub enabled: bool,
    /// The entries of its `submenu`.
    pub children: Vec<MenuEntry>,
}

/// What a `tray` node shows (spec 07, group Tray).
#[derive(Clone, Debug, PartialEq)]
pub struct TraySpec {
    /// `tray_icon`; `None` shows the app's default icon.
    pub icon: Option<Icon>,
    /// `tray_tooltip`.
    pub tooltip: String,
    /// `tray_visible`.
    pub visible: bool,
    /// The entries of `tray_menu`, shown on a context click.
    pub menu: Vec<MenuEntry>,
}

/// The label a badge shows: `app_badge_text` when set, else `app_badge_count` (over 99 as
/// "99+"), else none.
pub fn badge_label(count: u32, text: &str) -> Option<String> {
    if !text.is_empty() {
        // the taskbar's overlay is a small icon: a few characters at most
        return Some(text.chars().take(3).collect());
    }
    match count {
        0 => None,
        1..=99 => Some(count.to_string()),
        _ => Some("99+".to_owned()),
    }
}

/// The command-line argument a jump list task starts the app with, followed by the
/// `menu_item` node it stands for. The spec defines no format yet (open spec question in
/// `docs/implementation-status.md`).
pub const TASK_ARGUMENT: &str = "--strata-task=";

/// Most tasks of the jump list.
const MAX_TASKS: usize = 32;

/// One task of the jump list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Task {
    /// A line between groups of tasks.
    Separator,
    /// Starts the app with [`TASK_ARGUMENT`] and `item`.
    Command {
        /// The `menu_item` node.
        item: u32,
        /// Its label without access key marks.
        title: String,
    },
}

/// The jump list's tasks for `entries` (spec 17.5): enabled commands with a label, in
/// order, at most [`MAX_TASKS`]; a separator stands between two of them only. Headers,
/// submenus and disabled entries have no task: a jump list has neither nesting nor a
/// disabled state. The kernel compares these, not the menu entries, so a change the jump
/// list cannot show (a check mark, a header, a submenu) does not rewrite it.
#[must_use]
pub fn jump_tasks(entries: &[MenuEntry]) -> Vec<Task> {
    use crate::schema::enums::menu_item_kind;
    let mut tasks = Vec::new();
    let mut commands = 0;
    let mut gap = false;
    for entry in entries {
        match entry.kind {
            menu_item_kind::SEPARATOR => gap = commands > 0,
            menu_item_kind::HEADER | menu_item_kind::SUBMENU => {}
            _ if !entry.enabled => {}
            _ => {
                let title = without_access_keys(&entry.label);
                if title.is_empty() {
                    continue;
                }
                if commands == MAX_TASKS {
                    break;
                }
                if std::mem::take(&mut gap) {
                    tasks.push(Task::Separator);
                }
                tasks.push(Task::Command {
                    item: entry.item,
                    title,
                });
                commands += 1;
            }
        }
    }
    tasks
}

/// `label` without the `&` that marks an access key (`&&` is a literal `&`), at most 260
/// characters.
fn without_access_keys(label: &str) -> String {
    let mut out = String::new();
    let mut chars = label.chars();
    while let Some(c) = chars.next() {
        let c = if c == '&' {
            match chars.next() {
                Some(next) => next,
                None => break,
            }
        } else {
            c
        };
        out.push(c);
    }
    out.chars().take(260).collect()
}

#[cfg(target_os = "windows")]
pub(super) use windows_impl::{
    badge, clear, jump_list, recent, remove_tray, set_tray, take_new_buttons, watch_taskbar_button,
};

/// Wakes the frame loop; usable from the thread that shows a tray menu.
pub(super) type Wake = Arc<dyn Fn() + Send + Sync>;

/// Shows or changes tray icon `tray` (no platform code here).
#[cfg(not(target_os = "windows"))]
pub(super) fn set_tray(
    _tray: u32,
    _spec: &TraySpec,
    _results: &super::services::Results,
    _wake: Wake,
) {
}

/// Removes tray icon `tray` (no platform code here).
#[cfg(not(target_os = "windows"))]
pub(super) fn remove_tray(_tray: u32) {}

/// Removes every tray icon of this thread (no platform code here).
#[cfg(not(target_os = "windows"))]
pub(super) fn clear() {}

/// Adds documents to the system's recent list (no platform code here).
#[cfg(not(target_os = "windows"))]
pub(super) fn recent(_paths: &[String]) {}

/// Sets the jump list's tasks (no platform code here).
#[cfg(not(target_os = "windows"))]
pub(super) fn jump_list(_tasks: &[Task]) {}

/// Watches a window for its taskbar button (no platform code here).
#[cfg(not(target_os = "windows"))]
pub(super) fn watch_taskbar_button(_hwnd: isize) {}

/// Windows whose taskbar button appeared (no platform code here).
#[cfg(not(target_os = "windows"))]
pub(super) fn take_new_buttons() -> Vec<isize> {
    Vec::new()
}

#[cfg(target_os = "windows")]
#[expect(
    unsafe_code,
    reason = "N5: platform is one of the two places where unsafe is allowed"
)]
mod windows_impl {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::sync::{Arc, Condvar, Mutex, PoisonError};

    use windows::Win32::Foundation::{
        E_FAIL, HWND, LPARAM, LRESULT, POINT, PROPERTYKEY, RECT, VARIANT_TRUE, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
        CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush,
        DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC,
        DeleteObject, DrawTextW, Ellipse, FW_BOLD, GetStockObject, HBITMAP, NULL_PEN,
        OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
    use windows::Win32::System::Com::StructuredStorage::{
        PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0, PropVariantClear,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Variant::{VARENUM, VT_BOOL, VT_LPWSTR};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForSystem, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{
        DefSubclassProc, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_STATE, NIF_TIP, NIM_ADD,
        NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NINF_KEY, NIS_HIDDEN,
        NOTIFYICON_VERSION_4, NOTIFYICONDATAW, RemoveWindowSubclass, SHARD_PATHW,
        SHAddToRecentDocs, SetWindowSubclass, Shell_NotifyIconW,
    };
    use windows::Win32::UI::Shell::{
        DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW,
        KDC_RECENT, SHStrDupW, ShellLink,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, HICON, HMENU, ICONINFO, IDI_APPLICATION,
        LoadIconW, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, PostMessageW,
        RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow, TPM_NONOTIFY,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU,
        WM_LBUTTONDBLCLK, WM_NCDESTROY, WM_NULL, WNDCLASSW, WS_POPUP,
    };
    use windows::core::{HSTRING, Interface, PCWSTR, w};

    use super::{Icon, MenuEntry, TASK_ARGUMENT, Task, TraySpec, Wake};
    use crate::platform::PlatformEvent;
    use crate::platform::services::Results;
    use crate::schema::enums::{menu_item_kind, tray_event_kind};

    /// The message tray icons send to the shell window.
    const WM_TRAY: u32 = WM_APP + 1;
    /// Most icons of one thread; the shell numbers them with 16 bits (the kernel keeps to
    /// its own lower limit).
    const MAX_TRAYS: usize = 1024;
    /// Deepest submenu a native menu shows.
    const MAX_MENU_DEPTH: usize = 8;

    /// One tray icon of this thread.
    struct Tray {
        /// The shell's 16-bit number for it.
        number: u16,
        icon: HICON,
        /// Whether the icon is the app's own (owned) one.
        owned: bool,
        spec: TraySpec,
    }

    /// The tray icons of the context running on this (UI) thread, and where their events go.
    struct Shell {
        trays: HashMap<u32, Tray>,
        results: Results,
        wake: Wake,
    }

    thread_local! {
        /// The context's tray state. Never borrowed across a Win32 call: the shell's calls
        /// wait for explorer and meanwhile deliver sent messages to `window_proc`.
        static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
        /// The hidden window and the `TaskbarCreated` message, made once per thread.
        static WINDOW: Cell<Option<(HWND, u32)>> = const { Cell::new(None) };
        /// Windows whose taskbar button was (re)created since the last look.
        static NEW_BUTTONS: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
        /// The registered `TaskbarButtonCreated` message, once looked up.
        static BUTTON_CREATED: Cell<u32> = const { Cell::new(0) };
    }

    /// The thread's shell window, made on first use.
    fn shell_window() -> Option<(HWND, u32)> {
        if let Some(found) = WINDOW.get() {
            return Some(found);
        }
        // SAFETY: the module handle of this process; nothing is freed.
        let instance = unsafe { GetModuleHandleW(None) }.ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("StrataShell"),
            ..WNDCLASSW::default()
        };
        // SAFETY: `class` is filled and its strings are static; registering twice (another
        // thread) fails harmlessly and the class still exists.
        let _ = unsafe { RegisterClassW(&raw const class) };
        // SAFETY: a hidden top-level window of the registered class (top-level, so it hears
        // that explorer started again; never shown).
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("StrataShell"),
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
        }
        .ok()?;
        // SAFETY: a static wide string.
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        WINDOW.set(Some((hwnd, taskbar_created)));
        Some((hwnd, taskbar_created))
    }

    fn wide_into(dst: &mut [u16], text: &str) {
        let mut n = 0;
        for unit in text.encode_utf16().take(dst.len().saturating_sub(1)) {
            if let Some(d) = dst.get_mut(n) {
                *d = unit;
            }
            n += 1;
        }
        if let Some(d) = dst.get_mut(n) {
            *d = 0;
        }
    }

    /// A 32-bit icon from premultiplied RGBA.
    fn icon_from(icon: &Icon) -> Option<HICON> {
        let (w, h) = (icon.width.min(256), icon.height.min(256));
        if w == 0 || h == 0 {
            return None;
        }
        let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let at = (y * icon.width as usize + x) * 4;
                let p = icon.pixels.get(at..at + 4)?;
                let a = u32::from(p[3]);
                // icons take straight alpha
                let straight = |c: u8| {
                    (u32::from(c) * 255 + a / 2)
                        .checked_div(a)
                        .map_or(0, |v| u8::try_from(v).unwrap_or(255))
                };
                bgra.extend([straight(p[2]), straight(p[1]), straight(p[0]), p[3]]);
            }
        }
        icon_from_bgra(&bgra, w, h)
    }

    /// A 32-bit icon from straight BGRA rows, top to bottom.
    fn icon_from_bgra(bgra: &[u8], w: u32, h: u32) -> Option<HICON> {
        let (wi, hi) = (i32::try_from(w).ok()?, i32::try_from(h).ok()?);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).ok()?,
                biWidth: wi,
                biHeight: -hi,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `info` describes a top-down 32-bit DIB; the system allocates its bits.
        let color = unsafe {
            CreateDIBSection(
                None,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                None,
                0,
            )
        }
        .ok()?;
        if !bits.is_null() {
            // SAFETY: the DIB holds `w * h * 4` bytes at `bits`, exactly what `bgra` holds.
            unsafe {
                std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());
            }
        }
        // the alpha channel decides; the mask is all zeros
        let zeros = vec![0u8; ((w as usize).div_ceil(16) * 2) * h as usize];
        // SAFETY: `zeros` holds a monochrome bitmap of `w` x `h` with word-aligned rows.
        let mask = unsafe { CreateBitmap(wi, hi, 1, 1, Some(zeros.as_ptr().cast())) };
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        // SAFETY: both bitmaps are valid; the icon copies them.
        let icon = unsafe { CreateIconIndirect(&raw const info) }.ok();
        free_bitmap(color);
        free_bitmap(mask);
        icon
    }

    fn free_bitmap(bitmap: HBITMAP) {
        // SAFETY: a bitmap made above and selected nowhere; deleted once.
        let _ = unsafe { DeleteObject(bitmap.into()) };
    }

    fn free_icon(icon: HICON) {
        // SAFETY: an icon this module made, destroyed once.
        let _ = unsafe { DestroyIcon(icon) };
    }

    fn notify_data(hwnd: HWND, tray: &Tray) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: u32::try_from(size_of::<NOTIFYICONDATAW>()).unwrap_or(0),
            hWnd: hwnd,
            uID: u32::from(tray.number),
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP | NIF_STATE,
            uCallbackMessage: WM_TRAY,
            hIcon: tray.icon,
            dwStateMask: NIS_HIDDEN,
            ..NOTIFYICONDATAW::default()
        };
        if !tray.spec.visible {
            data.dwState = NIS_HIDDEN;
        }
        wide_into(&mut data.szTip, &tray.spec.tooltip);
        data
    }

    /// Adds an icon and asks for the messages of version 4. Called with no borrow held.
    fn add_icon(mut data: NOTIFYICONDATAW) {
        // SAFETY: `data` is filled for this thread's shell window.
        let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &raw const data) };
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: as above; asks for the messages of version 4.
        let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &raw const data) };
    }

    /// What `set_tray` does once the borrow is released.
    enum Change {
        Add(NOTIFYICONDATAW),
        Modify(NOTIFYICONDATAW, Option<HICON>),
        Refuse(Option<HICON>),
    }

    /// Shows or changes tray icon `tray` (spec 17.5); its events go to `results`.
    pub(in crate::platform) fn set_tray(tray: u32, spec: &TraySpec, results: &Results, wake: Wake) {
        let Some((hwnd, _)) = shell_window() else {
            return;
        };
        let made = spec.icon.as_ref().and_then(icon_from);
        let (icon, owned) = match made {
            Some(icon) => (icon, true),
            // SAFETY: a system icon, shared and never destroyed.
            None => (
                unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default(),
                false,
            ),
        };
        let change = SHELL.with_borrow_mut(|cell| {
            // the context of now gets the events, not one that ended on this thread
            let shell = match cell {
                Some(shell) => {
                    shell.results = results.clone();
                    shell.wake = wake;
                    shell
                }
                None => cell.insert(Shell {
                    trays: HashMap::new(),
                    results: results.clone(),
                    wake,
                }),
            };
            if let Some(t) = shell.trays.get_mut(&tray) {
                let old = t.owned.then_some(t.icon);
                t.icon = icon;
                t.owned = owned;
                t.spec = spec.clone();
                return Change::Modify(notify_data(hwnd, t), old);
            }
            if shell.trays.len() >= MAX_TRAYS {
                return Change::Refuse(owned.then_some(icon));
            }
            let used: Vec<u16> = shell.trays.values().map(|t| t.number).collect();
            let number = (1..=u16::MAX).find(|n| !used.contains(n)).unwrap_or(1);
            let t = Tray {
                number,
                icon,
                owned,
                spec: spec.clone(),
            };
            let data = notify_data(hwnd, &t);
            shell.trays.insert(tray, t);
            Change::Add(data)
        });
        match change {
            Change::Add(data) => add_icon(data),
            Change::Modify(data, old) => {
                // SAFETY: changes an icon this window added.
                let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const data) };
                if let Some(old) = old {
                    free_icon(old);
                }
            }
            Change::Refuse(icon) => {
                if let Some(icon) = icon {
                    free_icon(icon);
                }
            }
        }
    }

    /// Removes tray icon `tray`.
    pub(in crate::platform) fn remove_tray(tray: u32) {
        let Some((hwnd, _)) = WINDOW.get() else {
            return;
        };
        let gone = SHELL.with_borrow_mut(|cell| {
            let t = cell.as_mut()?.trays.remove(&tray)?;
            Some((notify_data(hwnd, &t), t.owned.then_some(t.icon)))
        });
        if let Some((data, icon)) = gone {
            // SAFETY: removes an icon this window added.
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &raw const data) };
            if let Some(icon) = icon {
                free_icon(icon);
            }
        }
    }

    /// Removes every tray icon of this thread and forgets where their events went (the
    /// context ends).
    pub(in crate::platform) fn clear() {
        let ids: Vec<u32> = SHELL.with_borrow(|cell| {
            cell.as_ref()
                .map_or_else(Vec::new, |s| s.trays.keys().copied().collect())
        });
        for id in ids {
            remove_tray(id);
        }
        SHELL.with_borrow_mut(|cell| *cell = None);
    }

    /// Builds a native popup menu; `ids` collects the node of each command number.
    fn build_menu(entries: &[MenuEntry], ids: &mut Vec<u32>, depth: usize) -> Option<HMENU> {
        // SAFETY: a new empty popup menu, destroyed by the caller (with its submenus).
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        for entry in entries {
            let label = HSTRING::from(entry.label.as_str());
            let mut flags = MF_STRING;
            if !entry.enabled {
                flags |= MF_GRAYED;
            }
            if entry.checked {
                flags |= MF_CHECKED;
            }
            match entry.kind {
                menu_item_kind::SEPARATOR => {
                    // SAFETY: appends a separator to the menu made above.
                    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
                }
                // a header names a group: shown, never chosen
                menu_item_kind::HEADER => {
                    // SAFETY: appends a grayed entry without a command.
                    let _ = unsafe { AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &label) };
                }
                menu_item_kind::SUBMENU => {
                    let sub = if depth < MAX_MENU_DEPTH {
                        build_menu(&entry.children, ids, depth + 1)
                    } else {
                        None
                    };
                    match sub {
                        Some(sub) => {
                            // SAFETY: on success the submenu is owned by `menu`.
                            let added = unsafe {
                                AppendMenuW(menu, flags | MF_POPUP, sub.0 as usize, &label)
                            };
                            if added.is_err() {
                                // SAFETY: not attached: destroyed here, once.
                                let _ = unsafe { DestroyMenu(sub) };
                            }
                        }
                        None => {
                            // SAFETY: too deep: shown grayed, without a command.
                            let _ = unsafe { AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &label) };
                        }
                    }
                }
                _ => {
                    ids.push(entry.item);
                    // SAFETY: appends a command whose number is its place in `ids`.
                    let _ = unsafe { AppendMenuW(menu, flags, ids.len(), &label) };
                }
            }
        }
        Some(menu)
    }

    /// The tray menu at `at` (physical screen px); the chosen item, if any.
    fn show_menu(hwnd: HWND, entries: &[MenuEntry], at: POINT) -> Option<u32> {
        let mut ids = Vec::new();
        let menu = build_menu(entries, &mut ids, 0)?;
        // SAFETY: the menu closes when the user clicks elsewhere only while this window is
        // in the foreground (documented for TrackPopupMenu).
        let _ = unsafe { SetForegroundWindow(hwnd) };
        // SAFETY: a modal menu loop over the menu made above; it returns the command.
        let chosen = unsafe {
            TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                None,
                hwnd,
                None::<*const RECT>,
            )
        };
        // SAFETY: lets the menu go away properly (documented for TrackPopupMenu).
        let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
        // SAFETY: destroys the menu made above with its submenus, once.
        let _ = unsafe { DestroyMenu(menu) };
        let number = usize::try_from(chosen.0).ok()?;
        ids.get(number.checked_sub(1)?).copied()
    }

    /// The shell window's messages: tray icons and explorer restarting. It may run nested
    /// inside a Win32 call of this module, so it only ever tries to borrow.
    extern "system" fn window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_TRAY {
            tray_message(wparam, lparam);
            return LRESULT(0);
        }
        if WINDOW.get().is_some_and(|(_, created)| created == msg) {
            // explorer started again: every icon is added again (outside any borrow)
            let icons: Vec<NOTIFYICONDATAW> = SHELL.with(|cell| {
                cell.try_borrow().ok().map_or_else(Vec::new, |s| {
                    s.as_ref().map_or_else(Vec::new, |s| {
                        s.trays.values().map(|t| notify_data(hwnd, t)).collect()
                    })
                })
            });
            for data in icons {
                add_icon(data);
            }
            return LRESULT(0);
        }
        // SAFETY: the default handling of a message to this window.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// The scale of the display at `at` (physical px): positions go out in logical px of
    /// that display, as the monitor list counts them (spec 04.4 `MonitorList`).
    fn scale_at(at: POINT) -> f32 {
        // SAFETY: a point; the nearest display always exists.
        let monitor = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) };
        let (mut x, mut y) = (96u32, 96u32);
        // SAFETY: `x` and `y` are locals the call writes.
        let found = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut x, &raw mut y) };
        let dpi = if found.is_ok() {
            x
        } else {
            // SAFETY: no arguments; the system's DPI.
            unsafe { GetDpiForSystem() }
        };
        #[expect(clippy::cast_precision_loss, reason = "DPI values are small")]
        let scale = dpi.max(1) as f32 / 96.0;
        scale
    }

    /// A tray icon's message (version 4): event in the low word of `lparam`, the icon's
    /// number in the high word, the position in `wparam`.
    fn tray_message(wparam: WPARAM, lparam: LPARAM) {
        let word = |v: usize, shift: u32| u16::try_from((v >> shift) & 0xFFFF).unwrap_or(0);
        let (event, number) = (
            word(lparam.0.cast_unsigned(), 0),
            word(lparam.0.cast_unsigned(), 16),
        );
        // signed 16-bit screen coordinates
        let at = POINT {
            x: i32::from(word(wparam.0, 0).cast_signed()),
            y: i32::from(word(wparam.0, 16).cast_signed()),
        };
        let kind = match u32::from(event) {
            e if e == NIN_SELECT || e == (NIN_SELECT | NINF_KEY) => tray_event_kind::CLICK,
            WM_LBUTTONDBLCLK => tray_event_kind::DOUBLE_CLICK,
            WM_CONTEXTMENU => tray_event_kind::CONTEXT_CLICK,
            _ => return,
        };
        // a nested message while the state is borrowed is dropped, not a panic
        let found = SHELL.with(|cell| {
            let s = cell.try_borrow().ok()?;
            let s = s.as_ref()?;
            let (&tray, t) = s.trays.iter().find(|(_, t)| t.number == number)?;
            Some((
                tray,
                t.spec.menu.clone(),
                s.results.clone(),
                Arc::clone(&s.wake),
            ))
        });
        let Some((tray, menu, results, wake)) = found else {
            return;
        };
        let scale = scale_at(at);
        #[expect(clippy::cast_precision_loss, reason = "screen coordinates are small")]
        let position = [at.x as f32 / scale, at.y as f32 / scale];
        results.push(PlatformEvent::Tray {
            tray,
            kind,
            position,
        });
        wake();
        // spec 07 `tray_menu`: Windows shows it on the context click. Its modal loop runs on a
        // thread of its own, so the app's frame loop goes on while the menu is open.
        if kind == tray_event_kind::CONTEXT_CLICK && !menu.is_empty() {
            let _ = std::thread::Builder::new()
                .name("strata-tray-menu".into())
                .spawn(move || {
                    let Some(owner) = menu_window() else {
                        return;
                    };
                    let chosen = show_menu(owner, &menu, at);
                    // SAFETY: the window this thread made, destroyed once on it.
                    let _ = unsafe { DestroyWindow(owner) };
                    if let Some(item) = chosen {
                        results.push(PlatformEvent::TrayMenu { tray, item });
                        wake();
                    }
                });
        }
    }

    /// A hidden window that owns a tray menu on the menu's own thread.
    fn menu_window() -> Option<HWND> {
        // SAFETY: the module handle of this process; nothing is freed.
        let instance = unsafe { GetModuleHandleW(None) }.ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(menu_proc),
            hInstance: instance.into(),
            lpszClassName: w!("StrataTrayMenu"),
            ..WNDCLASSW::default()
        };
        // SAFETY: `class` is filled and its strings are static; registering it again fails
        // harmlessly and the class still exists.
        let _ = unsafe { RegisterClassW(&raw const class) };
        // SAFETY: a hidden top-level window of the registered class, never shown.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("StrataTrayMenu"),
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
        }
        .ok()
    }

    /// The menu owner's messages: all default.
    extern "system" fn menu_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: the default handling of a message to this window.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// A small round badge with `label` in it, as the taskbar's overlay icon.
    fn badge_icon(label: &str) -> Option<HICON> {
        // SAFETY: no arguments.
        let size =
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(SM_CXSMICON) }
                .clamp(16, 64);
        let side = u32::try_from(size).ok()?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).ok()?,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        // SAFETY: a memory device context, deleted below.
        let dc = unsafe { CreateCompatibleDC(None) };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `info` describes a top-down 32-bit DIB; the system allocates zeroed bits.
        let Ok(bitmap) = (unsafe {
            CreateDIBSection(
                Some(dc),
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                None,
                0,
            )
        }) else {
            // SAFETY: the context made above, deleted once.
            let _ = unsafe { DeleteDC(dc) };
            return None;
        };
        // SAFETY: selects the bitmap into the context; the old object goes back below.
        let old = unsafe { SelectObject(dc, bitmap.into()) };
        // SAFETY: a solid brush, deleted below.
        let brush = unsafe { CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x001C_2BC4)) };
        // SAFETY: selects the brush; the bitmap stays selected.
        let old_brush = unsafe { SelectObject(dc, brush.into()) };
        // SAFETY: a stock pen, never deleted.
        let pen = unsafe { GetStockObject(NULL_PEN) };
        // SAFETY: selects the stock pen.
        let old_pen = unsafe { SelectObject(dc, pen) };
        // SAFETY: draws into the selected bitmap.
        let _ = unsafe { Ellipse(dc, 0, 0, size + 1, size + 1) };
        let height = if label.chars().count() > 2 {
            size * 5 / 10
        } else {
            size * 7 / 10
        };
        // SAFETY: a font, deleted below.
        let font = unsafe {
            CreateFontW(
                -height,
                0,
                0,
                0,
                FW_BOLD.0.try_into().unwrap_or(700),
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe UI"),
            )
        };
        // SAFETY: selects the font.
        let old_font = unsafe { SelectObject(dc, font.into()) };
        // SAFETY: plain settings of the context.
        let _ = unsafe { SetBkMode(dc, TRANSPARENT) };
        // SAFETY: as above.
        let _ = unsafe { SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF)) };
        let mut text: Vec<u16> = label.encode_utf16().collect();
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: size,
            bottom: size,
        };
        // SAFETY: draws `text` into the bitmap within `rect`.
        let _ = unsafe {
            DrawTextW(
                dc,
                &mut text,
                &raw mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            )
        };
        // SAFETY: restores what was selected before, in reverse order.
        let _ = unsafe { SelectObject(dc, old_font) };
        // SAFETY: as above.
        let _ = unsafe { SelectObject(dc, old_pen) };
        // SAFETY: as above.
        let _ = unsafe { SelectObject(dc, old_brush) };
        // SAFETY: as above.
        let _ = unsafe { SelectObject(dc, old) };
        // GDI writes no alpha: what it drew is opaque, the rest stays clear
        let len = side as usize * side as usize * 4;
        let mut bgra = vec![0u8; len];
        if !bits.is_null() {
            // SAFETY: the DIB holds `len` bytes at `bits`, no longer selected anywhere.
            unsafe { std::ptr::copy_nonoverlapping(bits.cast::<u8>(), bgra.as_mut_ptr(), len) };
        }
        for px in bgra.chunks_exact_mut(4) {
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                px[3] = 255;
            }
        }
        // SAFETY: the objects made above, each deleted once and selected nowhere now.
        let _ = unsafe { DeleteObject(font.into()) };
        // SAFETY: as above.
        let _ = unsafe { DeleteObject(brush.into()) };
        free_bitmap(bitmap);
        // SAFETY: the context made above, deleted once.
        let _ = unsafe { DeleteDC(dc) };
        icon_from_bgra(&bgra, side, side)
    }

    /// The badge as the overlay icon of window `hwnd`'s taskbar button; `None` clears it.
    pub(in crate::platform) fn badge(hwnd: isize, label: Option<&str>) {
        let Some(list) = crate::platform::services::taskbar_list() else {
            return;
        };
        let hwnd = HWND(hwnd as *mut std::ffi::c_void);
        match label.and_then(|l| badge_icon(l).map(|icon| (l, icon))) {
            Some((label, icon)) => {
                let description = HSTRING::from(label);
                // SAFETY: `hwnd` is a top-level window of this process; the taskbar copies
                // the icon, which is destroyed after the call.
                let _ = unsafe { list.SetOverlayIcon(hwnd, icon, &description) };
                free_icon(icon);
            }
            None => {
                // SAFETY: no icon clears the overlay.
                let _ = unsafe { list.SetOverlayIcon(hwnd, HICON::default(), PCWSTR::null()) };
            }
        }
    }

    /// The id of this module's subclass of app windows.
    const BUTTON_WATCH: usize = 0x5354_5242;

    /// Watches window `hwnd` for its taskbar button: the badge can only be set once the
    /// button exists, and explorer makes it again when it restarts.
    pub(in crate::platform) fn watch_taskbar_button(hwnd: isize) {
        if BUTTON_CREATED.get() == 0 {
            // SAFETY: a static wide string.
            BUTTON_CREATED.set(unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) });
        }
        let hwnd = HWND(hwnd as *mut std::ffi::c_void);
        // SAFETY: `hwnd` is a window of this thread; the subclass goes away with it.
        let _ = unsafe { SetWindowSubclass(hwnd, Some(button_watch), BUTTON_WATCH, 0) };
    }

    /// Windows whose taskbar button was created since the last call.
    pub(in crate::platform) fn take_new_buttons() -> Vec<isize> {
        NEW_BUTTONS.with(|cell| {
            cell.try_borrow_mut()
                .map(|mut v| std::mem::take(&mut *v))
                .unwrap_or_default()
        })
    }

    extern "system" fn button_watch(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if msg != 0 && msg == BUTTON_CREATED.get() {
            NEW_BUTTONS.with(|cell| {
                if let Ok(mut v) = cell.try_borrow_mut()
                    && !v.contains(&(hwnd.0 as isize))
                {
                    v.push(hwnd.0 as isize);
                }
            });
        }
        if msg == WM_NCDESTROY {
            // SAFETY: removes this module's subclass from a window that goes away.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(button_watch), BUTTON_WATCH) };
        }
        // SAFETY: the next handler in the window's chain.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// `System.Title`: a jump list task's title.
    static PKEY_TITLE: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9),
        pid: 2,
    };
    /// `System.AppUserModel.IsDestListSeparator`: the task is a separator.
    static PKEY_SEPARATOR: PROPERTYKEY = PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
        pid: 6,
    };

    /// The jump list's writer: the newest list not yet written, and whether the thread runs.
    struct JumpListSlot {
        pending: Option<Vec<Task>>,
        running: bool,
    }

    /// Shared with the writer thread; at most one list waits, a newer one replaces it.
    static JUMP_LIST: Mutex<JumpListSlot> = Mutex::new(JumpListSlot {
        pending: None,
        running: false,
    });
    /// Wakes the writer thread when a list waits.
    static JUMP_LIST_READY: Condvar = Condvar::new();

    /// Makes `tasks` the tasks of the app's jump list (spec 17.5); none removes the app's own
    /// list. The shell writes the list to disk, so one writer thread, started at the first
    /// update, does it; while it writes, only the newest update waits, so one thread and at
    /// most one waiting list exist however often the tasks change.
    pub(in crate::platform) fn jump_list(tasks: &[Task]) {
        let mut slot = JUMP_LIST.lock().unwrap_or_else(PoisonError::into_inner);
        slot.pending = Some(tasks.to_vec());
        if slot.running {
            JUMP_LIST_READY.notify_one();
            return;
        }
        slot.running = true;
        drop(slot);
        let spawned = std::thread::Builder::new()
            .name("strata-jump-list".into())
            .spawn(jump_list_writer);
        if spawned.is_err() {
            // the next update tries again; the waiting list stays the newest one
            JUMP_LIST
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .running = false;
        }
    }

    /// The writer thread: writes the newest waiting list, then waits for the next one.
    fn jump_list_writer() {
        // SAFETY: this thread gets its own apartment for its whole life.
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        loop {
            let tasks = {
                let mut slot = JUMP_LIST.lock().unwrap_or_else(PoisonError::into_inner);
                loop {
                    if let Some(tasks) = slot.pending.take() {
                        break tasks;
                    }
                    slot = JUMP_LIST_READY
                        .wait(slot)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            };
            if com {
                // every COM object of the list is released when this returns
                let _ = commit_jump_list(&tasks);
            }
        }
    }

    /// Writes the app's jump list: `tasks` and the recent documents.
    fn commit_jump_list(tasks: &[Task]) -> windows::core::Result<()> {
        // SAFETY: DestinationList is a registered in-process class.
        let list: ICustomDestinationList =
            unsafe { CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER) }?;
        if tasks.is_empty() {
            // SAFETY: no app ID: the list of this process's own ID.
            return unsafe { list.DeleteList(PCWSTR::null()) };
        }
        let exe = std::env::current_exe().map_err(|_| windows::core::Error::from(E_FAIL))?;
        let exe = HSTRING::from(exe.as_os_str());
        let mut slots = 0u32;
        // SAFETY: `slots` is a local the call writes. The removed items are not needed: the
        // user cannot remove tasks.
        let _removed: IObjectArray = unsafe { list.BeginList(&raw mut slots) }?;
        let added = add_tasks(&list, tasks, &exe);
        if added.is_err() {
            // SAFETY: ends the list begun above and keeps the one shown.
            let _ = unsafe { list.AbortList() };
            return added;
        }
        // the recent documents stay in the list; refused when the app handles no file type
        // SAFETY: a known category of the list begun above.
        let _ = unsafe { list.AppendKnownCategory(KDC_RECENT) };
        // SAFETY: commits the list begun above.
        unsafe { list.CommitList() }
    }

    /// Adds `tasks` as the user tasks of `list`, begun by the caller.
    fn add_tasks(
        list: &ICustomDestinationList,
        tasks: &[Task],
        exe: &HSTRING,
    ) -> windows::core::Result<()> {
        // SAFETY: EnumerableObjectCollection is a registered in-process class.
        let collection: IObjectCollection =
            unsafe { CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER) }?;
        for task in tasks {
            let link = task_link(task, exe)?;
            // SAFETY: `link` is a live shell link; the collection keeps its own reference.
            unsafe { collection.AddObject(&link) }?;
        }
        let array: IObjectArray = collection.cast()?;
        // SAFETY: the tasks of the list the caller began.
        unsafe { list.AddUserTasks(&array) }
    }

    /// A property value of type `vt`.
    fn prop_value(vt: VARENUM, value: PROPVARIANT_0_0_0) -> PROPVARIANT {
        PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: value,
                }),
            },
        }
    }

    /// The shell link of one task: the running executable with [`TASK_ARGUMENT`].
    fn task_link(task: &Task, exe: &HSTRING) -> windows::core::Result<IShellLinkW> {
        // SAFETY: ShellLink is a registered in-process class.
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
        let store: IPropertyStore = link.cast()?;
        match task {
            Task::Separator => {
                let value = prop_value(
                    VT_BOOL,
                    PROPVARIANT_0_0_0 {
                        boolVal: VARIANT_TRUE,
                    },
                );
                // SAFETY: both point to locals; the store copies the value.
                unsafe { store.SetValue(&raw const PKEY_SEPARATOR, &raw const value) }?;
            }
            Task::Command { item, title } => {
                // SAFETY: `exe` is a NUL-terminated wide path; the link copies it.
                unsafe { link.SetPath(exe) }?;
                let arguments = HSTRING::from(format!("{TASK_ARGUMENT}{item}"));
                // SAFETY: as above.
                unsafe { link.SetArguments(&arguments) }?;
                // SAFETY: as above; the executable's first icon.
                unsafe { link.SetIconLocation(exe, 0) }?;
                // a property value's string belongs in COM memory: one in a Rust `Vec`
                // corrupted the process heap in the test VM
                let title = HSTRING::from(title.as_str());
                // SAFETY: `title` is NUL-terminated; the copy is freed by PropVariantClear.
                let copy = unsafe { SHStrDupW(&title) }?;
                let mut value = prop_value(VT_LPWSTR, PROPVARIANT_0_0_0 { pwszVal: copy });
                // SAFETY: both point to locals; the store copies the value.
                let set = unsafe { store.SetValue(&raw const PKEY_TITLE, &raw const value) };
                // SAFETY: frees the copy made above, once.
                let _ = unsafe { PropVariantClear(&raw mut value) };
                set?;
            }
        }
        // SAFETY: writes the values set above into the link.
        unsafe { store.Commit() }?;
        Ok(link)
    }

    /// Adds local documents to the system's recent list, which feeds the jump list.
    pub(in crate::platform) fn recent(paths: &[String]) {
        for path in paths {
            let wide = HSTRING::from(path.as_str());
            // SAFETY: `wide` is a NUL-terminated wide path, alive for the call.
            unsafe { SHAddToRecentDocs(SHARD_PATHW.0 as u32, Some(wide.as_ptr().cast())) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MenuEntry, Task, badge_label, jump_tasks, without_access_keys};
    use crate::schema::enums::menu_item_kind;

    fn entry(item: u32, label: &str, kind: u32, enabled: bool) -> MenuEntry {
        MenuEntry {
            item,
            label: label.to_owned(),
            kind,
            checked: false,
            enabled,
            children: Vec::new(),
        }
    }

    #[test]
    fn jump_list_tasks_are_enabled_commands_with_separators_between() {
        let normal = menu_item_kind::NORMAL;
        let separator = menu_item_kind::SEPARATOR;
        let entries = [
            entry(1, "", separator, true),
            entry(2, "&New window", normal, true),
            entry(3, "", separator, true),
            entry(4, "", separator, true),
            entry(5, "Header", menu_item_kind::HEADER, true),
            entry(6, "More", menu_item_kind::SUBMENU, true),
            entry(7, "Disabled", normal, false),
            entry(8, "Save && quit", menu_item_kind::CHECKBOX, true),
            entry(9, "&", normal, true),
            entry(10, "", separator, true),
        ];
        let command = |item: u32, title: &str| Task::Command {
            item,
            title: title.to_owned(),
        };
        assert_eq!(
            jump_tasks(&entries),
            [
                command(2, "New window"),
                Task::Separator,
                command(8, "Save & quit"),
            ]
        );
        // bounded
        let many: Vec<MenuEntry> = (0..100).map(|i| entry(i, "Task", normal, true)).collect();
        assert_eq!(jump_tasks(&many).len(), super::MAX_TASKS);
        assert_eq!(without_access_keys("a&&b&c&"), "a&bc");
    }

    #[test]
    fn badges_show_text_or_a_capped_count() {
        assert_eq!(badge_label(0, ""), None);
        assert_eq!(badge_label(7, "").as_deref(), Some("7"));
        assert_eq!(badge_label(250, "").as_deref(), Some("99+"));
        assert_eq!(badge_label(3, "new!").as_deref(), Some("new"));
    }
}
