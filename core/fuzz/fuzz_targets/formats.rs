//! Any bytes through the validation of every sub-format of the data area (spec 04.4), and
//! through the draw list decoder (spec 14.7): what it keeps encodes and decodes again to the
//! same commands.
#![no_main]

use libfuzzer_sys::fuzz_target;
use strata::parser::draw_list::{decode, decode_stored, encode};
use strata::parser::formats::validate;
use strata::schema::DataFormat;

const FORMATS: [DataFormat; 12] = [
    DataFormat::StringList,
    DataFormat::PaintList,
    DataFormat::ShadowList,
    DataFormat::TrackList,
    DataFormat::KeyChordList,
    DataFormat::FontFeatures,
    DataFormat::DashArray,
    DataFormat::RichText,
    DataFormat::ClipboardData,
    DataFormat::FormatList,
    DataFormat::SurfaceHandle,
    DataFormat::DrawList,
];

fuzz_target!(|data: &[u8]| {
    if let Some((&pick, rest)) = data.split_first() {
        let format = FORMATS[usize::from(pick) % FORMATS.len()];
        // the entry is also the whole data area, so DataRefs inside it can point anywhere
        let _ = validate(format, rest, rest);
        if format == DataFormat::DrawList {
            let list = decode(rest, rest);
            if let Ok(stored) = encode(&list.ops) {
                let again = decode_stored(&stored);
                assert_eq!(again.ops, list.ops);
                assert_eq!(again.problem(), None);
            }
        }
    }
});
