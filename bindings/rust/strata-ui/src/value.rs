//! Property and parameter values owned by elements.

use strata_binding::Value;

use crate::widget::ParamKind;

/// A property value owned by an element (the owned form of layer 1's [`Value`]).
#[derive(Clone, Debug, PartialEq)]
pub enum PropValue {
    /// `f32`.
    F32(f32),
    /// `i32`.
    I32(i32),
    /// `u32`, `enum`, `flags`, `resource` and `node`.
    U32(u32),
    /// `bool`.
    Bool(bool),
    /// `color`, `vec4` and `rect`.
    F32x4([f32; 4]),
    /// `vec2`.
    F32x2([f32; 2]),
    /// `length`: value and `Unit`.
    Length(f32, u32),
    /// `gridline`: start, end, span.
    Grid(i32, i32, u32),
    /// `string`.
    Text(String),
    /// `data:*`, already encoded.
    Bytes(Vec<u8>),
}

impl PropValue {
    /// Equal for the diff: floats by their bits, so a NaN is not sent again on every render.
    pub(crate) fn same(&self, other: &Self) -> bool {
        let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<_>>();
        match (self, other) {
            (Self::F32(a), Self::F32(b)) => a.to_bits() == b.to_bits(),
            (Self::F32x4(a), Self::F32x4(b)) => bits(a) == bits(b),
            (Self::F32x2(a), Self::F32x2(b)) => bits(a) == bits(b),
            (Self::Length(a, u), Self::Length(b, w)) => a.to_bits() == b.to_bits() && u == w,
            _ => self == other,
        }
    }

    /// The type's name, for errors.
    pub(crate) fn type_name(&self) -> &'static str {
        match self {
            Self::F32(_) => "f32",
            Self::I32(_) => "i32",
            Self::U32(_) => "u32",
            Self::Bool(_) => "bool",
            Self::F32x4(_) => "color or vec4",
            Self::F32x2(_) => "vec2",
            Self::Length(..) => "length",
            Self::Grid(..) => "gridline",
            Self::Text(_) => "string",
            Self::Bytes(_) => "data",
        }
    }

    pub(crate) fn as_value(&self) -> Value<'_> {
        match self {
            Self::F32(v) => Value::F32(*v),
            Self::I32(v) => Value::I32(*v),
            Self::U32(v) => Value::U32(*v),
            Self::Bool(v) => Value::Bool(*v),
            Self::F32x4(v) => Value::F32x4(*v),
            Self::F32x2(v) => Value::F32x2(*v),
            Self::Length(v, u) => Value::Length(*v, *u),
            Self::Grid(s, e, n) => Value::Grid(*s, *e, *n),
            Self::Text(t) => Value::Text(t),
            Self::Bytes(b) => Value::Bytes(b),
        }
    }

    /// The four value words of a fixed-size value (spec 04); `None` for strings and data.
    pub(crate) fn words(&self) -> Option<[u32; 4]> {
        Some(match self {
            Self::F32(v) => [v.to_bits(), 0, 0, 0],
            Self::I32(v) => [u32::from_le_bytes(v.to_le_bytes()), 0, 0, 0],
            Self::U32(v) => [*v, 0, 0, 0],
            Self::Bool(v) => [u32::from(*v), 0, 0, 0],
            Self::F32x4(v) => v.map(f32::to_bits),
            Self::F32x2(v) => [v[0].to_bits(), v[1].to_bits(), 0, 0],
            Self::Length(v, u) => [v.to_bits(), *u, 0, 0],
            Self::Grid(s, e, n) => [
                u32::from_le_bytes(s.to_le_bytes()),
                u32::from_le_bytes(e.to_le_bytes()),
                *n,
                0,
            ],
            Self::Text(_) | Self::Bytes(_) => return None,
        })
    }

    /// The bytes of a string or data value.
    pub(crate) fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(t) => t.as_bytes(),
            Self::Bytes(b) => b,
            _ => &[],
        }
    }
}

