//! Recording (spec 27.4, 27.5): with `STRATA_RECORD=file.strec` the context writes every
//! command and event buffer with its time, and the content of path resources, so
//! `strata-replay` can reproduce the session without the app.
//!
//! Contents of password fields are redacted: `value` and `INPUT_REPLACE` on password inputs,
//! their `TEXT_CHANGED` and the keys and text that reach them, in commands and events alike.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::parser::Batch;
use crate::schema::{event_type, opcode, prop};

/// Spec 27.5 entry kinds.
pub mod kind {
    /// The configuration (UTF-8 JSON).
    pub const CONFIG: u8 = 1;
    /// A command buffer, as applied.
    pub const COMMANDS: u8 = 2;
    /// An event buffer, as delivered.
    pub const EVENTS: u8 = 3;
    /// The content read for a path resource: `u32` resource ID, `u32` path length, the path
    /// (UTF-8), the content.
    pub const RESOURCE: u8 = 4;
}

/// Magic and version of spec 27.5.
pub const MAGIC: &[u8; 4] = b"STRR";
/// The format version.
pub const VERSION: u16 = 1;

const HEADER: usize = 32;
const RECORD: usize = 32;
/// Redacted bytes read as this.
const MASK: u8 = b'*';

/// Writes one recording.
#[derive(Debug)]
pub(super) struct Recorder {
    out: BufWriter<File>,
    start: Instant,
}

impl Recorder {
    /// Opens `path` and writes the header; `None` if it cannot be created (the app runs on
    /// without a recording).
    pub(super) fn create(path: &str) -> Option<Self> {
        let mut out = BufWriter::new(File::create(path).ok()?);
        let unix_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX));
        out.write_all(MAGIC).ok()?;
        out.write_all(&VERSION.to_le_bytes()).ok()?;
        out.write_all(&0u16.to_le_bytes()).ok()?;
        out.write_all(&unix_us.to_le_bytes()).ok()?;
        Some(Self {
            out,
            start: Instant::now(),
        })
    }

    /// Writes one entry; `false` when writing failed (the recording ends there).
    pub(super) fn entry(&mut self, kind: u8, data: &[u8]) -> bool {
        let time = u64::try_from(self.start.elapsed().as_micros()).unwrap_or(u64::MAX);
        let Ok(length) = u32::try_from(data.len()) else {
            return true;
        };
        self.out.write_all(&time.to_le_bytes()).is_ok()
            && self.out.write_all(&[kind, 0, 0, 0]).is_ok()
            && self.out.write_all(&length.to_le_bytes()).is_ok()
            && self.out.write_all(data).is_ok()
    }

    /// Flushes what was written, at the end of a frame.
    pub(super) fn flush(&mut self) -> bool {
        self.out.flush().is_ok()
    }
}

fn word(bytes: &[u8], at: usize) -> u32 {
    bytes
        .get(at..at + 4)
        .map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
}

fn half(bytes: &[u8], at: usize) -> u16 {
    bytes
        .get(at..at + 2)
        .map_or(0, |w| u16::from_le_bytes([w[0], w[1]]))
}

/// Masks the bytes of a `DataRef` in the data area that starts at `area`.
fn mask(bytes: &mut [u8], area: usize, offset: u32, length: u32) {
    let (Ok(offset), Ok(length)) = (usize::try_from(offset), usize::try_from(length)) else {
        return;
    };
    let start = area.saturating_add(offset);
    let end = start.saturating_add(length).min(bytes.len());
    if let Some(range) = bytes.get_mut(start.min(end)..end) {
        range.fill(MASK);
    }
}

/// A command buffer as recorded: password content masked. `password` tells whether a node is
/// a password input; `typing_into_password` whether the focused node of a window is one.
pub(super) fn redact_commands(
    batch: &Batch,
    password: &dyn Fn(u32) -> bool,
    typing_into_password: &dyn Fn(u32) -> bool,
) -> Vec<u8> {
    let mut bytes = batch.bytes().to_vec();
    let count = usize::try_from(batch.header().record_count).unwrap_or(0);
    let area = HEADER + RECORD * count;
    for i in 0..count {
        let at = HEADER + RECORD * i;
        let (op, property, node) = (half(&bytes, at), half(&bytes, at + 2), word(&bytes, at + 4));
        let data = (word(&bytes, at + 16), word(&bytes, at + 20));
        let secret = match op {
            opcode::SET_DATA => property == prop::VALUE && password(node),
            opcode::INPUT_REPLACE => password(node),
            // embedded mode: what the host forwards goes to the focused node of the window
            opcode::HOST_TEXT | opcode::HOST_IME => typing_into_password(node),
            opcode::HOST_KEY => {
                if typing_into_password(node) {
                    // the logical key and the physical code name the character
                    for range in [at + 8..at + 12, at + 16..at + 20] {
                        if let Some(field) = bytes.get_mut(range) {
                            field.fill(0);
                        }
                    }
                }
                false
            }
            _ => false,
        };
        if secret {
            mask(&mut bytes, area, data.0, data.1);
        }
    }
    bytes
}

