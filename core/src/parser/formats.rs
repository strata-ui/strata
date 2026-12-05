//! Validation of the sub-formats in the data area (spec 04.4).
//!
//! `SET_DATA` stores a sub-format only after it passed the check here, so later stages can read
//! it without re-validating its structure. Loops are bounded by the entry length (N6).

use super::{DataError, DataRef, resolve, utf8};
use crate::schema::{DataFormat, PropertyInfo, ValueType};

/// Most entries in a `PaintList` or `ShadowList` (spec 05.7).
pub const MAX_PAINT_ENTRIES: u32 = 64;
/// Most spans in a `RichText` (spec 05.7).
pub const MAX_SPANS: u32 = 65_536;

/// Bounds-checked little-endian reader over one data-area entry.
#[derive(Clone, Debug)]
pub struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    /// Starts reading at the beginning of `bytes`.
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    /// Reads the next u32.
    ///
    /// # Errors
    ///
    /// [`DataError::Malformed`] at the end of the entry.
    pub fn u32(&mut self) -> Result<u32, DataError> {
        let raw = self.take(4)?;
        Ok(u32::from_le_bytes(
            raw.try_into().map_err(|_| DataError::Malformed)?,
        ))
    }

    /// Reads the next f32.
    ///
    /// # Errors
    ///
    /// [`DataError::Malformed`] at the end of the entry.
    pub fn f32(&mut self) -> Result<f32, DataError> {
        self.u32().map(f32::from_bits)
    }

    /// Reads a nested `DataRef`.
    ///
    /// # Errors
    ///
    /// [`DataError::Malformed`] at the end of the entry.
    pub fn data_ref(&mut self) -> Result<DataRef, DataError> {
        Ok(DataRef {
            offset: self.u32()?,
            length: self.u32()?,
        })
    }

    /// Takes `len` raw bytes.
    ///
    /// # Errors
    ///
    /// [`DataError::Malformed`] when fewer bytes are left.
    pub fn take(&mut self, len: usize) -> Result<&'a [u8], DataError> {
        let end = self.at.checked_add(len).ok_or(DataError::Malformed)?;
        let slice = self.bytes.get(self.at..end).ok_or(DataError::Malformed)?;
        self.at = end;
        Ok(slice)
    }

    /// Skips padding up to the next 4-byte boundary.
    ///
    /// # Errors
    ///
    /// [`DataError::Malformed`] when the padding is missing.
    pub fn align(&mut self) -> Result<(), DataError> {
        let pad = (4 - self.at % 4) % 4;
        self.take(pad).map(|_| ())
    }

    /// Bytes not read yet.
    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }

    /// Fails unless the entry is fully consumed.
    ///
    /// # Errors
    ///
    /// [`DataError::Malformed`] for trailing bytes.
    pub fn finish(&self) -> Result<(), DataError> {
        if self.remaining() == 0 {
            Ok(())
        } else {
            Err(DataError::Malformed)
        }
    }

    /// Reads a count and checks that `count × min_entry` bytes can still follow, which bounds
    /// every loop over the entries by the input length.
    ///
    /// # Errors
    ///
    /// [`DataError::Malformed`] when the count cannot fit.
    pub fn count(&mut self, min_entry: usize) -> Result<u32, DataError> {
        let count = self.u32()?;
        let need = usize::try_from(count)
            .ok()
            .and_then(|c| c.checked_mul(min_entry));
        match need {
            Some(n) if n <= self.remaining() => Ok(count),
            _ => Err(DataError::Malformed),
        }
    }
}

/// Checks `entry` against `format`; `area` is the whole data area for nested `DataRef`s.
///
/// # Errors
///
/// The first structural problem found.
pub fn validate(format: DataFormat, entry: &[u8], area: &[u8]) -> Result<(), DataError> {
    let mut c = Cursor::new(entry);
    match format {
        DataFormat::StringList => string_list(&mut c).map(|_| ()),
        DataFormat::PaintList => paint_list(&mut c),
        DataFormat::ShadowList => fixed_list(&mut c, 40, MAX_PAINT_ENTRIES),
        DataFormat::TrackList => track_list(&mut c),
        DataFormat::KeyChordList | DataFormat::FontFeatures => fixed_list(&mut c, 8, u32::MAX),
        DataFormat::DashArray => dash_array(&mut c),
        DataFormat::RichText => rich_text(&mut c, area),
        DataFormat::ClipboardData => ref_list(&mut c, area, 20),
        DataFormat::FormatList => ref_list(&mut c, area, 12),
        DataFormat::SurfaceHandle => c.take(24).and_then(|_| c.finish()),
        // spec 14: the draw list is decoded by the renderer, which reads it with the same
        // bounds-checked cursor; only the 4-byte framing is checked here.
        DataFormat::DrawList => Ok(()),
    }
}

