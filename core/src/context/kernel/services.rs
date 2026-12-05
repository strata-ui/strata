//! Platform services in the kernel (spec 06.9, 17.5): `OPEN_URI`, `REVEAL_IN_FILE_MANAGER`,
//! `TASKBAR_PROGRESS`, `MESSAGE_BOX` and `FILE_DIALOG` become platform requests; their
//! answers come back as `DIALOG_RESULT`. Services the platform does not offer (`HAPTIC` on
//! the desktop, dialogs and notifications off Windows) report `UNSUPPORTED_ON_PLATFORM`
//! (info).
//! `BLUR` lives here too.

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::{Event, Payload};
use crate::parser::formats::{Cursor, string_list};
use crate::parser::{Batch, DataRef, Record, resolve, utf8};
use crate::platform::WindowOp;
use crate::platform::services::{FileDialogSpec, MessageBoxSpec, NotificationSpec, ServiceOp};
use crate::schema::enums::{file_dialog_kind, message_box_kind, platform, taskbar_state};
use crate::schema::{NodeType, event_type};

/// Longest text of a service request (URI, path, one dialog text or list entry).
const MAX_TEXT: usize = 64 << 10;
/// Most text one dialog spec decodes to, all its texts and list entries together.
const MAX_SPEC: usize = 1 << 20;
/// Most filters and buttons a dialog takes.
const MAX_ENTRIES: u32 = 64;
/// Dialogs open at the same time at most (spec 05.7 limits; each is a native window).
const MAX_DIALOGS: usize = 8;

/// Why a spec does not decode: the diagnostic code and a message.
type Refusal = (D, String);

fn short() -> Refusal {
    (D::MalformedData, "the structure is too short".into())
}

/// Reads a `DataRef` and resolves it in `area`.
fn bytes_at<'a>(c: &mut Cursor<'_>, area: &'a [u8], what: &str) -> Result<&'a [u8], Refusal> {
    let r = DataRef {
        offset: c.u32().map_err(|_| short())?,
        length: c.u32().map_err(|_| short())?,
    };
    resolve(area, r).map_err(|_| {
        (
            D::DataOutOfRange,
            format!("{what} lies outside the data area"),
        )
    })
}

/// Counts `len` against the spec's budget.
fn spend(budget: &mut usize, len: usize) -> Result<(), Refusal> {
    if len > MAX_TEXT || len > *budget {
        return Err((
            D::LimitExceeded,
            "the dialog's texts are too long (spec 05.7)".into(),
        ));
    }
    *budget -= len;
    Ok(())
}

/// The UTF-8 text a `DataRef` in a structure points to.
fn text_at(c: &mut Cursor<'_>, area: &[u8], budget: &mut usize) -> Result<String, Refusal> {
    let bytes = bytes_at(c, area, "a text")?;
    spend(budget, bytes.len())?;
    utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| (D::MalformedData, "a text is not UTF-8".into()))
}

/// A `StringList` a `DataRef` in a structure points to.
fn list_at(c: &mut Cursor<'_>, area: &[u8], budget: &mut usize) -> Result<Vec<String>, Refusal> {
    let bytes = bytes_at(c, area, "a list")?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let list = string_list(&mut Cursor::new(bytes))
        .map_err(|_| (D::MalformedData, "a malformed StringList".into()))?;
    if list.len() > MAX_ENTRIES as usize {
        return Err((D::LimitExceeded, "too many entries".into()));
    }
    let mut out = Vec::with_capacity(list.len());
    for s in list {
        spend(budget, s.len())?;
        out.push(s.to_owned());
    }
    Ok(out)
}

/// Decodes a `MessageBoxSpec` (spec 04.4); the button indices must name buttons.
///
/// # Errors
///
/// The code and message for a short structure, references outside the data area, bad
/// UTF-8, texts over the limits or indices without a button.
pub(super) fn message_box_spec(entry: &[u8], area: &[u8]) -> Result<MessageBoxSpec, Refusal> {
    let mut c = Cursor::new(entry);
    let mut budget = MAX_SPEC;
    let spec = MessageBoxSpec {
        title: text_at(&mut c, area, &mut budget)?,
        message: text_at(&mut c, area, &mut budget)?,
        detail: text_at(&mut c, area, &mut budget)?,
        buttons: list_at(&mut c, area, &mut budget)?,
        default_button: c.u32().map_err(|_| short())?,
        cancel_button: c.u32().map_err(|_| short())?,
        core: false,
    };
    // no buttons: one OK button (spec 04.4)
    let count = u32::try_from(spec.buttons.len().max(1)).unwrap_or(u32::MAX);
    if spec.default_button >= count || spec.cancel_button >= count {
        return Err((D::InvalidValue, "a button index names no button".into()));
    }
    Ok(spec)
}

