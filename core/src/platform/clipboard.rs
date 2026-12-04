//! The clipboard (spec 17.5): the system's through arboard on desktop platforms, one in memory
//! for headless contexts. Clipboard content comes from other apps and is untrusted (spec 26.1):
//! reads are capped at [`MAX_CLIPBOARD`].

use crate::schema::enums::clipboard_format;

/// The largest content a read returns: the string limit of spec 05.7.
pub const MAX_CLIPBOARD: usize = 16 << 20;

/// One format of clipboard content (spec 04.4 `ClipboardData`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipItem {
    /// `ClipboardFormat`.
    pub format: u32,
    /// The MIME type of `custom`, empty otherwise.
    pub mime: String,
    /// The content: UTF-8 for `text`, `html` and `rtf`, a `StringList` for `file_list` and
    /// `uri_list`, PNG bytes for `png`.
    pub data: Vec<u8>,
}

/// Why the clipboard did not do what was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipError {
    /// The platform's clipboard cannot hold this format.
    Unsupported,
    /// The platform's clipboard is not reachable, busy, or the content is unusable (too
    /// large, not convertible).
    Failed,
}

/// A clipboard. Reads happen only on an explicit request (spec 26.3: no monitoring).
pub trait Clipboard: std::fmt::Debug + Send {
    /// Replaces the content with `items`, all formats of one piece of content; no items
    /// clear it. Formats the clipboard cannot hold are left out.
    ///
    /// # Errors
    ///
    /// [`ClipError::Unsupported`] when none of the formats can be written.
    fn write(&mut self, items: &[ClipItem]) -> Result<(), ClipError>;

    /// The content in `format` (`mime` for `custom`); `None` when the clipboard has none.
    ///
    /// # Errors
    ///
    /// [`ClipError`] when the format cannot be read or the read failed.
    fn read(&mut self, format: u32, mime: &str) -> Result<Option<Vec<u8>>, ClipError>;

    /// The formats the content is available in, with the MIME type of `custom` ones.
    fn formats(&mut self) -> Vec<(u32, String)>;
}

/// A clipboard that lives in the context: headless contexts and the web until spec 20.
#[derive(Debug, Default)]
pub struct Memory(Vec<ClipItem>);

impl Clipboard for Memory {
    fn write(&mut self, items: &[ClipItem]) -> Result<(), ClipError> {
        self.0 = items.to_vec();
        Ok(())
    }

    fn read(&mut self, format: u32, mime: &str) -> Result<Option<Vec<u8>>, ClipError> {
        Ok(self
            .0
            .iter()
            .find(|i| i.format == format && (format != clipboard_format::CUSTOM || i.mime == mime))
            .map(|i| i.data.clone()))
    }

    fn formats(&mut self) -> Vec<(u32, String)> {
        self.0.iter().map(|i| (i.format, i.mime.clone())).collect()
    }
}

/// The clipboard of a new context: the system's outside headless mode on desktop platforms
/// (arboard has no Android backend; iOS follows after 1.0, spec 17.6).
pub fn for_context(headless: bool) -> Box<dyn Clipboard> {
    #[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
    if !headless {
        return Box::new(system::System::default());
    }
    let _ = headless;
    Box::new(Memory::default())
}

