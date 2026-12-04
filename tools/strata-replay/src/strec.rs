//! Reading `.strec` (spec 27.5) and putting recorded resource content back into the commands.

use std::collections::{HashMap, VecDeque};

use strata::context::record::{MAGIC, UNREADABLE, VERSION, kind};
use strata::schema::enums::resource_flags;
use strata::schema::opcode;

const FILE_HEADER: usize = 16;
const ENTRY_HEADER: usize = 16;
const HEADER: usize = 32;
const RECORD: usize = 32;

/// One entry of a recording.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Config(Vec<u8>),
    Commands {
        time_us: u64,
        buffer: Vec<u8>,
    },
    Events {
        buffer: Vec<u8>,
    },
    Resource {
        id: u32,
        path: String,
        /// `None` when the core could not read the resource.
        content: Option<Vec<u8>>,
    },
}

/// A parsed recording.
#[derive(Debug)]
pub(crate) struct Recording {
    pub(crate) entries: Vec<Entry>,
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

impl Recording {
    /// Reads a recording; a file cut off after its last whole entry is fine (the app may
    /// have crashed), anything else malformed is an error.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.get(..4) != Some(MAGIC.as_slice()) {
            return Err("not a .strec recording".to_owned());
        }
        let version = bytes
            .get(4..6)
            .map(|v| u16::from_le_bytes([v[0], v[1]]))
            .unwrap_or_default();
        if version != VERSION {
            return Err(format!("recording version {version}, expected {VERSION}"));
        }
        let mut entries = Vec::new();
        let mut at = FILE_HEADER;
        while at + ENTRY_HEADER <= bytes.len() {
            let time_us = bytes
                .get(at..at + 8)
                .and_then(|t| t.try_into().ok())
                .map(u64::from_le_bytes)
                .unwrap_or_default();
            let entry_kind = bytes.get(at + 8).copied().unwrap_or_default();
            let length = u32_at(bytes, at + 12).and_then(|l| usize::try_from(l).ok());
            let Some(data) =
                length.and_then(|l| bytes.get(at + ENTRY_HEADER..at + ENTRY_HEADER + l))
            else {
                break;
            };
            at += ENTRY_HEADER + data.len();
            entries.push(match entry_kind {
                kind::CONFIG => Entry::Config(data.to_vec()),
                kind::COMMANDS => Entry::Commands {
                    time_us,
                    buffer: data.to_vec(),
                },
                kind::EVENTS => Entry::Events {
                    buffer: data.to_vec(),
                },
                kind::RESOURCE => {
                    let id = u32_at(data, 0).ok_or("resource entry without an ID")?;
                    let word = u32_at(data, 4).ok_or("resource entry without a path length")?;
                    let path_len = usize::try_from(word & !UNREADABLE)
                        .map_err(|_| "resource path length out of range")?;
                    let path = data
                        .get(8..8 + path_len)
                        .ok_or("resource entry shorter than its path")?;
                    Entry::Resource {
                        id,
                        path: String::from_utf8_lossy(path).into_owned(),
                        content: (word & UNREADABLE == 0)
                            .then(|| data.get(8 + path_len..).unwrap_or_default().to_vec()),
                    }
                }
                // entry kinds of later versions are skipped
                _ => continue,
            });
        }
        Ok(Self { entries })
    }

    /// The configuration entry as JSON.
    pub(crate) fn config(&self) -> Result<serde_json::Value, String> {
        let raw = self
            .entries
            .iter()
            .find_map(|e| match e {
                Entry::Config(raw) => Some(raw),
                _ => None,
            })
            .ok_or("the recording has no configuration")?;
        serde_json::from_slice(raw).map_err(|e| format!("configuration: {e}"))
    }
}

