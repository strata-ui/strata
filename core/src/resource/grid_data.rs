//! The data types of the native component DataGrid (spec 21.5): `ColumnList`, `IndexRanges`
//! and `U32Array`.
//!
//! Parsing is total (rule N6): every input gives a value or an error, never a panic, and
//! the work is bounded by the input's length.

/// Column flag: the column sorts on a header click.
pub const SORTABLE: u32 = 1;
/// Column flag: the header's right edge resizes the column.
pub const RESIZABLE: u32 = 1 << 1;
/// Column flag: the header can be dragged to another place.
pub const REORDERABLE: u32 = 1 << 2;
/// Column flag: the column is not shown.
pub const HIDDEN: u32 = 1 << 3;

/// Most columns a grid takes.
pub const MAX_COLUMNS: usize = 1024;

/// Bytes per column entry of a `ColumnList`.
const ENTRY: usize = 40;

/// One column of a `ColumnList`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Column {
    /// Header text.
    pub title: String,
    /// Width in px.
    pub width: f32,
    /// Smallest width in px.
    pub min_width: f32,
    /// Largest width in px; 0 = none.
    pub max_width: f32,
    /// [`SORTABLE`], [`RESIZABLE`], [`REORDERABLE`], [`HIDDEN`].
    pub flags: u32,
    /// 0 start, 1 center, 2 end.
    pub align: u32,
    /// The app's ID of the column.
    pub id: u32,
}

impl Column {
    /// Whether flag `bit` is set.
    #[must_use]
    pub fn has(&self, bit: u32) -> bool {
        self.flags & bit != 0
    }

    /// `width` within `min_width` and `max_width`.
    #[must_use]
    pub fn clamp(&self, width: f32) -> f32 {
        let max = if self.max_width > 0.0 {
            self.max_width.max(self.min_width)
        } else {
            f32::MAX
        };
        let width = if width.is_finite() { width } else { 0.0 };
        width.clamp(self.min_width.max(0.0), max)
    }
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn finite(w: u32) -> f32 {
    let f = f32::from_bits(w);
    if f.is_finite() { f.max(0.0) } else { 0.0 }
}

/// Parses a `ColumnList`; `title` resolves a title's `DataRef` (offset, length).
///
/// # Errors
///
/// A message for a short list, too many columns, a title that cannot be resolved or that is
/// not UTF-8, or an unknown alignment.
pub fn parse_columns(
    bytes: &[u8],
    title: impl Fn(u32, u32) -> Option<Vec<u8>>,
) -> Result<Vec<Column>, String> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let count = word(bytes, 0).ok_or("ColumnList: no count")? as usize;
    if count > MAX_COLUMNS {
        return Err(format!("ColumnList: more than {MAX_COLUMNS} columns"));
    }
    if bytes.len() < 4 + count * ENTRY {
        return Err("ColumnList: shorter than its count".into());
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let at = 4 + i * ENTRY;
        let w = |k: usize| word(bytes, at + 4 * k).unwrap_or(0);
        let raw = title(w(0), w(1)).ok_or("ColumnList: a title lies outside the data")?;
        let title = String::from_utf8(raw).map_err(|_| "ColumnList: a title is not UTF-8")?;
        let align = w(6);
        if align > 2 {
            return Err(format!("ColumnList: unknown alignment {align}"));
        }
        out.push(Column {
            title,
            width: finite(w(2)),
            min_width: finite(w(3)),
            max_width: finite(w(4)),
            flags: w(5),
            align,
            id: w(7),
        });
    }
    Ok(out)
}

/// A `ColumnList` whose title `DataRef`s count from the start of the list itself: how a
/// grid keeps its columns, so the value stands on its own.
#[must_use]
pub fn encode_columns(columns: &[Column]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut titles: Vec<u8> = Vec::new();
    let base = 4 + columns.len() * ENTRY;
    out.extend(u32::try_from(columns.len()).unwrap_or(0).to_le_bytes());
    for c in columns {
        let offset = base + titles.len();
        for w in [
            u32::try_from(offset).unwrap_or(0),
            u32::try_from(c.title.len()).unwrap_or(0),
            c.width.to_bits(),
            c.min_width.to_bits(),
            c.max_width.to_bits(),
            c.flags,
            c.align,
            c.id,
            0,
            0,
        ] {
            out.extend(w.to_le_bytes());
        }
        titles.extend(c.title.as_bytes());
        titles.resize(titles.len().next_multiple_of(4), 0);
    }
    out.extend(titles);
    out
}

/// Parses a list [`encode_columns`] made (titles relative to the list).
#[must_use]
pub fn stored_columns(bytes: &[u8]) -> Vec<Column> {
    parse_columns(bytes, |offset, len| {
        let start = offset as usize;
        bytes
            .get(start..start.checked_add(len as usize)?)
            .map(<[u8]>::to_vec)
    })
    .unwrap_or_default()
}

/// Parses `IndexRanges`: ascending, non-overlapping `[start, end)` ranges.
///
/// # Errors
///
/// A message for a short list, an empty or reversed range, or ranges out of order.
pub fn parse_ranges(bytes: &[u8]) -> Result<Vec<(u32, u32)>, String> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let count = word(bytes, 0).ok_or("IndexRanges: no count")? as usize;
    if bytes.len() < 4 + count.saturating_mul(8) {
        return Err("IndexRanges: shorter than its count".into());
    }
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(count);
    for i in 0..count {
        let start = word(bytes, 4 + 8 * i).unwrap_or(0);
        let end = word(bytes, 8 + 8 * i).unwrap_or(0);
        if end <= start {
            return Err(format!("IndexRanges: range {i} is empty or reversed"));
        }
        // adjacent ranges are allowed: only overlaps and disorder are not
        if out.last().is_some_and(|(_, e)| start < *e) {
            return Err(format!(
                "IndexRanges: range {i} is not after the one before"
            ));
        }
        out.push((start, end));
    }
    Ok(out)
}

