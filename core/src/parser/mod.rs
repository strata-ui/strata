//! Buffer parser: turns command buffer bytes into validated headers, records and data-area
//! slices (spec 03). Knows nothing about nodes, layout or rendering.
//!
//! Every function here is total (N6, spec 26.2): any input yields a value or an error, never a
//! panic, and work is bounded by the input length.

pub mod formats;

use crate::schema::{COMMAND_MAGIC, FORMAT_VERSION, HEADER_SIZE, RECORD_SIZE};

/// Command buffer flags (spec 03.2).
pub mod flags {
    /// All or nothing.
    pub const STRICT: u16 = 1 << 0;
    /// No `BATCH_APPLIED` without errors.
    pub const QUIET: u16 = 1 << 1;
    /// Extra checks and lint diagnostics.
    pub const VALIDATE: u16 = 1 << 2;
    /// Every defined command flag.
    pub const KNOWN: u16 = STRICT | QUIET | VALIDATE;
}

/// Why a buffer header was rejected; maps 1:1 to return codes of `strata_submit` (spec 24.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderError {
    /// The buffer does not start with `STRA`.
    BadMagic,
    /// `format_version` does not match.
    UnsupportedVersion,
    /// Lengths or reserved fields are inconsistent.
    Malformed,
    /// The copy of the buffer could not be allocated (spec 24.1 `STRATA_E_OUT_OF_MEMORY`).
    OutOfMemory,
}

/// Header of a command buffer (spec 03.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Command flags.
    pub flags: u16,
    /// Number of records.
    pub record_count: u32,
    /// Length of the data area.
    pub data_length: u32,
    /// App-chosen batch ID.
    pub batch_id: u32,
}

fn u16_at(buf: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(buf.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(buf: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(buf.get(at..at + 4)?.try_into().ok()?))
}

/// Checks a command buffer header synchronously, as `strata_submit` must (spec 02.2, 03.1).
///
/// # Errors
///
/// Returns the [`HeaderError`] that decides the return code of `strata_submit`.
pub fn parse_header(buf: &[u8]) -> Result<Header, HeaderError> {
    if buf.len() < 4 || buf.get(0..4) != Some(&COMMAND_MAGIC[..]) {
        return Err(HeaderError::BadMagic);
    }
    let field = |at| u32_at(buf, at).ok_or(HeaderError::Malformed);
    let version = u16_at(buf, 4).ok_or(HeaderError::Malformed)?;
    if version != FORMAT_VERSION {
        return Err(HeaderError::UnsupportedVersion);
    }
    let flags = u16_at(buf, 6).ok_or(HeaderError::Malformed)?;
    let record_count = field(8)?;
    let data_offset = field(12)?;
    let data_length = field(16)?;
    let batch_id = field(20)?;
    let reserved = (field(24)?, field(28)?);
    // spec 03.1: data_offset = 32 + 32 × record_count, total = data_offset + data_length
    let expected_offset = HEADER_SIZE as u64 + RECORD_SIZE as u64 * u64::from(record_count);
    let total = u64::from(data_offset) + u64::from(data_length);
    let consistent = u64::from(data_offset) == expected_offset
        && u64::try_from(buf.len()).is_ok_and(|len| len == total)
        && data_length.is_multiple_of(4)
        && reserved == (0, 0)
        && flags & !flags::KNOWN == 0;
    if !consistent {
        return Err(HeaderError::Malformed);
    }
    Ok(Header {
        flags,
        record_count,
        data_length,
        batch_id,
    })
}

/// A reference into the data area (spec 03.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DataRef {
    /// Offset from the start of the data area.
    pub offset: u32,
    /// Length in bytes; 0 means empty.
    pub length: u32,
}

/// Why a data-area access failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataError {
    /// The reference reaches beyond `data_length` (`DATA_OUT_OF_RANGE`).
    OutOfRange,
    /// The entry does not start on a 4-byte boundary, or the structure is inconsistent
    /// (`MALFORMED_DATA`).
    Malformed,
    /// A text is not valid UTF-8 (`INVALID_UTF8`).
    InvalidUtf8,
    /// A limit of spec 05.7 is exceeded (`LIMIT_EXCEEDED`).
    Limit,
}

/// One 32-byte command record (spec 03.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    /// Opcode.
    pub opcode: u16,
    /// Property ID or 0.
    pub prop: u16,
    /// Target node or 0.
    pub node: u32,
    /// Argument A.
    pub a: u32,
    /// Argument B.
    pub b: u32,
    /// Value field.
    pub v: [u8; 16],
}