/// Decodes a `StringList` (spec 04.4).
///
/// # Errors
///
/// [`DataError`] for a malformed list or invalid UTF-8.
pub fn string_list<'a>(c: &mut Cursor<'a>) -> Result<Vec<&'a str>, DataError> {
    let count = c.count(4)?;
    let mut out = Vec::new();
    for _ in 0..count {
        let len = usize::try_from(c.u32()?).map_err(|_| DataError::Malformed)?;
        out.push(utf8(c.take(len)?)?);
        c.align()?;
    }
    c.finish()?;
    Ok(out)
}

/// Encodes a `StringList` (spec 04.4): count, then length, bytes and padding per entry.
pub fn encode_string_list<S: AsRef<str>>(items: &[S]) -> Vec<u8> {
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

/// One entry of a `ClipboardData` (spec 04.4): format, MIME type (`custom` only), content.
pub type ClipEntry<'a> = (u32, &'a str, &'a [u8]);

/// Decodes a `ClipboardData` (spec 04.4); `area` is the data area its `DataRef`s point into.
///
/// # Errors
///
/// [`DataError`] for a malformed list, a reference out of range or a MIME type that is not
/// UTF-8. The MIME type is read only for `custom` (spec 04.4); other formats get an empty one.
pub fn clipboard_data<'a>(
    entry: &'a [u8],
    area: &'a [u8],
) -> Result<Vec<ClipEntry<'a>>, DataError> {
    let mut c = Cursor::new(entry);
    let count = c.count(20)?;
    let mut out = Vec::new();
    for _ in 0..count {
        let format = c.u32()?;
        let mime_ref = c.data_ref()?;
        let mime = if format == crate::schema::enums::clipboard_format::CUSTOM {
            utf8(resolve(area, mime_ref)?)?
        } else {
            ""
        };
        let data = resolve(area, c.data_ref()?)?;
        out.push((format, mime, data));
    }
    c.finish()?;
    Ok(out)
}

/// Decodes a `FormatList` (spec 04.4): format and MIME type (`custom` only) per entry.
///
/// # Errors
///
/// [`DataError`] as for [`clipboard_data`].
pub fn format_list<'a>(entry: &'a [u8], area: &'a [u8]) -> Result<Vec<(u32, &'a str)>, DataError> {
    let mut c = Cursor::new(entry);
    let count = c.count(12)?;
    let mut out = Vec::new();
    for _ in 0..count {
        let format = c.u32()?;
        let mime_ref = c.data_ref()?;
        let mime = if format == crate::schema::enums::clipboard_format::CUSTOM {
            utf8(resolve(area, mime_ref)?)?
        } else {
            ""
        };
        out.push((format, mime));
    }
    c.finish()?;
    Ok(out)
}

/// The size of one entry of a list whose entries hold `DataRef`s after a u32 (spec 04.4
/// `ClipboardData`, `FormatList`); `None` for other formats.
pub fn ref_entry_size(format: DataFormat) -> Option<usize> {
    match format {
        DataFormat::ClipboardData => Some(20),
        DataFormat::FormatList => Some(12),
        _ => None,
    }
}

/// The list part of a self-contained value of [`self_contained`]: count and entries,
/// without the bytes after them.
///
/// # Errors
///
/// [`DataError`] when the count does not fit the bytes.
pub fn list_part(bytes: &[u8], size: usize) -> Result<&[u8], DataError> {
    let mut c = Cursor::new(bytes);
    let count = usize::try_from(c.count(size)?).map_err(|_| DataError::Malformed)?;
    bytes.get(..4 + count * size).ok_or(DataError::Malformed)
}

