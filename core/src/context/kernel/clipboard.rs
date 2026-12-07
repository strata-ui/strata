//! The clipboard in the kernel (spec 17.5): `CLIPBOARD_WRITE`, the queries `clipboard_read` and
//! `clipboard_formats`, and the text inputs' cut, copy and paste (spec 12.7).

use super::{D, Diagnostic, Kernel, data_diag, diag};
use crate::context::events::{Event, PayloadWriter};
use crate::parser::{Batch, DataRef, Record, formats, utf8};
use crate::platform::clipboard::{ClipError, ClipItem, Clipboard};
use crate::schema::enums::{clipboard_format, query_status};

impl Kernel {
    /// Replaces the clipboard (the context picks the system's outside headless mode).
    pub fn set_clipboard(&mut self, clipboard: Box<dyn Clipboard>) {
        self.clipboard = clipboard;
    }

    /// `CLIPBOARD_WRITE` (spec 06.6): v = `DataRef` to `ClipboardData`.
    pub(super) fn clipboard_write(&mut self, batch: &Batch, r: Record) -> Result<(), Diagnostic> {
        const WHAT: &str = "CLIPBOARD_WRITE data";
        let entry = batch
            .data(r.data_ref())
            .map_err(|e| data_diag(e, r.node, WHAT))?;
        let entries = formats::clipboard_data(entry, batch.data_area())
            .map_err(|e| data_diag(e, r.node, WHAT))?;
        let mut items = Vec::with_capacity(entries.len());
        for (format, mime, data) in entries {
            if format > clipboard_format::CUSTOM {
                return Err(diag(
                    D::InvalidValue,
                    r.node,
                    format!("CLIPBOARD_WRITE: unknown ClipboardFormat {format}"),
                ));
            }
            if format == clipboard_format::CUSTOM && mime.is_empty() {
                return Err(diag(
                    D::InvalidValue,
                    r.node,
                    "CLIPBOARD_WRITE: custom needs a MIME type".to_owned(),
                ));
            }
            // spec 04.4: text formats are UTF-8
            if matches!(
                format,
                clipboard_format::TEXT | clipboard_format::HTML | clipboard_format::RTF
            ) {
                utf8(data).map_err(|e| data_diag(e, r.node, WHAT))?;
            }
            if let clipboard_format::FILE_LIST | clipboard_format::URI_LIST = format {
                formats::string_list(&mut formats::Cursor::new(data))
                    .map_err(|e| data_diag(e, r.node, WHAT))?;
            }
            items.push(ClipItem {
                format,
                mime: mime.to_owned(),
                data: data.to_vec(),
            });
        }
        match self.clipboard.write(&items) {
            Ok(()) => Ok(()),
            Err(ClipError::Unsupported) => Err(diag(
                D::UnsupportedOnPlatform,
                r.node,
                "CLIPBOARD_WRITE: the clipboard holds none of these formats".to_owned(),
            )),
            // the system clipboard is busy or not reachable: the system refused the write
            Err(ClipError::Failed) => Err(diag(
                D::PermissionDenied,
                r.node,
                "CLIPBOARD_WRITE: the system clipboard refused the write".to_owned(),
            )),
        }
    }

    /// The query `clipboard_read` (spec 09.3): u32[0] format, u32[2..3] MIME type for
    /// `custom`.
    pub(super) fn clipboard_read_query(&mut self, batch: &Batch, r: Record, e: &mut Event) {
        let format = r.v_u32(0);
        let mime = if format == clipboard_format::CUSTOM {
            let bytes = batch.data(DataRef {
                offset: r.v_u32(2),
                length: r.v_u32(3),
            });
            let Some(mime) = bytes.ok().and_then(|b| utf8(b).ok()) else {
                e.a = query_status::FAILED;
                return;
            };
            mime
        } else {
            ""
        };
        if format > clipboard_format::CUSTOM {
            e.a = query_status::FAILED;
            return;
        }
        match self.clipboard.read(format, mime) {
            Ok(Some(bytes)) => e.data = Some(crate::context::events::Payload::plain(&bytes)),
            Ok(None) => e.a = query_status::NOT_FOUND,
            Err(ClipError::Unsupported) => e.a = query_status::UNSUPPORTED,
            // `denied` is for a missing user gesture on the web (spec 09.1)
            Err(ClipError::Failed) => e.a = query_status::FAILED,
        }
    }

    /// The query `clipboard_formats` (spec 09.3): a `FormatList`.
    pub(super) fn clipboard_formats_query(&mut self, e: &mut Event) {
        let formats = self.clipboard.formats();
        let mut w = PayloadWriter::default();
        w.u32(u32::try_from(formats.len()).unwrap_or(0));
        for (format, mime) in &formats {
            w.u32(*format).data_ref(mime.as_bytes());
        }
        e.data = Some(w.finish());
    }

    /// Copy and cut of a text input put plain text on the clipboard.
    pub(super) fn clipboard_put_text(&mut self, text: &str) {
        let _ = self.clipboard.write(&[ClipItem {
            format: clipboard_format::TEXT,
            mime: String::new(),
            data: text.as_bytes().to_vec(),
        }]);
    }

    /// Paste reads plain text only (spec 12.7: formatting is removed); Windows and classic
    /// macOS line ends become `\n`.
    pub(super) fn clipboard_text(&mut self) -> Option<String> {
        let bytes = self.clipboard.read(clipboard_format::TEXT, "").ok()??;
        let text = String::from_utf8(bytes).ok()?;
        Some(text.replace("\r\n", "\n").replace('\r', "\n"))
    }
}
