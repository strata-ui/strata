//! Remote mode (spec 20.3 "Security"): command buffers from the network may not make the core
//! read files, unless `--allow-files` names the directory they may come from.

use std::path::{Path, PathBuf};

use strata::parser::Batch;
use strata::schema::enums::resource_flags;
use strata::schema::opcode;

/// What a connection may do.
#[derive(Clone, Debug, Default)]
pub(crate) struct Policy {
    /// The connection comes over the network (TCP, WebSocket).
    pub(crate) remote: bool,
    /// The directory remote `data_is_path` resources may come from (canonical).
    pub(crate) allow_files: Option<PathBuf>,
}

impl Policy {
    /// `Err` with the reason when the buffer asks for something this connection may not do.
    /// A buffer the parser refuses passes: the core reports it as a diagnostic.
    pub(crate) fn check(&self, buffer: &[u8]) -> Result<(), String> {
        if !self.remote {
            return Ok(());
        }
        let Ok(batch) = Batch::new(buffer) else {
            return Ok(());
        };
        for record in batch.records() {
            // spec 20.3: no file access and nothing started on the host's desktop
            if matches!(
                record.opcode,
                opcode::OPEN_URI | opcode::REVEAL_IN_FILE_MANAGER | opcode::FILE_DIALOG
            ) {
                let name = opcode::name(record.opcode).unwrap_or("service");
                return Err(format!("{name} is blocked in remote mode"));
            }
            if record.opcode != opcode::RESOURCE_CREATE {
                continue;
            }
            if record.b & resource_flags::DATA_IS_URL != 0 {
                // natively only file: URLs exist (spec 05.6)
                return Err(format!(
                    "resource {}: data_is_url is blocked in remote mode",
                    record.node
                ));
            }
            if record.b & resource_flags::DATA_IS_PATH != 0 {
                let path = batch
                    .data(record.data_ref())
                    .ok()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok());
                if !path.is_some_and(|p| self.allowed(Path::new(p))) {
                    return Err(format!(
                        "resource {}: data_is_path is blocked in remote mode (--allow-files)",
                        record.node
                    ));
                }
            }
        }
        Ok(())
    }

    fn allowed(&self, path: &Path) -> bool {
        let Some(root) = &self.allow_files else {
            return false;
        };
        // a network path would be opened just to resolve it (an SMB connection on Windows);
        // the core refuses such paths anyway (N7). Local verbatim paths (`\\?\C:\...`) pass.
        if is_network(path) {
            return false;
        }
        // relative paths resolve against the host's working directory, as the core does
        // without a resource_root; the link-free form must stay inside the directory
        path.canonicalize().is_ok_and(|p| p.starts_with(root))
    }
}

/// A UNC, device or other non-disk path, or one starting with two separators.
fn is_network(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    if let Some(Component::Prefix(prefix)) = path.components().next() {
        return !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_));
    }
    let text = path.to_string_lossy();
    let mut start = text.chars();
    matches!(
        (start.next(), start.next()),
        (Some('/' | '\\'), Some('/' | '\\'))
    )
}

#[cfg(test)]
mod tests {
    use super::Policy;
    use strata::schema::enums::resource_flags;
    use strata::schema::opcode;

    /// One record of `opcode` without data.
    fn record(opcode: u16) -> Vec<u8> {
        let mut out = buffer(0, &[]);
        out[32..34].copy_from_slice(&opcode.to_le_bytes());
        out
    }

    #[test]
    fn remote_connections_start_nothing_on_the_desktop() {
        let remote = Policy {
            remote: true,
            allow_files: None,
        };
        for op in [
            opcode::OPEN_URI,
            opcode::REVEAL_IN_FILE_MANAGER,
            opcode::FILE_DIALOG,
        ] {
            assert!(remote.check(&record(op)).is_err(), "{op:#x}");
            assert!(
                Policy::default().check(&record(op)).is_ok(),
                "{op:#x} locally"
            );
        }
        assert!(remote.check(&record(opcode::MESSAGE_BOX)).is_ok());
    }

    fn buffer(flags: u32, data: &[u8]) -> Vec<u8> {
        let mut data = data.to_vec();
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
        for w in [7, 1, flags, 0, len, 0, 0] {
            out.extend(u32::to_le_bytes(w));
        }
        out.extend(data);
        out
    }

    #[test]
    fn remote_connections_read_no_files_outside_the_allowed_directory() {
        let dir = std::env::temp_dir().canonicalize().unwrap_or_default();
        let inside = dir.join("strata-host-policy-test.txt");
        let _ = std::fs::write(&inside, b"x");
        let path = inside.to_string_lossy().into_owned();
        let local = Policy::default();
        let remote = Policy {
            remote: true,
            allow_files: None,
        };
        let allowed = Policy {
            remote: true,
            allow_files: Some(dir),
        };
        let by_path = buffer(resource_flags::DATA_IS_PATH, path.as_bytes());
        assert!(local.check(&by_path).is_ok());
        assert!(remote.check(&by_path).is_err());
        assert!(allowed.check(&by_path).is_ok());
        assert!(
            allowed
                .check(&buffer(resource_flags::DATA_IS_PATH, b"/nowhere/x"))
                .is_err()
        );
        assert!(
            allowed
                .check(&buffer(resource_flags::DATA_IS_URL, b"file:///x"))
                .is_err()
        );
        for network in [
            &br"\\server\share\x"[..],
            b"//server/share/x",
            br"\/server/x",
        ] {
            assert!(
                allowed
                    .check(&buffer(resource_flags::DATA_IS_PATH, network))
                    .is_err()
            );
        }
        assert!(remote.check(&buffer(0, b"inline bytes")).is_ok());
        let _ = std::fs::remove_file(inside);
    }
}