/// A list of `size`-byte entries with `DataRef`s into `area`, made self-contained: the bytes
/// they point to follow the list (each padded to 4) and the offsets count from the list's
/// start, as in event payloads. Also returns the byte positions of those offsets.
///
/// # Errors
///
/// [`DataError`] for a malformed list or a reference outside `area`.
pub fn self_contained(
    entry: &[u8],
    area: &[u8],
    size: usize,
) -> Result<(Vec<u8>, Vec<u32>), DataError> {
    let mut c = Cursor::new(entry);
    let count = usize::try_from(c.count(size)?).map_err(|_| DataError::Malformed)?;
    let fixed = count
        .checked_mul(size)
        .and_then(|n| n.checked_add(4))
        .ok_or(DataError::Malformed)?;
    let mut out = entry.get(..fixed).ok_or(DataError::Malformed)?.to_vec();
    let mut relocs = Vec::new();
    // spec 26.2: entries may point at the same bytes; the copy never outgrows what the
    // command sent (the list and its whole data area)
    let limit = entry.len().saturating_add(area.len());
    for i in 0..count {
        let mut at = 4 + i * size + 4;
        while at + 8 <= 4 + (i + 1) * size {
            let word = |k: usize| {
                out.get(k..k + 4)
                    .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .ok_or(DataError::Malformed)
            };
            let r = DataRef {
                offset: word(at)?,
                length: word(at + 4)?,
            };
            let bytes = resolve(area, r)?;
            let offset = if bytes.is_empty() {
                0
            } else {
                u32::try_from(out.len()).map_err(|_| DataError::Limit)?
            };
            if out.len().saturating_add(bytes.len()) > limit {
                return Err(DataError::Limit);
            }
            out.extend_from_slice(bytes);
            out.resize(out.len().next_multiple_of(4), 0);
            out.get_mut(at..at + 4)
                .ok_or(DataError::Malformed)?
                .copy_from_slice(&offset.to_le_bytes());
            relocs.push(u32::try_from(at).map_err(|_| DataError::Limit)?);
            at += 8;
        }
    }
    c.take(count * size)?;
    c.finish()?;
    Ok((out, relocs))
}

fn fixed_list(c: &mut Cursor<'_>, size: usize, max: u32) -> Result<(), DataError> {
    let count = c.count(size)?;
    if count > max {
        return Err(DataError::Limit);
    }
    c.take(size * usize::try_from(count).map_err(|_| DataError::Malformed)?)?;
    c.finish()
}

fn stops(c: &mut Cursor<'_>) -> Result<(), DataError> {
    let count = c.count(20)?;
    let mut last = f32::NEG_INFINITY;
    for _ in 0..count {
        let pos = c.f32()?;
        // spec 04.4: stops MUST be sorted by position
        if pos.partial_cmp(&last).is_none_or(std::cmp::Ordering::is_lt) {
            return Err(DataError::Malformed);
        }
        last = pos;
        c.take(16)?;
    }
    Ok(())
}

fn paint_list(c: &mut Cursor<'_>) -> Result<(), DataError> {
    let count = c.count(12)?;
    if count > MAX_PAINT_ENTRIES {
        return Err(DataError::Limit);
    }
    for _ in 0..count {
        let kind = c.u32()?;
        let size = usize::try_from(c.u32()?).map_err(|_| DataError::Malformed)?;
        let _opacity = c.f32()?;
        if size < 12 || !size.is_multiple_of(4) {
            return Err(DataError::Malformed);
        }
        let mut body = Cursor::new(c.take(size - 12)?);
        match kind {
            0 => drop(body.take(16)?),
            1 => {
                body.f32()?;
                stops(&mut body)?;
            }
            2 => {
                body.take(16)?;
                stops(&mut body)?;
            }
            3 => {
                body.take(12)?;
                stops(&mut body)?;
            }
            4 => drop(body.take(20)?),
            _ => return Err(DataError::Malformed),
        }
        body.finish()?;
    }
    c.finish()
}

/// Entry kinds of a `TrackList` (spec 04.4).
pub mod track_kind {
    /// One track of the size in `value1`/`unit1`.
    pub const SINGLE: u32 = 0;
    /// `minmax(value1 unit1, value2 unit2)`.
    pub const MINMAX: u32 = 1;
    /// `fit_content(value2 unit2)`.
    pub const FIT_CONTENT: u32 = 2;
    /// `repeat(auto-fill, minmax(...))`.
    pub const AUTO_FILL: u32 = 3;
    /// `repeat(auto-fit, minmax(...))`.
    pub const AUTO_FIT: u32 = 4;
}

/// One entry of a `TrackList` (spec 04.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Track {
    /// One of [`track_kind`].
    pub kind: u32,
    /// The size, or the minimum of a `minmax`.
    pub min: (f32, u32),
    /// The maximum of a `minmax` or the limit of `fit_content`.
    pub max: (f32, u32),
}

