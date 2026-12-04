//! Any bytes through the DataGrid data types (spec 21.5): `ColumnList` with titles resolved
//! against the same bytes, `IndexRanges` and `U32Array`.
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata::resource::grid_data::{
    encode_columns, parse_columns, parse_ranges, parse_u32s, stored_columns, toggle,
};

fuzz_target!(|data: &[u8]| {
    let title = |offset: u32, len: u32| {
        let start = offset as usize;
        data.get(start..start.checked_add(len as usize)?).map(<[u8]>::to_vec)
    };
    if let Ok(columns) = parse_columns(data, title) {
        // what the grid keeps reads back the same
        assert_eq!(stored_columns(&encode_columns(&columns)), columns);
    }
    if let Ok(ranges) = parse_ranges(data) {
        let _ = toggle(&ranges, ranges.first().map_or(0, |r| r.0));
    }
    let _ = parse_u32s(data);
});
