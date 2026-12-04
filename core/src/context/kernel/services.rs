//! Platform services in the kernel (spec 06.9, 17.5): `OPEN_URI`, `REVEAL_IN_FILE_MANAGER`,
//! `TASKBAR_PROGRESS`, `MESSAGE_BOX` and `FILE_DIALOG` become platform requests; their
//! answers come back as `DIALOG_RESULT`. Services the platform does not offer (`NOTIFY`,
//! `HAPTIC` on the desktop) report `UNSUPPORTED_ON_PLATFORM` (info) and do nothing.
//! `BLUR` lives here too.

use super::{D, Diagnostic, Kernel, diag};
use crate::context::events::{Event, Payload};
use crate::parser::formats::{Cursor, string_list};
use crate::parser::{Batch, DataRef, Record, resolve, utf8};
use crate::platform::WindowOp;
use crate::platform::services::{FileDialogSpec, MessageBoxSpec, ServiceOp};
use crate::schema::enums::{file_dialog_kind, message_box_kind, taskbar_state};
use crate::schema::{NodeType, event_type};

/// Longest text of a service request (URI, path, dialog texts).
const MAX_TEXT: usize = 64 << 10;
/// Most filters and buttons a dialog takes.
const MAX_ENTRIES: u32 = 64;

/// The UTF-8 text a `DataRef` in a structure points to.
fn text_at(c: &mut Cursor<'_>, area: &[u8]) -> Result<String, String> {
    let r = DataRef {
        offset: c.u32().map_err(|_| "the structure is too short")?,
        length: c.u32().map_err(|_| "the structure is too short")?,
    };
    let bytes = resolve(area, r).map_err(|_| "a text lies outside the data area")?;
    if bytes.len() > MAX_TEXT {
        return Err("a text is too long".into());
    }
    utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| "a text is not UTF-8".into())
}

/// A `StringList` a `DataRef` in a structure points to.
fn list_at(c: &mut Cursor<'_>, area: &[u8]) -> Result<Vec<String>, String> {
    let r = DataRef {
        offset: c.u32().map_err(|_| "the structure is too short")?,
        length: c.u32().map_err(|_| "the structure is too short")?,
    };
    let bytes = resolve(area, r).map_err(|_| "a list lies outside the data area")?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let list = string_list(&mut Cursor::new(bytes)).map_err(|_| "a malformed StringList")?;
    if list.len() > MAX_ENTRIES as usize {
        return Err("too many entries".into());
    }
    Ok(list.into_iter().map(str::to_owned).collect())
}

/// Decodes a `MessageBoxSpec` (spec 04.4).
///
/// # Errors
///
/// A message for a short structure, references outside the data area or bad UTF-8.
pub(super) fn message_box_spec(entry: &[u8], area: &[u8]) -> Result<MessageBoxSpec, String> {
    let mut c = Cursor::new(entry);
    Ok(MessageBoxSpec {
        title: text_at(&mut c, area)?,
        message: text_at(&mut c, area)?,
        detail: text_at(&mut c, area)?,
        buttons: list_at(&mut c, area)?,
        default_button: c.u32().map_err(|_| "the structure is too short")?,
        cancel_button: c.u32().map_err(|_| "the structure is too short")?,
    })
}

