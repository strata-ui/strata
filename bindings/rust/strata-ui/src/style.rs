//! The official styles and the theme mode (spec 22.2, 22.6; `app_style`, `app_style_mode`).

/// An official style (spec 22.6). The core bundles them; the app activates one through
/// `app_style`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Style {
    /// Strata Standard, the face of Strata (`app_style` 0, the bundled standard style).
    #[default]
    StrataStandard,
    /// Fluent 2, the Windows look.
    Fluent2,
    /// Material 3, the Android and Material look.
    Material3,
    /// Fusion, next to Qt widgets in Fusion style.
    Fusion,
    /// The meta style System: Fluent 2 on Windows, Material 3 on Android, Strata Standard
    /// elsewhere; accent and mode follow the system.
    System,
}

impl Style {
    /// Every style, for a style picker.
    pub const ALL: [Self; 5] = [
        Self::StrataStandard,
        Self::Fluent2,
        Self::Material3,
        Self::Fusion,
        Self::System,
    ];

    /// The display name.
    pub fn name(self) -> &'static str {
        match self {
            Self::StrataStandard => "Strata Standard",
            Self::Fluent2 => "Fluent 2",
            Self::Material3 => "Material 3",
            Self::Fusion => "Fusion",
            Self::System => "System",
        }
    }

    /// The `style.kdl` registered as the style resource; `None` for Strata Standard, which
    /// is `app_style` 0.
    pub(crate) fn source(self) -> Option<&'static [u8]> {
        match self {
            Self::StrataStandard => None,
            Self::Fluent2 => Some(include_bytes!("../../../../styles/fluent-2/style.kdl")),
            Self::Material3 => Some(include_bytes!("../../../../styles/material-3/style.kdl")),
            Self::Fusion => Some(include_bytes!("../../../../styles/fusion/style.kdl")),
            Self::System => Some(include_bytes!("../../../../styles/system/style.kdl")),
        }
    }
}

/// The theme mode (`app_style_mode`, spec 22.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    /// Follows the system's color scheme and contrast.
    #[default]
    Auto,
    /// Light.
    Light,
    /// Dark.
    Dark,
    /// High contrast on a light background.
    HighContrastLight,
    /// High contrast on a dark background.
    HighContrastDark,
    /// A mode of its own the active style defines.
    Custom(String),
}

impl ThemeMode {
    /// The value of `app_style_mode`.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Auto => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::HighContrastLight => "high_contrast_light",
            Self::HighContrastDark => "high_contrast_dark",
            Self::Custom(name) => name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Style, ThemeMode};

    #[test]
    fn every_style_but_the_standard_one_is_a_resource() {
        for style in Style::ALL {
            assert_eq!(
                style.source().is_none(),
                style == Style::StrataStandard,
                "{}",
                style.name()
            );
        }
        assert_eq!(ThemeMode::HighContrastDark.as_str(), "high_contrast_dark");
        assert_eq!(ThemeMode::default().as_str(), "auto");
    }
}