/// Decodes a `FileDialogSpec` with its `FilterList` (spec 04.4).
///
/// # Errors
///
/// As [`message_box_spec`], and for a malformed filter list.
pub(super) fn file_dialog_spec(entry: &[u8], area: &[u8]) -> Result<FileDialogSpec, Refusal> {
    let mut c = Cursor::new(entry);
    let mut budget = MAX_SPEC;
    let title = text_at(&mut c, area, &mut budget)?;
    let start_directory = text_at(&mut c, area, &mut budget)?;
    let default_name = text_at(&mut c, area, &mut budget)?;
    let list = bytes_at(&mut c, area, "the filter list")?;
    let mut filters = Vec::new();
    if !list.is_empty() {
        let mut f = Cursor::new(list);
        let count = f
            .count(16)
            .map_err(|_| (D::MalformedData, "a malformed FilterList".into()))?;
        if count > MAX_ENTRIES {
            return Err((D::LimitExceeded, "too many filters".into()));
        }
        for _ in 0..count {
            let name = text_at(&mut f, area, &mut budget)?;
            let patterns = list_at(&mut f, area, &mut budget)?;
            filters.push((name, patterns));
        }
    }
    Ok(FileDialogSpec {
        title,
        start_directory,
        default_name,
        filters,
    })
}

/// Most actions a notification takes (spec 04.4).
const MAX_ACTIONS: usize = 3;

/// Decodes a `NotificationSpec` (spec 04.4) and its `icon` resource ID; the icon's image is
/// for the caller to add. Flag bits other than silent (0) and sticky (1) are ignored.
///
/// # Errors
///
/// As [`message_box_spec`], and for more than three actions.
pub(super) fn notification_spec(
    entry: &[u8],
    area: &[u8],
) -> Result<(NotificationSpec, u32), Refusal> {
    let mut c = Cursor::new(entry);
    let mut budget = MAX_SPEC;
    let title = text_at(&mut c, area, &mut budget)?;
    let body = text_at(&mut c, area, &mut budget)?;
    let icon = c.u32().map_err(|_| short())?;
    let flags = c.u32().map_err(|_| short())?;
    let actions = list_at(&mut c, area, &mut budget)?;
    if actions.len() > MAX_ACTIONS {
        return Err((
            D::LimitExceeded,
            format!("at most {MAX_ACTIONS} actions (spec 04.4)"),
        ));
    }
    let tag = text_at(&mut c, area, &mut budget)?;
    let spec = NotificationSpec {
        title,
        body,
        icon: None,
        silent: flags & 1 != 0,
        sticky: flags & 2 != 0,
        actions,
        tag,
    };
    Ok((spec, icon))
}

/// The scheme of `uri` (`scheme:` per RFC 3986); a drive letter is a path, not a scheme.
fn has_scheme(uri: &str) -> Option<&str> {
    let (scheme, _) = uri.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    (first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        && scheme.len() > 1)
        .then_some(scheme)
}

/// Whether `path` is an absolute path on a local disk: no network share or device (rule
/// N7: resolving one would make the core open a connection) and no option-like start.
pub(super) fn is_local_path(path: &str) -> bool {
    let p = std::path::Path::new(path);
    if cfg!(target_os = "windows") {
        use std::path::{Component, Prefix};
        matches!(
            p.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        ) && p.is_absolute()
    } else {
        path.starts_with('/') && !path.starts_with("//")
    }
}

