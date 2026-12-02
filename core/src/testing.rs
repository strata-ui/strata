//! Test helpers: a minimal command buffer writer (bindings generate the real one, spec 23.3).

use crate::schema::{COMMAND_MAGIC, FORMAT_VERSION, opcode};

/// Builds command buffers for tests.
#[derive(Debug, Default)]
pub(crate) struct Buf {
    records: Vec<[u8; 32]>,
    data: Vec<u8>,
    pub(crate) flags: u16,
    pub(crate) batch_id: u32,
}

impl Buf {
    pub(crate) fn new(batch_id: u32) -> Self {
        Self {
            batch_id,
            ..Self::default()
        }
    }

    pub(crate) fn rec(
        &mut self,
        op: u16,
        prop: u16,
        node: u32,
        a: u32,
        b: u32,
        v: [u32; 4],
    ) -> &mut Self {
        let mut r = [0u8; 32];
        r[0..2].copy_from_slice(&op.to_le_bytes());
        r[2..4].copy_from_slice(&prop.to_le_bytes());
        r[4..8].copy_from_slice(&node.to_le_bytes());
        r[8..12].copy_from_slice(&a.to_le_bytes());
        r[12..16].copy_from_slice(&b.to_le_bytes());
        for (i, w) in v.iter().enumerate() {
            r[16 + 4 * i..20 + 4 * i].copy_from_slice(&w.to_le_bytes());
        }
        self.records.push(r);
        self
    }

    /// Appends data and returns its `DataRef` words.
    pub(crate) fn data(&mut self, bytes: &[u8]) -> [u32; 2] {
        let offset = u32::try_from(self.data.len()).unwrap();
        self.data.extend_from_slice(bytes);
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        [offset, u32::try_from(bytes.len()).unwrap()]
    }

    pub(crate) fn create(&mut self, node: u32, ty: u32) -> &mut Self {
        self.rec(opcode::CREATE, 0, node, ty, 0, [0; 4])
    }

    pub(crate) fn append(&mut self, parent: u32, child: u32) -> &mut Self {
        self.rec(opcode::APPEND, 0, parent, child, 0, [0; 4])
    }

    pub(crate) fn set(&mut self, node: u32, prop: u16, state: u32, v: [u32; 4]) -> &mut Self {
        self.rec(opcode::SET, prop, node, 0, state, v)
    }

    pub(crate) fn set_f32(&mut self, node: u32, prop: u16, value: f32) -> &mut Self {
        self.set(node, prop, 0, [value.to_bits(), 0, 0, 0])
    }

    pub(crate) fn set_text(&mut self, node: u32, prop: u16, text: &str) -> &mut Self {
        let [o, l] = self.data(text.as_bytes());
        self.rec(opcode::SET_DATA, prop, node, 0, 0, [o, l, 0, 0])
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let n = u32::try_from(self.records.len()).unwrap();
        out.extend_from_slice(&COMMAND_MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&(32 + 32 * n).to_le_bytes());
        out.extend_from_slice(&u32::try_from(self.data.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&self.batch_id.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        for r in &self.records {
            out.extend_from_slice(r);
        }
        out.extend_from_slice(&self.data);
        out
    }
}

/// A decoded event record for assertions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ev {
    pub(crate) ty: u16,
    pub(crate) sub: u16,
    pub(crate) node: u32,
    pub(crate) a: u32,
    pub(crate) b: u32,
    pub(crate) v: [u32; 4],
}

fn word(buf: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(buf[at..at + 4].try_into().unwrap())
}

/// Decodes an event buffer into records, returning the header flags too.
pub(crate) fn decode(buf: &[u8]) -> (u16, Vec<Ev>) {
    assert_eq!(&buf[0..4], b"STRE");
    let flags = u16::from_le_bytes([buf[6], buf[7]]);
    let count = word(buf, 8) as usize;
    let events = (0..count)
        .map(|i| {
            let at = 32 + 32 * i;
            Ev {
                ty: u16::from_le_bytes([buf[at], buf[at + 1]]),
                sub: u16::from_le_bytes([buf[at + 2], buf[at + 3]]),
                node: word(buf, at + 4),
                a: word(buf, at + 8),
                b: word(buf, at + 12),
                v: [
                    word(buf, at + 16),
                    word(buf, at + 20),
                    word(buf, at + 24),
                    word(buf, at + 28),
                ],
            }
        })
        .collect();
    (flags, events)
}