macro_rules! from {
    ($($ty:ty => $variant:ident),* $(,)?) => {$(
        impl From<$ty> for PropValue {
            fn from(v: $ty) -> Self {
                Self::$variant(v)
            }
        }
    )*};
}

from! {
    f32 => F32,
    i32 => I32,
    u32 => U32,
    bool => Bool,
    [f32; 4] => F32x4,
    [f32; 2] => F32x2,
    String => Text,
    Vec<u8> => Bytes,
}

impl From<&str> for PropValue {
    fn from(v: &str) -> Self {
        Self::Text(v.to_owned())
    }
}

/// A Rust type the value of a `VALUE_CHANGED` converts into, for
/// [`Element::on_param`](crate::Element::on_param).
pub trait FromParam: Sized {
    /// Whether a parameter of type `kind` converts into `Self`; a handler for a parameter
    /// it does not fails the render with [`Error::ParamType`](crate::Error::ParamType).
    fn accepts(kind: ParamKind) -> bool;

    /// The value as `Self`; `None` when it has another type.
    fn from_param(value: &PropValue) -> Option<Self>;
}

impl FromParam for PropValue {
    fn accepts(_: ParamKind) -> bool {
        true
    }

    fn from_param(value: &PropValue) -> Option<Self> {
        Some(value.clone())
    }
}

macro_rules! from_param {
    ($($ty:ty => $variant:ident ($($kind:ident)|+)),* $(,)?) => {$(
        impl FromParam for $ty {
            fn accepts(kind: ParamKind) -> bool {
                matches!(kind, $(ParamKind::$kind)|+)
            }

            fn from_param(value: &PropValue) -> Option<Self> {
                match value {
                    PropValue::$variant(v) => Some(*v),
                    _ => None,
                }
            }
        }
    )*};
}

from_param! {
    i32 => I32(I32),
    u32 => U32(U32 | Resource | Node | Enum),
    bool => Bool(Bool),
    [f32; 4] => F32x4(Color | Vec4),
    [f32; 2] => F32x2(Vec2),
}

impl FromParam for String {
    fn accepts(kind: ParamKind) -> bool {
        kind == ParamKind::String
    }

    fn from_param(value: &PropValue) -> Option<Self> {
        match value {
            PropValue::Text(v) => Some(v.clone()),
            _ => None,
        }
    }
}

impl FromParam for Vec<u8> {
    fn accepts(kind: ParamKind) -> bool {
        kind == ParamKind::Data
    }

    fn from_param(value: &PropValue) -> Option<Self> {
        match value {
            PropValue::Bytes(v) => Some(v.clone()),
            _ => None,
        }
    }
}

impl FromParam for f32 {
    fn accepts(kind: ParamKind) -> bool {
        matches!(kind, ParamKind::F32 | ParamKind::Length)
    }

    fn from_param(value: &PropValue) -> Option<Self> {
        match value {
            PropValue::F32(v) | PropValue::Length(v, _) => Some(*v),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FromParam, PropValue};
    use crate::widget::ParamKind;

    #[test]
    fn values_convert_both_ways() {
        assert_eq!(PropValue::from("a"), PropValue::Text("a".into()));
        assert_eq!(PropValue::from(2u32).words(), Some([2, 0, 0, 0]));
        assert_eq!(PropValue::from(-1).words(), Some([u32::MAX, 0, 0, 0]));
        assert_eq!(PropValue::Text("x".into()).words(), None);
        assert_eq!(bool::from_param(&PropValue::Bool(true)), Some(true));
        assert_eq!(f32::from_param(&PropValue::Bool(true)), None);
        assert!(f32::accepts(ParamKind::Length));
        assert!(!f32::accepts(ParamKind::U32));
        assert!(u32::accepts(ParamKind::Enum));
        assert!(!String::accepts(ParamKind::Bool));
        assert!(PropValue::accepts(ParamKind::Data));
        assert_eq!(
            String::from_param(&PropValue::Text("hi".into())).as_deref(),
            Some("hi")
        );
    }
}