impl Track {
    /// spec 04.2 and CSS Grid: whether the entry's units and values are allowed.
    fn is_valid(self) -> bool {
        use crate::schema::enums::unit;
        let fixed =
            |(v, u): (f32, u32)| matches!(u, unit::PX | unit::PERCENT | unit::EM) && v >= 0.0;
        let keyword =
            |(_, u): (f32, u32)| matches!(u, unit::AUTO | unit::MIN_CONTENT | unit::MAX_CONTENT);
        let flex = |(v, u): (f32, u32)| u == unit::FR && v >= 0.0;
        let finite = self.min.0.is_finite() && self.max.0.is_finite();
        let min = fixed(self.min) || keyword(self.min);
        finite
            && match self.kind {
                track_kind::SINGLE => min || flex(self.min),
                track_kind::MINMAX => {
                    min && (fixed(self.max) || keyword(self.max) || flex(self.max))
                }
                track_kind::FIT_CONTENT => fixed(self.max),
                // an automatic repetition needs a fixed size on one side (CSS `<fixed-size>`)
                _ => {
                    (fixed(self.min) && (fixed(self.max) || keyword(self.max) || flex(self.max)))
                        || (min && fixed(self.max))
                }
            }
    }

    /// Whether the track has a fixed size on one side (CSS `<fixed-size>`), which every
    /// track of a list with an automatic repetition needs.
    fn is_fixed(self) -> bool {
        use crate::schema::enums::unit;
        let fixed = |u: u32| matches!(u, unit::PX | unit::PERCENT | unit::EM);
        match self.kind {
            track_kind::SINGLE => fixed(self.min.1),
            track_kind::FIT_CONTENT => false,
            _ => fixed(self.min.1) || fixed(self.max.1),
        }
    }
}

/// Decodes a `TrackList` under the same rules as [`validate`]; total, a list that breaks any
/// of them decodes to no entries, so data that bypassed validation (template parameters,
/// template values) never reaches layout with a NaN, negative or not allowed track.
pub fn tracks(entry: &[u8]) -> Vec<Track> {
    read_tracks(&mut Cursor::new(entry)).unwrap_or_default()
}

fn read_tracks(c: &mut Cursor<'_>) -> Result<Vec<Track>, DataError> {
    let count = c.count(20)?;
    let mut out = Vec::new();
    let mut repeats = 0;
    let mut all_fixed = true;
    let mut invalid = false;
    for _ in 0..count {
        let kind = c.u32()?;
        if kind > track_kind::AUTO_FIT {
            return Err(DataError::Malformed);
        }
        // spec 04.4: at most one repeat entry per list
        if kind >= track_kind::AUTO_FILL {
            repeats += 1;
        }
        let track = Track {
            kind,
            min: (c.f32()?, c.u32()?),
            max: (c.f32()?, c.u32()?),
        };
        invalid |= !track.is_valid();
        all_fixed &= track.is_fixed();
        out.push(track);
    }
    if repeats > 1 {
        return Err(DataError::Malformed);
    }
    c.finish()?;
    // spec 04.2: a unit not allowed here; CSS: with an automatic repetition every track
    // needs a fixed size
    if invalid || (repeats == 1 && !all_fixed) {
        return Err(DataError::Invalid);
    }
    Ok(out)
}

fn track_list(c: &mut Cursor<'_>) -> Result<(), DataError> {
    read_tracks(c).map(|_| ())
}

/// Whether a `TrackList` holds an automatic repetition, which `grid_auto_*` do not allow.
pub fn has_repeat(entry: &[u8]) -> bool {
    tracks(entry)
        .iter()
        .any(|t| t.kind >= track_kind::AUTO_FILL)
}

fn dash_array(c: &mut Cursor<'_>) -> Result<(), DataError> {
    let count = c.u32()?;
    c.f32()?;
    let need = usize::try_from(count)
        .ok()
        .and_then(|n| n.checked_mul(4))
        .ok_or(DataError::Malformed)?;
    c.take(need)?;
    c.finish()
}

fn ref_list(c: &mut Cursor<'_>, area: &[u8], size: usize) -> Result<(), DataError> {
    let count = c.count(size)?;
    for _ in 0..count {
        let mut entry = Cursor::new(c.take(size)?);
        entry.u32()?;
        while entry.remaining() >= 8 {
            resolve(area, entry.data_ref()?)?;
        }
    }
    c.finish()
}