/// An event buffer as recorded: the text and keys of password inputs masked.
pub(super) fn redact_events(buffer: &[u8], password: &dyn Fn(u32) -> bool) -> Vec<u8> {
    let mut bytes = buffer.to_vec();
    let count = usize::try_from(word(&bytes, 8)).unwrap_or(0);
    let area = usize::try_from(word(&bytes, 12)).unwrap_or(usize::MAX);
    for i in 0..count {
        let at = HEADER + RECORD * i;
        let (ty, node) = (half(&bytes, at), word(&bytes, at + 4));
        if !password(node) {
            continue;
        }
        match ty {
            event_type::TEXT_CHANGED | event_type::COMPOSITION | event_type::TEXT_INPUT => {
                let data = (word(&bytes, at + 24), word(&bytes, at + 28));
                mask(&mut bytes, area, data.0, data.1);
            }
            event_type::KEY_DOWN | event_type::KEY_UP => {
                // the logical key and the physical code name the character
                for range in [at + 8..at + 12, at + 16..at + 20] {
                    if let Some(field) = bytes.get_mut(range) {
                        field.fill(0);
                    }
                }
            }
            _ => {}
        }
    }
    bytes
}

/// The data of a [`kind::RESOURCE`] entry.
pub(super) fn resource_entry(id: u32, path: &str, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + path.len() + content.len());
    out.extend(id.to_le_bytes());
    out.extend(u32::try_from(path.len()).unwrap_or(0).to_le_bytes());
    out.extend(path.as_bytes());
    out.extend(content);
    out
}

#[cfg(test)]
mod tests {
    use super::{redact_commands, redact_events, resource_entry};
    use crate::parser::Batch;
    use crate::schema::{event_type, opcode, prop};

    /// A buffer with one record whose `v` holds a `DataRef` to `text` (commands: v[0..1],
    /// events: v[2..3]).
    fn buffer(
        magic: [u8; 4],
        op: u16,
        prop_id: u16,
        node: u32,
        text: &[u8],
        event: bool,
    ) -> Vec<u8> {
        let mut data = text.to_vec();
        let len = u32::try_from(data.len()).unwrap_or(0);
        data.resize(data.len().next_multiple_of(4), 0);
        let mut out = Vec::new();
        out.extend(magic);
        out.extend(1u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(64u32.to_le_bytes());
        out.extend(u32::try_from(data.len()).unwrap_or(0).to_le_bytes());
        out.extend([0; 12]);
        out.extend(op.to_le_bytes());
        out.extend(prop_id.to_le_bytes());
        let v = if event {
            [0x41, 0, 0, len]
        } else {
            [0, len, 0, 0]
        };
        for w in [node, 0x61, 0, v[0], v[1], v[2], v[3]] {
            out.extend(u32::to_le_bytes(w));
        }
        out.extend(data);
        out
    }

    #[test]
    fn password_content_is_masked_in_commands_and_events() {
        let password = |node: u32| node == 5;
        let set = buffer(
            *b"STRA",
            opcode::SET_DATA,
            prop::VALUE,
            5,
            b"hunter2",
            false,
        );
        let batch = Batch::new(&set).ok();
        let redacted = batch.map(|b| redact_commands(&b, &password, &|_| false));
        assert_eq!(
            redacted.as_deref().and_then(|r| r.get(64..71)),
            Some(&b"*******"[..])
        );
        // another node and another property stay as they are
        let other = buffer(*b"STRA", opcode::SET_DATA, prop::VALUE, 6, b"public", false);
        let kept = Batch::new(&other)
            .ok()
            .map(|b| redact_commands(&b, &password, &|_| false));
        assert_eq!(kept.as_deref(), Some(other.as_slice()));
        let changed = buffer(*b"STRE", event_type::TEXT_CHANGED, 0, 5, b"hunter2", true);
        assert_eq!(
            redact_events(&changed, &password).get(64..71),
            Some(&b"*******"[..])
        );
        // a key into a password field loses its logical key and physical code
        let key = buffer(*b"STRE", event_type::KEY_DOWN, 0, 5, b"", true);
        let masked = redact_events(&key, &password);
        assert_eq!(masked.get(40..44), Some(&[0u8; 4][..]));
        assert_eq!(masked.get(48..52), Some(&[0u8; 4][..]));
        assert_eq!(
            resource_entry(7, "a", b"xy"),
            [7, 0, 0, 0, 1, 0, 0, 0, b'a', b'x', b'y']
        );
    }
}
