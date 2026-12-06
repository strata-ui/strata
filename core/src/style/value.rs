//! Validation of fixed-size values for `SET` (spec 04.1, 04.2).

use crate::schema::{DefaultValue, PropertyInfo, ValueType, enums};

/// Why a value was refused (`INVALID_VALUE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueError {
    /// `SET` on a string or data property, or `SET_DATA` on a fixed one.
    WrongCommand,
    /// NaN or infinity where the property does not allow it.
    NotFinite,
    /// A bool other than 0 or 1.
    NotBool,
    /// An unknown enum value.
    UnknownEnumValue,
    /// A unit the property does not accept.
    UnitNotAllowed,
}

fn f(word: u32) -> f32 {
    f32::from_bits(word)
}

/// Which non-finite values the default of a property shows to be allowed (spec 04.1: "NaN and
/// ±inf only where the property allows them (default NaN or inf)").
fn allows_non_finite(info: &PropertyInfo, word_index: usize) -> (bool, bool) {
    match info.default {
        DefaultValue::Fixed(w) => {
            let d = f(w.get(word_index).copied().unwrap_or(0));
            (d.is_nan(), d.is_infinite())
        }
        _ => (false, false),
    }
}

fn check_float(info: &PropertyInfo, words: &[u32; 4], count: usize) -> Result<(), ValueError> {
    for (i, w) in words.iter().take(count).enumerate() {
        let value = f(*w);
        let (nan_ok, inf_ok) = allows_non_finite(info, i);
        if (value.is_nan() && !nan_ok) || (value.is_infinite() && !inf_ok) {
            return Err(ValueError::NotFinite);
        }
    }
    Ok(())
}

/// spec 04.2: which units a length property accepts.
fn unit_allowed(info: &PropertyInfo, unit: u32) -> bool {
    match unit {
        enums::unit::PX | enums::unit::PERCENT | enums::unit::EM => true,
        enums::unit::AUTO => {
            matches!(info.default, DefaultValue::Fixed([_, u, _, _]) if u == enums::unit::AUTO)
                || info.name.starts_with("margin_")
        }
        enums::unit::MIN_CONTENT | enums::unit::MAX_CONTENT => matches!(
            info.name,
            "width"
                | "height"
                | "min_width"
                | "min_height"
                | "max_width"
                | "max_height"
                | "flex_basis"
        ),
        enums::unit::NONE => info.name.starts_with("max_"),
        // fr is only valid in grid tracks, which are TrackList data, not length properties
        _ => false,
    }
}

/// Checks and normalizes a fixed-size value for `SET` (spec 04.1). Colors are clamped to
/// 0..1, unknown flag bits are dropped; the second element reports dropped bits for
/// `VALIDATE`.
///
/// # Errors
///
/// The reason the value is invalid.
pub fn validate_fixed(
    info: &PropertyInfo,
    words: [u32; 4],
) -> Result<([u32; 4], bool), ValueError> {
    let mut out = words;
    let mut dropped_bits = false;
    match info.ty {
        ValueType::String | ValueType::Data(_) => return Err(ValueError::WrongCommand),
        ValueType::F32 => {
            check_float(info, &words, 1)?;
            out = [words[0], 0, 0, 0];
        }
        ValueType::I32 | ValueType::U32 | ValueType::Resource | ValueType::Node => {
            out = [words[0], 0, 0, 0];
        }
        ValueType::Bool => {
            if words[0] > 1 {
                return Err(ValueError::NotBool);
            }
            out = [words[0], 0, 0, 0];
        }
        ValueType::Enum(index) => {
            if !index.info().is_some_and(|e| e.contains(words[0])) {
                return Err(ValueError::UnknownEnumValue);
            }
            out = [words[0], 0, 0, 0];
        }
        ValueType::Flags(index) => {
            let mask = index.info().map_or(0, |e| e.mask);
            dropped_bits = words[0] & !mask != 0;
            out = [words[0] & mask, 0, 0, 0];
        }
        ValueType::Color => {
            for (o, w) in out.iter_mut().zip(words) {
                let c = f(w);
                if c.is_nan() {
                    return Err(ValueError::NotFinite);
                }
                *o = c.clamp(0.0, 1.0).to_bits();
            }
        }
        ValueType::Length => {
            if !unit_allowed(info, words[1]) {
                return Err(ValueError::UnitNotAllowed);
            }
            let value_matters = matches!(
                words[1],
                enums::unit::PX | enums::unit::PERCENT | enums::unit::EM
            );
            if value_matters {
                check_float(info, &words, 1)?;
            }
            out = [if value_matters { words[0] } else { 0 }, words[1], 0, 0];
        }
        ValueType::Vec2 => {
            check_float(info, &words, 2)?;
            out = [words[0], words[1], 0, 0];
        }
        ValueType::Vec4 | ValueType::Rect => check_float(info, &words, 4)?,
        ValueType::Gridline => out = [words[0], words[1], words[2], 0],
    }
    Ok((out, dropped_bits))
}