/// Decodes a `FileDialogSpec` with its `FilterList` (spec 04.4).
///
/// # Errors
///
/// As [`message_box_spec`], and for a malformed filter list.
pub(super) fn file_dialog_spec(entry: &[u8], area: &[u8]) -> Result<FileDialogSpec, String> {
    let mut c = Cursor::new(entry);
    let title = text_at(&mut c, area)?;
    let start_directory = text_at(&mut c, area)?;
    let default_name = text_at(&mut c, area)?;
    let r = DataRef {
        offset: c.u32().map_err(|_| "the structure is too short")?,
        length: c.u32().map_err(|_| "the structure is too short")?,
    };
    let list = resolve(area, r).map_err(|_| "the filters lie outside the data area")?;
    let mut filters = Vec::new();
    if !list.is_empty() {
        let mut f = Cursor::new(list);
        let count = f.count(16).map_err(|_| "a malformed FilterList")?;
        if count > MAX_ENTRIES {
            return Err("too many filters".into());
        }
        for _ in 0..count {
            let name = text_at(&mut f, area)?;
            let patterns = list_at(&mut f, area)?;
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

/// Whether `uri` names a scheme (`scheme:` per RFC 3986), which `OPEN_URI` needs.
fn has_scheme(uri: &str) -> Option<&str> {
    let (scheme, _) = uri.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    (first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        // a drive letter is a path, not a scheme
        && scheme.len() > 1)
        .then_some(scheme)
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

    /// `OPEN_URI` (spec 06.9): a URI with a scheme; `file:` is left to
    /// `REVEAL_IN_FILE_MANAGER`, so no program is started by path.
    pub(super) fn open_uri(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let uri = Self::record_text(batch, &r, "OPEN_URI")?;
        match has_scheme(&uri) {
            Some(s) if !s.eq_ignore_ascii_case("file") => {
                self.ops.push(WindowOp::Service(ServiceOp::OpenUri(uri)));
                Ok(())
            }
            _ => Err(diag(
                D::InvalidValue,
                0,
                "OPEN_URI: needs a URI with a scheme other than file: (spec 17.5)",
            )),
        }
    }

    /// `REVEAL_IN_FILE_MANAGER` (spec 06.9).
    pub(super) fn reveal(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        let path = Self::record_text(batch, &r, "REVEAL_IN_FILE_MANAGER")?;
        self.ops.push(WindowOp::Service(ServiceOp::Reveal(path)));
        Ok(())
    }

    /// `TASKBAR_PROGRESS` (spec 06.9): state `a`, progress `f32[0]`.
    pub(super) fn taskbar_progress(&mut self, r: Record) -> Result<(), Diagnostic> {
        self.window_node(r.node, "TASKBAR_PROGRESS")?;
        if r.a > taskbar_state::INDETERMINATE {
            return Err(diag(
                D::InvalidValue,
                r.node,
                format!("TASKBAR_PROGRESS: unknown state {}", r.a),
            ));
        }
        self.ops.push(WindowOp::Service(ServiceOp::TaskbarProgress(
            r.node,
            r.a,
            r.v_f32(0),
        )));
        Ok(())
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

    /// `MESSAGE_BOX` (spec 06.9): kind `a`, request `b`, `MessageBoxSpec` in `v`.
    pub(super) fn message_box(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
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
            .map_err(|m| diag(D::MalformedData, r.node, format!("MESSAGE_BOX: {m}")))?;
        self.ops.push(WindowOp::Service(ServiceOp::MessageBox(
            r.b, r.node, r.a, spec,
        )));
        Ok(())
    }

    /// `FILE_DIALOG` (spec 06.9): kind `a`, request `b`, `FileDialogSpec` in `v`.
    pub(super) fn file_dialog(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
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
            .map_err(|m| diag(D::MalformedData, r.node, format!("FILE_DIALOG: {m}")))?;
        self.ops.push(WindowOp::Service(ServiceOp::FileDialog(
            r.b, r.node, r.a, spec,
        )));
        Ok(())
    }

    /// `NOTIFY`, `NOTIFY_WITHDRAW` and `HAPTIC`, which this desktop core does not offer
    /// (spec 06.9: `UNSUPPORTED_ON_PLATFORM` as info, no effect).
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
        let mut e = Event::new(event_type::DIALOG_RESULT);
        e.a = status;
        e.b = request;
        e.v[0] = button;
        if !paths.is_empty() {
            // spec 04.4 StringList: count, then length, bytes and padding per entry
            let mut list = Vec::new();
            list.extend(u32::try_from(paths.len()).unwrap_or(0).to_le_bytes());
            for p in paths {
                list.extend(u32::try_from(p.len()).unwrap_or(0).to_le_bytes());
                list.extend(p.as_bytes());
                list.resize(list.len().next_multiple_of(4), 0);
            }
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
            })
        );
        assert!(message_box_spec(&entry[..36], &area).is_err());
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