impl Record {
    fn parse(bytes: &[u8]) -> Option<Self> {
        Some(Self {
            opcode: u16_at(bytes, 0)?,
            prop: u16_at(bytes, 2)?,
            node: u32_at(bytes, 4)?,
            a: u32_at(bytes, 8)?,
            b: u32_at(bytes, 12)?,
            v: bytes.get(16..32)?.try_into().ok()?,
        })
    }

    /// `v.u32[i]`; out-of-range indices read as 0.
    pub fn v_u32(&self, i: usize) -> u32 {
        u32_at(&self.v, i * 4).unwrap_or(0)
    }

    /// `v.f32[i]`.
    pub fn v_f32(&self, i: usize) -> f32 {
        f32::from_bits(self.v_u32(i))
    }

    /// `v` as four words.
    pub fn v_words(&self) -> [u32; 4] {
        [self.v_u32(0), self.v_u32(1), self.v_u32(2), self.v_u32(3)]
    }

    /// `v` read as a `DataRef` in `v.u32[0..1]`.
    pub fn data_ref(&self) -> DataRef {
        DataRef {
            offset: self.v_u32(0),
            length: self.v_u32(1),
        }
    }
}

/// A command buffer whose header passed [`parse_header`], copied for the queue (spec 03.6).
#[derive(Clone, Debug)]
pub struct Batch {
    header: Header,
    bytes: Vec<u8>,
}

/// An empty buffer with room for `len` bytes, or [`HeaderError::OutOfMemory`].
fn reserve(len: usize) -> Result<Vec<u8>, HeaderError> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| HeaderError::OutOfMemory)?;
    Ok(bytes)
}

impl Batch {
    /// Checks the header and copies the buffer.
    ///
    /// # Errors
    ///
    /// See [`parse_header`]; [`HeaderError::OutOfMemory`] when the copy cannot be allocated.
    pub fn new(buf: &[u8]) -> Result<Self, HeaderError> {
        let header = parse_header(buf)?;
        // spec 24.1: the app chooses the size, so a failed allocation is an error, not an abort
        let mut bytes = reserve(buf.len())?;
        bytes.extend_from_slice(buf);
        Ok(Self { header, bytes })
    }

    /// The whole buffer as submitted.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The checked header.
    pub fn header(&self) -> Header {
        self.header
    }

    /// All records in buffer order.
    pub fn records(&self) -> impl Iterator<Item = Record> + '_ {
        let end = HEADER_SIZE + RECORD_SIZE * self.record_len();
        self.bytes
            .get(HEADER_SIZE..end)
            .unwrap_or_default()
            .chunks_exact(RECORD_SIZE)
            .filter_map(Record::parse)
    }

    fn record_len(&self) -> usize {
        usize::try_from(self.header.record_count).unwrap_or(0)
    }

    /// The whole data area.
    pub fn data_area(&self) -> &[u8] {
        let start = HEADER_SIZE + RECORD_SIZE * self.record_len();
        self.bytes.get(start..).unwrap_or_default()
    }

    /// Resolves a `DataRef` (spec 03.5). An empty reference yields an empty slice.
    ///
    /// # Errors
    ///
    /// [`DataError::OutOfRange`] or [`DataError::Malformed`] for a misaligned offset.
    pub fn data(&self, r: DataRef) -> Result<&[u8], DataError> {
        resolve(self.data_area(), r)
    }
}

/// Resolves a `DataRef` against a data area (spec 03.5).
///
/// # Errors
///
/// [`DataError::OutOfRange`] when it reaches past the end, [`DataError::Malformed`] when the
/// offset is not 4-byte aligned.
pub fn resolve(area: &[u8], r: DataRef) -> Result<&[u8], DataError> {
    if r.length == 0 {
        return Ok(&[]);
    }
    if !r.offset.is_multiple_of(4) {
        return Err(DataError::Malformed);
    }
    let start = usize::try_from(r.offset).map_err(|_| DataError::OutOfRange)?;
    let len = usize::try_from(r.length).map_err(|_| DataError::OutOfRange)?;
    let end = start.checked_add(len).ok_or(DataError::OutOfRange)?;
    area.get(start..end).ok_or(DataError::OutOfRange)
}

/// Largest string the core accepts (spec 05.7: at least 16 MiB).
pub const MAX_STRING_BYTES: usize = 16 * 1024 * 1024;

/// Decodes a UTF-8 text from the data area (spec 03.5).
///
/// # Errors
///
/// [`DataError::Limit`] above [`MAX_STRING_BYTES`], [`DataError::InvalidUtf8`] for invalid text.
pub fn utf8(bytes: &[u8]) -> Result<&str, DataError> {
    if bytes.len() > MAX_STRING_BYTES {
        return Err(DataError::Limit);
    }
    std::str::from_utf8(bytes).map_err(|_| DataError::InvalidUtf8)
}

#[cfg(test)]
mod tests;
