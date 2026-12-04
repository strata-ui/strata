//! Schema types: generated constants and catalogs (spec 29.5 step 2), plus the ID newtypes and
//! descriptor types the generated tables are built from.
//!
//! Everything numeric in here comes from `schema/strata.schema.toml` through `core/build.rs`;
//! nothing is typed by hand (N3).

#[allow(
    clippy::unreadable_literal,
    clippy::doc_markdown,
    clippy::too_many_lines,
    clippy::match_same_arms,
    reason = "generated from the schema; doc text is copied verbatim"
)]
mod generated {
    use super::{
        ChildRule, DataFormat, DefaultValue, EnumIndex, EnumInfo, PropertyInfo, ValueType,
    };
    include!(concat!(env!("OUT_DIR"), "/schema_generated.rs"));
}

pub use generated::*;

/// Which children a node type accepts (spec 05.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildRule {
    /// No children.
    None,
    /// Any number of item children.
    Many,
    /// Item children; a window is expected to have content.
    OneOrMore,
    /// Only `menu_item` children.
    MenuItems,
    /// Children go into template slots.
    Slots,
}

/// Index into [`ENUMS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumIndex(pub u16);

impl EnumIndex {
    /// The enum this index refers to.
    pub fn info(self) -> Option<&'static EnumInfo> {
        ENUMS.get(usize::from(self.0))
    }
}

/// Value range of an enum or flag enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumInfo {
    /// Schema name.
    pub name: &'static str,
    /// First value of a plain enum.
    pub start: u32,
    /// Number of values.
    pub count: u32,
    /// Whether the values are bit flags.
    pub flags: bool,
    /// All known bits of a flag enum, 0 for plain enums.
    pub mask: u32,
    /// The value names in schema order: plain values count from `start`, flags are
    /// `1 << position`.
    pub names: &'static [&'static str],
}

impl EnumInfo {
    /// The value of `name` (a single flag for flag enums).
    pub fn value(&self, name: &str) -> Option<u32> {
        let pos = u32::try_from(self.names.iter().position(|n| *n == name)?).ok()?;
        if self.flags {
            1u32.checked_shl(pos)
        } else {
            self.start.checked_add(pos)
        }
    }

    /// The enum named `name` in the schema.
    pub fn by_name(name: &str) -> Option<&'static Self> {
        ENUMS.iter().find(|e| e.name == name)
    }

    /// Whether `value` is a known value of a plain enum.
    pub fn contains(&self, value: u32) -> bool {
        value >= self.start && value - self.start < self.count
    }
}

/// Sub-formats in the data area (spec 04.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataFormat {
    /// `StringList`.
    StringList,
    /// `PaintList`.
    PaintList,
    /// `ShadowList`.
    ShadowList,
    /// `TrackList`.
    TrackList,
    /// `KeyChordList`.
    KeyChordList,
    /// `FontFeatures`.
    FontFeatures,
    /// `DashArray`.
    DashArray,
    /// `RichText`.
    RichText,
    /// `ClipboardData`.
    ClipboardData,
    /// `FormatList`.
    FormatList,
    /// `SurfaceHandle`.
    SurfaceHandle,
    /// `DrawList` (spec 14).
    DrawList,
}

/// Value type of a property (spec 04.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueType {
    /// `f32`.
    F32,
    /// `i32`.
    I32,
    /// `u32`.
    U32,
    /// `bool`, 0 or 1.
    Bool,
    /// `enum:X`.
    Enum(EnumIndex),
    /// `flags:X`.
    Flags(EnumIndex),
    /// sRGB color, straight alpha.
    Color,
    /// Value and unit.
    Length,
    /// Two f32.
    Vec2,
    /// Four f32.
    Vec4,
    /// x, y, width, height.
    Rect,
    /// Resource ID.
    Resource,
    /// Node ID.
    Node,
    /// Grid line placement.
    Gridline,
    /// UTF-8 string, set with `SET_DATA`.
    String,
    /// Sub-format in the data area, set with `SET_DATA`.
    Data(DataFormat),
}

impl ValueType {
    /// Whether values of this type are set with `SET_DATA` instead of `SET`.
    pub fn is_data(self) -> bool {
        matches!(self, Self::String | Self::Data(_))
    }
}

/// Default of a property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultValue {
    /// Fixed-size value as the four little-endian words of `v`.
    Fixed([u32; 4]),
    /// The platform supplies the value (spec 04.1).
    System,
    /// Empty string or empty data.
    Empty,
    /// A textual default of a string or data property, e.g. `system-ui`.
    Text(&'static str),
}

/// Catalog entry of a property (spec 07.5).
#[derive(Clone, Copy, Debug)]
pub struct PropertyInfo {
    /// Property ID.
    pub id: u16,
    /// Schema name.
    pub name: &'static str,
    /// Catalog group.
    pub group: &'static str,
    /// Value type.
    pub ty: ValueType,
    /// Default value.
    pub default: DefaultValue,
    /// Node type mask of the nodes it applies to.
    pub nodes: u32,
    /// Whether it can be animated.
    pub anim: bool,
    /// Whether descendants inherit it.
    pub inherit: bool,
}

impl PropertyInfo {
    /// Looks up a property by ID.
    pub fn get(id: u16) -> Option<&'static Self> {
        property_index(id).and_then(|i| PROPERTIES.get(i))
    }

    /// Looks up a property by schema name.
    pub fn by_name(name: &str) -> Option<&'static Self> {
        PROPERTIES.iter().find(|p| p.name == name)
    }

    /// Whether the property may be set on a node of this type (spec 05.4, 07.3).
    pub fn applies_to(&self, node_type: NodeType) -> bool {
        let bit = node_type.bit();
        self.nodes & bit != 0 || (self.inherit && node_group::TEXT_HOST & bit != 0)
    }
}

/// ID of a node as chosen by the app (spec 05.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

impl NodeId {
    /// The implicit app node.
    pub const APP: Self = Self(APP_NODE_ID);

    /// Whether the app may create a node with this ID.
    pub fn is_app_assignable(self) -> bool {
        (APP_ID_MIN..=APP_ID_MAX).contains(&self.0)
    }
}

/// Property ID (spec 07).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PropertyId(pub u16);

/// State mask of a state variant (enum `StateMask`, spec 07.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct StateMask(pub u32);

impl StateMask {
    /// The base value.
    pub const BASE: Self = Self(0);

    /// Number of state bits, used to rank variants.
    pub fn specificity(self) -> u32 {
        self.0.count_ones()
    }

    /// Whether every bit of `self` is set in `state`.
    pub fn matches(self, state: Self) -> bool {
        state.0 & self.0 == self.0
    }
}