/// `IndexRanges` of `ranges`.
#[must_use]
pub fn encode_ranges(ranges: &[(u32, u32)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + ranges.len() * 8);
    out.extend(u32::try_from(ranges.len()).unwrap_or(0).to_le_bytes());
    for (s, e) in ranges {
        out.extend(s.to_le_bytes());
        out.extend(e.to_le_bytes());
    }
    out
}

/// Parses a `U32Array`.
///
/// # Errors
///
/// A message for a short array.
pub fn parse_u32s(bytes: &[u8]) -> Result<Vec<u32>, String> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let count = word(bytes, 0).ok_or("U32Array: no count")? as usize;
    if bytes.len() < 4 + count.saturating_mul(4) {
        return Err("U32Array: shorter than its count".into());
    }
    Ok((0..count)
        .map(|i| word(bytes, 4 + 4 * i).unwrap_or(0))
        .collect())
}

/// Whether `row` lies in one of `ranges`.
#[must_use]
pub fn contains(ranges: &[(u32, u32)], row: u32) -> bool {
    let i = ranges.partition_point(|(_, e)| *e <= row);
    ranges.get(i).is_some_and(|(s, _)| *s <= row)
}

/// The ranges of a set of rows, merged.
fn normalize(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.retain(|(s, e)| s < e);
    ranges.sort_unstable();
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// `ranges` with `row` added or taken out.
#[must_use]
pub fn toggle(ranges: &[(u32, u32)], row: u32) -> Vec<(u32, u32)> {
    if contains(ranges, row) {
        let mut out = Vec::with_capacity(ranges.len() + 1);
        for &(s, e) in ranges {
            if s <= row && row < e {
                out.push((s, row));
                out.push((row + 1, e));
            } else {
                out.push((s, e));
            }
        }
        normalize(out)
    } else {
        let mut out = ranges.to_vec();
        out.push((row, row.saturating_add(1)));
        normalize(out)
    }
}

/// The rows from `a` to `b`, both included.
#[must_use]
pub fn span(a: u32, b: u32) -> Vec<(u32, u32)> {
    vec![(a.min(b), a.max(b).saturating_add(1))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_round_trip_with_their_titles() {
        let columns = vec![
            Column {
                title: "Name".into(),
                width: 120.0,
                min_width: 40.0,
                max_width: 0.0,
                flags: SORTABLE | RESIZABLE,
                align: 0,
                id: 7,
            },
            Column {
                title: "Größe".into(),
                width: 60.0,
                align: 2,
                id: 9,
                ..Column::default()
            },
        ];
        let bytes = encode_columns(&columns);
        assert_eq!(stored_columns(&bytes), columns);
        assert_eq!(columns[0].clamp(10.0).to_bits(), 40.0_f32.to_bits());
        assert_eq!(columns[0].clamp(f32::NAN).to_bits(), 40.0_f32.to_bits());
    }

    #[test]
    fn bad_lists_are_errors_not_panics() {
        let title = |_: u32, _: u32| Some(Vec::new());
        assert!(parse_columns(&[1, 0, 0, 0], title).is_err());
        assert!(parse_columns(&u32::MAX.to_le_bytes(), title).is_err());
        let mut one = encode_columns(&[Column::default()]);
        one[28] = 9; // alignment
        assert!(parse_columns(&one, title).is_err());
        assert!(parse_columns(&encode_columns(&[Column::default()]), |_, _| None).is_err());
        assert!(parse_ranges(&encode_ranges(&[(3, 3)])).is_err());
        assert!(parse_ranges(&encode_ranges(&[(4, 6), (5, 9)])).is_err());
        assert!(parse_ranges(&encode_ranges(&[(4, 6), (2, 3)])).is_err());
        assert_eq!(
            parse_ranges(&encode_ranges(&[(1, 3), (3, 5)])),
            Ok(vec![(1, 3), (3, 5)])
        );
        assert!(contains(&[(1, 3), (3, 5)], 3));
        assert!(parse_ranges(&[2, 0, 0, 0, 1, 0, 0, 0]).is_err());
        assert!(parse_u32s(&u32::MAX.to_le_bytes()).is_err());
        assert_eq!(parse_u32s(&[]), Ok(Vec::new()));
    }

    #[test]
    fn ranges_toggle_and_merge() {
        let r = parse_ranges(&encode_ranges(&[(1, 3), (5, 6)])).unwrap_or_default();
        assert!(contains(&r, 2) && !contains(&r, 3) && contains(&r, 5));
        assert_eq!(toggle(&r, 3), vec![(1, 4), (5, 6)]);
        assert_eq!(toggle(&toggle(&r, 3), 4), vec![(1, 6)]);
        assert_eq!(toggle(&r, 1), vec![(2, 3), (5, 6)]);
        assert_eq!(toggle(&r, 5), vec![(1, 3)]);
        assert_eq!(span(4, 2), vec![(2, 5)]);
    }
}