/// `buffer` with every path or URL resource whose content the recording has turned into an
/// inline resource: flag cleared, content appended to the data area, `DataRef` pointed at it.
pub(crate) fn inline_resources(
    buffer: &[u8],
    content: &mut HashMap<u32, VecDeque<Option<Vec<u8>>>>,
) -> Vec<u8> {
    let mut out = buffer.to_vec();
    let Some(count) = u32_at(buffer, 8).and_then(|c| usize::try_from(c).ok()) else {
        return out;
    };
    let by_reference = resource_flags::DATA_IS_PATH | resource_flags::DATA_IS_URL;
    let mut added = false;
    for i in 0..count {
        let at = HEADER + RECORD * i;
        let op = out
            .get(at..at + 2)
            .map(|w| u16::from_le_bytes([w[0], w[1]]));
        let (Some(id), Some(flags)) = (u32_at(&out, at + 4), u32_at(&out, at + 12)) else {
            break;
        };
        if op != Some(opcode::RESOURCE_CREATE) || flags & by_reference == 0 {
            continue;
        }
        // one entry per load, in load order; an unreadable one stays a path and fails the
        // same way when replayed
        let Some(Some(data)) = content.get_mut(&id).and_then(VecDeque::pop_front) else {
            continue;
        };
        out.resize(out.len().next_multiple_of(4), 0);
        let area = HEADER + RECORD * count;
        let (Ok(offset), Ok(length)) = (u32::try_from(out.len() - area), u32::try_from(data.len()))
        else {
            continue;
        };
        out.extend(&data);
        out[at + 12..at + 16].copy_from_slice(&(flags & !by_reference).to_le_bytes());
        out[at + 16..at + 20].copy_from_slice(&offset.to_le_bytes());
        out[at + 20..at + 24].copy_from_slice(&length.to_le_bytes());
        added = true;
    }
    if added {
        out.resize(out.len().next_multiple_of(4), 0);
        let area = HEADER + RECORD * count;
        if let Ok(length) = u32::try_from(out.len() - area) {
            out[16..20].copy_from_slice(&length.to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Entry, Recording, inline_resources};
    use std::collections::{HashMap, VecDeque};
    use strata::schema::enums::resource_flags;
    use strata::schema::opcode;

    fn command_buffer(path: &[u8]) -> Vec<u8> {
        let mut data = path.to_vec();
        let len = u32::try_from(data.len()).unwrap_or(0);
        data.resize(data.len().next_multiple_of(4), 0);
        let mut out = Vec::new();
        out.extend(b"STRA");
        out.extend(1u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(64u32.to_le_bytes());
        out.extend(u32::try_from(data.len()).unwrap_or(0).to_le_bytes());
        out.extend([0; 12]);
        out.extend(opcode::RESOURCE_CREATE.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        for w in [9, 1, resource_flags::DATA_IS_PATH, 0, len, 0, 0] {
            out.extend(u32::to_le_bytes(w));
        }
        out.extend(data);
        out
    }

    #[test]
    fn recorded_content_replaces_the_path() {
        let mut content = HashMap::from([(9, VecDeque::from([None, Some(b"PNGDATA".to_vec())]))]);
        // the first load was unreadable: the buffer stays as it was
        let first = command_buffer(b"/gone/icon.png");
        assert_eq!(inline_resources(&first, &mut content), first);
        let out = inline_resources(&command_buffer(b"/gone/icon.png"), &mut content);
        let batch = strata::parser::Batch::new(&out).ok();
        let record = batch.as_ref().and_then(|b| b.records().next());
        assert_eq!(record.map(|r| r.b & resource_flags::DATA_IS_PATH), Some(0));
        let data = batch
            .as_ref()
            .zip(record)
            .and_then(|(b, r)| b.data(r.data_ref()).ok().map(<[u8]>::to_vec));
        assert_eq!(data.as_deref(), Some(b"PNGDATA".as_slice()));
        // without recorded content the buffer stays as it was
        let unchanged = command_buffer(b"/x");
        assert_eq!(inline_resources(&unchanged, &mut content), unchanged);
    }

    #[test]
    fn recordings_parse_and_a_cut_file_keeps_its_whole_entries() {
        let mut file = Vec::new();
        file.extend(b"STRR");
        file.extend(1u16.to_le_bytes());
        file.extend([0; 10]);
        for (kind, data) in [(1u8, b"{}".to_vec()), (2, b"abcd".to_vec())] {
            file.extend(5u64.to_le_bytes());
            file.extend([kind, 0, 0, 0]);
            file.extend(u32::try_from(data.len()).unwrap_or(0).to_le_bytes());
            file.extend(data);
        }
        file.extend([1, 2, 3]);
        let recording = Recording::parse(&file).unwrap_or(Recording { entries: vec![] });
        assert_eq!(recording.entries.len(), 2);
        assert_eq!(
            recording.entries[1],
            Entry::Commands {
                time_us: 5,
                buffer: b"abcd".to_vec()
            }
        );
        assert!(Recording::parse(b"NOPE").is_err());
    }
}