impl Kernel {
    /// The UTF-8 text a record's `v` points to.
    fn record_text(batch: &Batch, r: &Record, what: &str) -> Result<String, Diagnostic> {
        let bytes = batch.data(r.data_ref()).map_err(|_| {
            diag(
                D::DataOutOfRange,
                r.node,
                format!("{what}: the text lies outside the data area"),
            )
        })?;
        if bytes.is_empty() || bytes.len() > MAX_TEXT {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("{what}: empty or too long"),
            ));
        }
        utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| diag(D::MalformedData, r.node, format!("{what}: not UTF-8")))
    }

    /// Whether this platform shows dialogs and taskbar progress (Windows today).
    fn dialogs_supported(&self) -> bool {
        self.info.platform == platform::WINDOWS
    }

    /// `BLUR` (spec 06.7): the node loses focus if it has it.
    pub(super) fn blur_command(&mut self, r: Record) -> Result<(), Diagnostic> {
        let slot = self.slot(r.node)?;
        if let Some(window) = self.window_of_slot(slot)
            && self.focus_of_window(window) == Some(r.node)
        {
            self.blur_window(window, true);
        }
        Ok(())
    }

    /// `OPEN_URI` (spec 06.9, 26.2): a URI with a scheme; `javascript:` and `data:` are
    /// refused, every other scheme is the app's responsibility.
    pub(super) fn open_uri(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let uri = Self::record_text(batch, &r, "OPEN_URI")?;
        match has_scheme(&uri) {
            Some(s) if s.eq_ignore_ascii_case("javascript") || s.eq_ignore_ascii_case("data") => {
                Err(diag(
                    D::PermissionDenied,
                    0,
                    format!("OPEN_URI: {s}: URIs are always refused (spec 26.2)"),
                ))
            }
            Some(_) => {
                self.ops.push(WindowOp::Service(ServiceOp::OpenUri(uri)));
                Ok(())
            }
            None => Err(diag(D::InvalidValue, 0, "OPEN_URI: a URI needs a scheme")),
        }
    }

    /// `REVEAL_IN_FILE_MANAGER` (spec 06.9): an absolute path on a local disk.
    pub(super) fn reveal(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let path = Self::record_text(batch, &r, "REVEAL_IN_FILE_MANAGER")?;
        if !is_local_path(&path) {
            return Err(diag(
                D::InvalidValue,
                0,
                "REVEAL_IN_FILE_MANAGER: needs an absolute path on a local disk (rule N7)",
            ));
        }
        self.ops.push(WindowOp::Service(ServiceOp::Reveal(path)));
        Ok(())
    }

    /// `TASKBAR_PROGRESS` (spec 06.9): window, state `a`, progress `f32[0]`.
    pub(super) fn taskbar_progress(&mut self, r: Record) -> Result<Option<Diagnostic>, Diagnostic> {
        if r.node == 0 {
            return Err(diag(
                D::WrongNodeType,
                0,
                "TASKBAR_PROGRESS: needs a window",
            ));
        }
        self.window_node(r.node, "TASKBAR_PROGRESS")?;
        if r.a > taskbar_state::INDETERMINATE {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("TASKBAR_PROGRESS: unknown state {}", r.a),
            ));
        }
        if !self.dialogs_supported() {
            return Ok(Some(Self::service_unsupported(&r, "TASKBAR_PROGRESS")));
        }
        self.ops.push(WindowOp::Service(ServiceOp::TaskbarProgress(
            r.node,
            r.a,
            r.v_f32(0),
        )));
        Ok(None)
    }

    /// A window node, or 0 for none.
    fn window_node(&self, node: u32, what: &str) -> Result<(), Diagnostic> {
        if node == 0 {
            return Ok(());
        }
        let slot = self.slot(node)?;
        if self.nodes.node_type(slot) == Some(NodeType::Window) {
            Ok(())
        } else {
            Err(diag(
                D::WrongNodeType,
                node,
                format!("{what}: node {node} is no window"),
            ))
        }
    }

    /// A dialog may open: fewer than [`MAX_DIALOGS`] are open; it is counted from now.
    fn dialog_opens(&mut self, r: &Record, what: &str) -> Result<(), Diagnostic> {
        if self.dialogs.len() >= MAX_DIALOGS {
            return Err(diag(
                D::LimitExceeded,
                r.node,
                format!("{what}: {MAX_DIALOGS} dialogs are open already (spec 05.7)"),
            ));
        }
        self.dialogs.push(r.b);
        Ok(())
    }

    /// `MESSAGE_BOX` (spec 06.9): kind `a`, request `b`, `MessageBoxSpec` in `v`. Off
    /// Windows the answer is `unsupported`, with an info diagnostic.
    pub(super) fn message_box(
        &mut self,
        batch: &Batch,
        r: Record,
    ) -> Result<Option<Diagnostic>, Diagnostic> {
        self.window_node(r.node, "MESSAGE_BOX")?;
        if r.a > message_box_kind::QUESTION {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("MESSAGE_BOX: unknown kind {}", r.a),
            ));
        }
        let entry = batch.data(r.data_ref()).map_err(|_| {
            diag(
                D::DataOutOfRange,
                r.node,
                "MESSAGE_BOX: spec outside the data area",
            )
        })?;
        let spec = message_box_spec(entry, batch.data_area())
            .map_err(|(code, m)| diag(code, r.node, format!("MESSAGE_BOX: {m}")))?;
        self.dialog_opens(&r, "MESSAGE_BOX")?;
        self.ops.push(WindowOp::Service(ServiceOp::MessageBox(
            r.b, r.node, r.a, spec,
        )));
        Ok((!self.dialogs_supported()).then(|| Self::service_unsupported(&r, "MESSAGE_BOX")))
    }

    /// `FILE_DIALOG` (spec 06.9): kind `a`, request `b`, `FileDialogSpec` in `v`; the start
    /// folder, if any, is an absolute path on a local disk.
    pub(super) fn file_dialog(
        &mut self,
        batch: &Batch,
        r: Record,
    ) -> Result<Option<Diagnostic>, Diagnostic> {
        self.window_node(r.node, "FILE_DIALOG")?;
        if r.a > file_dialog_kind::SAVE_FILE {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("FILE_DIALOG: unknown kind {}", r.a),
            ));
        }
        let entry = batch.data(r.data_ref()).map_err(|_| {
            diag(
                D::DataOutOfRange,
                r.node,
                "FILE_DIALOG: spec outside the data area",
            )
        })?;
        let spec = file_dialog_spec(entry, batch.data_area())
            .map_err(|(code, m)| diag(code, r.node, format!("FILE_DIALOG: {m}")))?;
        if !spec.start_directory.is_empty() && !is_local_path(&spec.start_directory) {
            return Err(diag(
                D::InvalidValue,
                r.node,
                "FILE_DIALOG: the start folder must be an absolute path on a local disk (rule N7)",
            ));
        }
        self.dialog_opens(&r, "FILE_DIALOG")?;
        self.ops.push(WindowOp::Service(ServiceOp::FileDialog(
            r.b, r.node, r.a, spec,
        )));
        Ok((!self.dialogs_supported()).then(|| Self::service_unsupported(&r, "FILE_DIALOG")))
    }

    /// A service this platform does not offer, such as `HAPTIC` on the desktop (spec 06.9:
    /// `UNSUPPORTED_ON_PLATFORM` as info, no effect).
    pub(super) fn service_unsupported(r: &Record, name: &str) -> Diagnostic {
        diag(
            D::UnsupportedOnPlatform,
            r.node,
            format!("{name}: not offered on this platform (spec 17.5)"),
        )
    }

    /// A dialog ended: `DIALOG_RESULT` with status, request, button and paths (spec 08).
    pub(super) fn dialog_result(
        &mut self,
        request: u32,
        status: u32,
        button: u32,
        paths: &[String],
    ) {
        if let Some(i) = self.dialogs.iter().position(|d| *d == request) {
            self.dialogs.remove(i);
        }
        let mut e = Event::new(event_type::DIALOG_RESULT);
        e.a = status;
        e.b = request;
        e.v[0] = button;
        if !paths.is_empty() {
            let list = crate::parser::formats::encode_string_list(paths);
            e.data = Some(Payload::plain(&list));
        }
        self.events.push(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_need_a_scheme_and_drive_letters_are_paths() {
        assert_eq!(has_scheme("https://strata.dev"), Some("https"));
        assert_eq!(has_scheme("mailto:a@b.c"), Some("mailto"));
        assert_eq!(has_scheme("C:\\x.exe"), None);
        assert_eq!(has_scheme("notes.txt"), None);
        assert_eq!(has_scheme("1x:y"), None);
        assert!(!is_local_path("relative/file.txt"));
        assert!(!is_local_path("//server/share/x"));
        assert!(!is_local_path("\\\\server\\share\\x"));
        assert!(!is_local_path("-x"));
        let local = if cfg!(target_os = "windows") {
            "C:\\x.txt"
        } else {
            "/tmp/x.txt"
        };
        assert!(is_local_path(local));
    }

    #[test]
    fn dialog_specs_decode_and_refuse_bad_input() {
        // area: "T" at 0, "M" at 4, a StringList ["Yes", "No"] at 8
        let mut area = Vec::new();
        area.extend(b"T\0\0\0M\0\0\0");
        area.extend(2u32.to_le_bytes());
        area.extend(3u32.to_le_bytes());
        area.extend(b"Yes\0");
        area.extend(2u32.to_le_bytes());
        area.extend(b"No\0\0");
        let mut entry = Vec::new();
        for w in [0u32, 1, 4, 1, 0, 0, 8, 20, 1, 1] {
            entry.extend(w.to_le_bytes());
        }
        let spec = message_box_spec(&entry, &area);
        assert_eq!(
            spec,
            Ok(MessageBoxSpec {
                title: "T".into(),
                message: "M".into(),
                detail: String::new(),
                buttons: vec!["Yes".into(), "No".into()],
                default_button: 1,
                cancel_button: 1,
                core: false,
            })
        );
        assert!(message_box_spec(&entry[..36], &area).is_err());
        // a cancel index without its button
        let mut bad = entry.clone();
        bad[36] = 5;
        assert_eq!(
            message_box_spec(&bad, &area).map_err(|e| e.0),
            Err(D::InvalidValue)
        );
        let mut far = entry.clone();
        far[0] = 200;
        assert!(message_box_spec(&far, &area).is_err());
        // a file dialog without filters
        let mut fd = Vec::new();
        for w in [0u32, 1, 0, 0, 0, 0, 0, 0] {
            fd.extend(w.to_le_bytes());
        }
        assert_eq!(
            file_dialog_spec(&fd, &area).map(|s| s.title),
            Ok("T".to_owned())
        );
    }
}