/// Encodes paths or URIs as a `StringList` (spec 04.4).
#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
fn string_list<S: AsRef<str>>(items: &[S]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(u32::try_from(items.len()).unwrap_or(0).to_le_bytes());
    for item in items {
        let bytes = item.as_ref().as_bytes();
        out.extend(u32::try_from(bytes.len()).unwrap_or(0).to_le_bytes());
        out.extend(bytes);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
mod system {
    use std::path::PathBuf;

    use super::{ClipError, ClipItem, Clipboard, MAX_CLIPBOARD, string_list};
    use crate::parser::formats::{self, Cursor};
    use crate::schema::enums::clipboard_format;

    /// The system clipboard through arboard: `text`, `html` (with `text` as its plain
    /// alternative) and `file_list`. Opened on first use and kept, because on X11 the content
    /// lives as long as the clipboard object.
    #[derive(Default)]
    pub(super) struct System(Option<arboard::Clipboard>);

    impl std::fmt::Debug for System {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("System")
        }
    }

    impl System {
        fn open(&mut self) -> Result<&mut arboard::Clipboard, ClipError> {
            if self.0.is_none() {
                self.0 = Some(arboard::Clipboard::new().map_err(|_| ClipError::Failed)?);
            }
            self.0.as_mut().ok_or(ClipError::Failed)
        }
    }

    fn content<T>(r: Result<T, arboard::Error>) -> Result<Option<T>, ClipError> {
        match r {
            Ok(v) => Ok(Some(v)),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(_) => Err(ClipError::Failed),
        }
    }

    fn capped(bytes: Vec<u8>) -> Result<Option<Vec<u8>>, ClipError> {
        if bytes.len() > MAX_CLIPBOARD {
            return Err(ClipError::Failed);
        }
        Ok(Some(bytes))
    }

    impl Clipboard for System {
        fn write(&mut self, items: &[ClipItem]) -> Result<(), ClipError> {
            let find = |format| {
                items
                    .iter()
                    .find(|i| i.format == format)
                    .and_then(|i| std::str::from_utf8(&i.data).ok())
            };
            let files = items
                .iter()
                .find(|i| i.format == clipboard_format::FILE_LIST)
                .and_then(|i| formats::string_list(&mut Cursor::new(&i.data)).ok());
            let board = self.open()?;
            let done = match (
                find(clipboard_format::HTML),
                find(clipboard_format::TEXT),
                files,
            ) {
                (Some(html), text, _) => board.set().html(html, text),
                (None, Some(text), _) => board.set().text(text),
                (None, None, Some(files)) => board
                    .set()
                    .file_list(&files.iter().map(PathBuf::from).collect::<Vec<_>>()),
                (None, None, None) if items.is_empty() => board.clear(),
                (None, None, None) => return Err(ClipError::Unsupported),
            };
            done.map_err(|_| ClipError::Failed)
        }

        fn read(&mut self, format: u32, _mime: &str) -> Result<Option<Vec<u8>>, ClipError> {
            let board = self.open()?;
            let found = match format {
                clipboard_format::TEXT => content(board.get().text())?.map(String::into_bytes),
                // arboard's Windows backend reports missing HTML as an unknown error
                clipboard_format::HTML => board.get().html().ok().map(String::into_bytes),
                clipboard_format::FILE_LIST => content(board.get().file_list())?.map(|files| {
                    let names: Vec<_> = files.iter().map(|f| f.to_string_lossy()).collect();
                    string_list(&names)
                }),
                _ => return Err(ClipError::Unsupported),
            };
            found.map_or(Ok(None), capped)
        }

        fn formats(&mut self) -> Vec<(u32, String)> {
            let Ok(board) = self.open() else {
                return Vec::new();
            };
            let mut out = Vec::new();
            if board.get().text().is_ok() {
                out.push((clipboard_format::TEXT, String::new()));
            }
            if board.get().html().is_ok() {
                out.push((clipboard_format::HTML, String::new()));
            }
            if board.get().file_list().is_ok() {
                out.push((clipboard_format::FILE_LIST, String::new()));
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(format: u32, mime: &str, data: &[u8]) -> ClipItem {
        ClipItem {
            format,
            mime: mime.into(),
            data: data.into(),
        }
    }

    #[test]
    fn memory_keeps_every_format_and_custom_by_mime() {
        let mut m = Memory::default();
        m.write(&[
            item(clipboard_format::TEXT, "", b"hi"),
            item(clipboard_format::CUSTOM, "application/x-a", b"a"),
        ])
        .unwrap();
        assert_eq!(
            m.read(clipboard_format::TEXT, "").unwrap(),
            Some(b"hi".to_vec())
        );
        assert_eq!(
            m.read(clipboard_format::CUSTOM, "application/x-a").unwrap(),
            Some(b"a".to_vec())
        );
        assert_eq!(
            m.read(clipboard_format::CUSTOM, "application/x-b").unwrap(),
            None
        );
        assert_eq!(m.read(clipboard_format::HTML, "").unwrap(), None);
        assert_eq!(m.formats().len(), 2);
        // a write replaces all formats
        m.write(&[item(clipboard_format::HTML, "", b"<b>")])
            .unwrap();
        assert_eq!(m.read(clipboard_format::TEXT, "").unwrap(), None);
    }

    #[test]
    fn string_list_is_padded() {
        assert_eq!(
            string_list(&["ab"]),
            [1, 0, 0, 0, 2, 0, 0, 0, b'a', b'b', 0, 0]
        );
    }
}
