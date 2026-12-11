//! Recording (spec 27.4, 27.5): with `STRATA_RECORD=file.strec` the context writes every
//! command and event buffer with its time, and the content of path resources, so
//! `strata-replay` can reproduce the session without the app.
//!
//! Contents of password fields are redacted: the kernel marks, per record while applying it,
//! commands that write or forward password text, and masks the events of password inputs (and
//! of the template instances they report through) before they are written.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::parser::Batch;
use crate::schema::opcode;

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
    pub(super) fn create(path: &std::path::Path) -> Option<Self> {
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

/// A command buffer as recorded: the data of the records `secret` marks (the kernel decided
/// per record while applying it, spec 27.4) masked, and the keys of forwarded key presses
/// into password inputs zeroed.
pub(super) fn redact_commands(batch: &Batch, secret: &[bool]) -> Vec<u8> {
    let mut bytes = batch.bytes().to_vec();
    let count = usize::try_from(batch.header().record_count).unwrap_or(0);
    let area = HEADER + RECORD * count;
    for (i, _) in secret.iter().enumerate().filter(|(_, s)| **s) {
        let at = HEADER + RECORD * i;
        let (offset, length) = (word(&bytes, at + 16), word(&bytes, at + 20));
        match half(&bytes, at) {
            opcode::HOST_KEY => {
                // the logical key and the physical code name the character
                for range in [at + 8..at + 12, at + 16..at + 20] {
                    if let Some(field) = bytes.get_mut(range) {
                        field.fill(0);
                    }
                }
            }
            opcode::HOST_IME => {
                // spec 04.4 ImeState: the preedit sits behind a nested DataRef; the state
                // itself stays readable for the replay
                let state = area.saturating_add(usize::try_from(offset).unwrap_or(usize::MAX));
                let (inner, inner_len) = (word(&bytes, state), word(&bytes, state + 4));
                if length >= 16 {
                    mask(&mut bytes, area, inner, inner_len);
                }
            }
            _ => mask(&mut bytes, area, offset, length),
        }
    }
    bytes
}

/// Bit of the path length in a [`kind::RESOURCE`] entry: the core could not read the
/// resource, so a replay leaves it to fail the same way.
pub const UNREADABLE: u32 = 1 << 31;

/// The data of a [`kind::RESOURCE`] entry, one per path or URL resource in load order;
/// `None` for content the core could not read.
pub(super) fn resource_entry(id: u32, content: Option<&[u8]>, path: &str) -> Vec<u8> {
    let bytes = content.unwrap_or_default();
    let mut out = Vec::with_capacity(8 + path.len() + bytes.len());
    out.extend(id.to_le_bytes());
    let length = u32::try_from(path.len()).unwrap_or(0) & !UNREADABLE;
    let flag = if content.is_none() { UNREADABLE } else { 0 };
    out.extend((length | flag).to_le_bytes());
    out.extend(path.as_bytes());
    out.extend(bytes);
    out
}

#[cfg(test)]
mod tests {
    use super::{redact_commands, resource_entry};
    use crate::parser::Batch;
    use crate::schema::{opcode, prop};

    /// A command buffer with one record whose v[0..1] is a `DataRef` to `data`.
    fn buffer(op: u16, prop_id: u16, data: &[u8]) -> Vec<u8> {
        let mut area = data.to_vec();
        let len = u32::try_from(area.len()).unwrap_or(0);
        area.resize(area.len().next_multiple_of(4), 0);
        let mut out = Vec::new();
        out.extend(b"STRA");
        out.extend(1u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(64u32.to_le_bytes());
        out.extend(u32::try_from(area.len()).unwrap_or(0).to_le_bytes());
        out.extend([0; 12]);
        out.extend(op.to_le_bytes());
        out.extend(prop_id.to_le_bytes());
        for w in [5, 0x61, 0, 0, len, 0, 0] {
            out.extend(u32::to_le_bytes(w));
        }
        out.extend(area);
        out
    }

    #[test]
    fn marked_records_lose_their_text() {
        let set = buffer(opcode::SET_DATA, prop::VALUE, b"hunter2");
        let batch = Batch::new(&set).ok();
        let masked = batch.as_ref().map(|b| redact_commands(b, &[true]));
        assert_eq!(
            masked.as_deref().and_then(|r| r.get(64..71)),
            Some(&b"*******"[..])
        );
        let kept = batch.as_ref().map(|b| redact_commands(b, &[false]));
        assert_eq!(kept.as_deref(), Some(set.as_slice()));
        // HOST_IME: the ImeState stays, the preedit it points to is masked
        let mut state = Vec::new();
        for w in [16u32, 3, 1, 1] {
            state.extend(w.to_le_bytes());
        }
        state.extend(b"abc");
        let ime = buffer(opcode::HOST_IME, 0, &state);
        let masked = Batch::new(&ime).ok().map(|b| redact_commands(&b, &[true]));
        let masked = masked.unwrap_or_default();
        assert_eq!(masked.get(64..80), ime.get(64..80));
        assert_eq!(masked.get(80..83), Some(&b"***"[..]));
        assert_eq!(
            resource_entry(7, Some(b"xy"), "a"),
            [7, 0, 0, 0, 1, 0, 0, 0, b'a', b'x', b'y']
        );
        assert_eq!(
            resource_entry(7, None, "a"),
            [7, 0, 0, 0, 1, 0, 0, 0x80, b'a']
        );
    }
}