fn rich_text(c: &mut Cursor<'_>, area: &[u8]) -> Result<(), DataError> {
    let text = utf8(resolve(area, c.data_ref()?)?)?;
    let chars = u32::try_from(text.chars().count()).map_err(|_| DataError::Limit)?;
    let spans = c.count(16)?;
    if spans > MAX_SPANS {
        return Err(DataError::Limit);
    }
    for _ in 0..spans {
        let (start, end, props) = (c.u32()?, c.u32()?, c.u32()?);
        c.u32()?;
        if start > end || end > chars {
            return Err(DataError::Malformed);
        }
        let props = usize::try_from(props).map_err(|_| DataError::Malformed)?;
        if props.checked_mul(20).is_none_or(|n| n > c.remaining()) {
            return Err(DataError::Malformed);
        }
        for _ in 0..props {
            let mut p = Cursor::new(c.take(20)?);
            let head = p.u32()?;
            let (prop_id, kind) = ((head & 0xFFFF) as u16, head >> 16);
            if !span_property_allowed(prop_id) {
                return Err(DataError::Malformed);
            }
            match kind {
                0 => {}
                1 => drop(resolve(area, p.data_ref()?)?),
                _ => return Err(DataError::Malformed),
            }
        }
    }
    c.finish()
}

/// spec 04.4 `RichText`: inheritable properties of the Text group plus `span_link` and
/// `span_background`.
fn span_property_allowed(id: u16) -> bool {
    use crate::schema::prop;
    PropertyInfo::get(id).is_some_and(|p| {
        (p.group == "Text" && p.inherit && !matches!(p.ty, ValueType::Data(DataFormat::RichText)))
            || id == prop::SPAN_LINK
            || id == prop::SPAN_BACKGROUND
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(ws: &[u32]) -> Vec<u8> {
        ws.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn string_list_round_trip() {
        let mut bytes = words(&[2, 5]);
        bytes.extend_from_slice(b"Inter\0\0\0");
        bytes.extend(words(&[0]));
        let list = string_list(&mut Cursor::new(&bytes)).unwrap();
        assert_eq!(list, ["Inter", ""]);
    }

    #[test]
    fn encoded_string_list_decodes() {
        let bytes = encode_string_list(&["Inter", "Noto Sans"]);
        assert_eq!(bytes.len() % 4, 0);
        assert_eq!(
            string_list(&mut Cursor::new(&bytes)),
            Ok(vec!["Inter", "Noto Sans"])
        );
    }

    #[test]
    fn ref_lists_become_self_contained() {
        // a FormatList entry for custom "a/b" whose MIME type lies at 16 in the area
        let mut area = vec![0u8; 16];
        area.extend_from_slice(b"a/b\0");
        let entry = words(&[1, 6, 16, 3]);
        let (bytes, relocs) = self_contained(&entry, &area, 12).unwrap();
        assert_eq!(relocs, [8]);
        let list = list_part(&bytes, 12).unwrap();
        assert_eq!(format_list(list, &bytes).unwrap(), [(6, "a/b")]);
        // a reference outside the area is refused
        assert!(self_contained(&words(&[1, 6, 64, 3]), &area, 12).is_err());
        assert!(self_contained(&words(&[2, 6, 16, 3]), &area, 12).is_err());
        // many entries on the same large bytes would copy them each time: refused
        let big = vec![0u8; 4096];
        let mut many = words(&[64]);
        for _ in 0..64 {
            many.extend(words(&[6, 0, 4096]));
        }
        assert_eq!(
            self_contained(&many, &big, 12).map(|_| ()),
            Err(DataError::Limit)
        );
    }

    #[test]
    fn string_list_rejects_huge_count() {
        let bytes = words(&[u32::MAX]);
        assert_eq!(
            string_list(&mut Cursor::new(&bytes)),
            Err(DataError::Malformed)
        );
    }

    #[test]
    fn shadow_list_limit() {
        let mut bytes = words(&[65]);
        bytes.resize(4 + 65 * 40, 0);
        assert_eq!(
            validate(DataFormat::ShadowList, &bytes, &[]),
            Err(DataError::Limit)
        );
    }

    #[test]
    fn paint_list_unsorted_stops() {
        // one linear gradient with two stops in the wrong order
        let mut body = words(&[1, 12 + 4 + 4 + 40, 1.0f32.to_bits(), 90.0f32.to_bits(), 2]);
        body.extend(words(&[
            0.8f32.to_bits(),
            0,
            0,
            0,
            0,
            0.2f32.to_bits(),
            0,
            0,
            0,
            0,
        ]));
        let mut list = words(&[1]);
        list.extend(body);
        assert_eq!(
            validate(DataFormat::PaintList, &list, &[]),
            Err(DataError::Malformed)
        );
    }

    #[test]
    fn track_list_two_repeats() {
        let mut bytes = words(&[2]);
        bytes.extend(words(&[3, 0, 0, 0, 0, 4, 0, 0, 0, 0]));
        assert_eq!(
            validate(DataFormat::TrackList, &bytes, &[]),
            Err(DataError::Malformed)
        );
    }

    /// One `TrackList` entry: kind, value1, unit1, value2, unit2.
    fn track(kind: u32, v1: f32, u1: u32, v2: f32, u2: u32) -> [u32; 5] {
        [kind, v1.to_bits(), u1, v2.to_bits(), u2]
    }

    fn track_bytes(entries: &[[u32; 5]]) -> Vec<u8> {
        let mut bytes = words(&[u32::try_from(entries.len()).unwrap()]);
        for e in entries {
            bytes.extend(words(e));
        }
        bytes
    }

    #[test]
    fn track_list_units() {
        use crate::schema::enums::unit;
        let ok = [
            track(0, 1.0, unit::FR, 0.0, 0),
            track(0, 0.0, unit::MIN_CONTENT, 0.0, 0),
            track(1, 10.0, unit::PX, 2.0, unit::FR),
            track(2, 0.0, 0, 50.0, unit::PERCENT),
        ];
        assert_eq!(
            validate(DataFormat::TrackList, &track_bytes(&ok), &[]),
            Ok(())
        );
        for bad in [
            // fr as the minimum of minmax
            track(1, 1.0, unit::FR, 10.0, unit::PX),
            // fit_content needs a length
            track(2, 0.0, 0, 0.0, unit::AUTO),
            // none is only for max_width and max_height
            track(0, 0.0, unit::NONE, 0.0, 0),
            track(0, -5.0, unit::PX, 0.0, 0),
            track(0, f32::NAN, unit::PX, 0.0, 0),
            // an automatic repetition needs a fixed size
            track(3, 0.0, unit::AUTO, 1.0, unit::FR),
        ] {
            assert_eq!(
                validate(DataFormat::TrackList, &track_bytes(&[bad]), &[]),
                Err(DataError::Invalid),
                "{bad:?}"
            );
        }
        // other tracks next to an automatic repetition must be fixed too
        let mixed = [
            track(3, 50.0, unit::PX, 1.0, unit::FR),
            track(0, 1.0, unit::FR, 0.0, 0),
        ];
        assert_eq!(
            validate(DataFormat::TrackList, &track_bytes(&mixed), &[]),
            Err(DataError::Invalid)
        );
    }

    #[test]
    fn track_list_decodes_and_finds_repeats() {
        use crate::schema::enums::unit;
        let list = track_bytes(&[
            track(0, 20.0, unit::PX, 0.0, 0),
            track(4, 30.0, unit::PX, 1.0, unit::FR),
        ]);
        let t = tracks(&list);
        assert_eq!(t.len(), 2);
        assert_eq!(t[1].max, (1.0, unit::FR));
        assert!(has_repeat(&list));
        // a list shorter than its count, or one that breaks a rule, decodes to nothing
        assert_eq!(tracks(&list[..10]).len(), 0);
        assert!(tracks(&track_bytes(&[track(0, f32::NAN, unit::PX, 0.0, 0)])).is_empty());
        assert!(tracks(&track_bytes(&[track(0, -1.0, unit::FR, 0.0, 0)])).is_empty());
        let two_repeats = track_bytes(&[
            track(3, 20.0, unit::PX, 1.0, unit::FR),
            track(4, 20.0, unit::PX, 1.0, unit::FR),
        ]);
        assert!(tracks(&two_repeats).is_empty());
    }

    #[test]
    fn rich_text_span_past_end() {
        let area = b"Hi\0\0".to_vec();
        let entry = words(&[0, 2, 1, 0, 3, 0, 0]);
        assert_eq!(
            validate(DataFormat::RichText, &entry, &area),
            Err(DataError::Malformed)
        );
    }
}
