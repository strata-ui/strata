//! The system settings (spec 04.4 `SystemSettings`), which `SYSTEM_SETTINGS` reports on the app
//! node after startup and on every change (spec 08).

use strata_binding::ids::{color_scheme, contrast};

/// Size of the fixed part of `SystemSettings` (spec 04.4).
const SIZE: usize = 100;

/// The system settings the core reports (spec 04.4). [`Application::on_system_settings`]
/// hears every change; [`App::system_settings`] keeps the last.
///
/// [`Application::on_system_settings`]: crate::Application::on_system_settings
/// [`App::system_settings`]: crate::App::system_settings
#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per flag of the spec 04.4 structure"
)]
pub struct SystemSettings {
    /// The color scheme is dark (`ColorScheme` `dark`).
    pub dark: bool,
    /// The accent color, RGBA.
    pub accent: [f32; 4],
    /// The selection color, RGBA.
    pub highlight: [f32; 4],
    /// `Contrast`: a value of [`contrast`](strata_binding::ids::contrast).
    pub contrast: u32,
    /// Motion is to be reduced.
    pub reduce_motion: bool,
    /// Transparency is to be reduced.
    pub reduce_transparency: bool,
    /// Text scale; 1.0 is the default.
    pub text_scale: f32,
    /// Caret blink interval in ms; 0 is a steady caret.
    pub caret_blink_ms: u32,
    /// Double click interval in ms.
    pub double_click_ms: u32,
    /// Double click distance in px.
    pub double_click_distance: f32,
    /// Scroll bars overlay the content.
    pub overlay_scrollbars: bool,
    /// The locale (BCP 47).
    pub locale: String,
    /// The font family of the system's interface.
    pub ui_font_family: String,
    /// The font size of the system's interface in px.
    pub ui_font_size: f32,
}

impl SystemSettings {
    /// Whether the system asks for more contrast (`more` or `system_high_contrast`).
    pub fn more_contrast(&self) -> bool {
        self.contrast != contrast::NORMAL
    }

    /// Reads the structure at the start of `bytes`; its `DataRef`s point into `area`, the
    /// data area of the event buffer (spec 03.1). `None` when it is too short; a `DataRef`
    /// outside the area reads as an empty string.
    pub(crate) fn read(bytes: &[u8], area: &[u8]) -> Option<Self> {
        if bytes.len() < SIZE {
            return None;
        }
        let word = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let float = |at: usize| f32::from_bits(word(at));
        let rgba = |at: usize| [float(at), float(at + 4), float(at + 8), float(at + 12)];
        let text = |at: usize| {
            let (start, len) = (word(at) as usize, word(at + 4) as usize);
            start
                .checked_add(len)
                .and_then(|end| area.get(start..end))
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default()
        };
        Some(Self {
            dark: word(0) == color_scheme::DARK,
            accent: rgba(4),
            highlight: rgba(20),
            contrast: word(36),
            reduce_motion: word(40) != 0,
            reduce_transparency: word(44) != 0,
            text_scale: float(48),
            caret_blink_ms: word(52),
            double_click_ms: word(56),
            double_click_distance: float(60),
            overlay_scrollbars: word(64) != 0,
            locale: text(68),
            ui_font_family: text(76),
            ui_font_size: float(84),
        })
    }

    /// The structure at the start of `bytes` followed by its two strings from `area`, its
    /// `DataRef`s rewritten to point behind the structure: data that [`SystemSettings::read`]
    /// reads on its own (`read(&data, &data)`) after the event buffer is gone. `None` when
    /// `bytes` is too short.
    pub(crate) fn inline(bytes: &[u8], area: &[u8]) -> Option<Vec<u8>> {
        let mut out = bytes.get(..SIZE)?.to_vec();
        for at in [68, 76] {
            let word = |i: usize| u32::from_le_bytes([out[i], out[i + 1], out[i + 2], out[i + 3]]);
            let (start, len) = (word(at) as usize, word(at + 4) as usize);
            let text = start
                .checked_add(len)
                .and_then(|end| area.get(start..end))
                .unwrap_or_default();
            let (Ok(offset), Ok(len)) = (u32::try_from(out.len()), u32::try_from(text.len()))
            else {
                return None;
            };
            out.extend_from_slice(text);
            out[at..at + 4].copy_from_slice(&offset.to_le_bytes());
            out[at + 4..at + 8].copy_from_slice(&len.to_le_bytes());
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::{SIZE, SystemSettings};

    #[test]
    fn the_structure_and_its_strings_are_read() {
        let mut area = vec![0u8; 8];
        let start = area.len();
        let mut s = Vec::new();
        let words: [u32; 17] = [
            1,
            0,
            0,
            0,
            1.0f32.to_bits(),
            0,
            0,
            0,
            0,
            1,
            1,
            0,
            1.25f32.to_bits(),
            0,
            400,
            3.0f32.to_bits(),
            1,
        ];
        for w in words {
            s.extend(w.to_le_bytes());
        }
        // locale and font family follow the structure in the area
        let at = u32::try_from(start + SIZE).unwrap_or(0);
        for (offset, len) in [(at, 5u32), (at + 5, 5)] {
            s.extend(offset.to_le_bytes());
            s.extend(len.to_le_bytes());
        }
        s.extend(13.0f32.to_bits().to_le_bytes());
        s.extend([0; 12]);
        area.extend(&s);
        area.extend(b"de-DEInter");
        let read = SystemSettings::read(&s, &area).unwrap_or_else(|| unreachable!());
        assert!(read.dark);
        assert_eq!(read.accent.map(f32::to_bits), [0, 0, 0, 1.0f32.to_bits()]);
        assert!(read.more_contrast());
        assert!(read.reduce_motion);
        assert!(!read.reduce_transparency);
        assert!((read.text_scale - 1.25).abs() < f32::EPSILON);
        assert_eq!(read.double_click_ms, 400);
        assert!(read.overlay_scrollbars);
        assert_eq!(read.locale, "de-DE");
        assert_eq!(read.ui_font_family, "Inter");
        assert!((read.ui_font_size - 13.0).abs() < f32::EPSILON);
        assert!(SystemSettings::read(&s[..SIZE - 1], &area).is_none());
        // inlined, the data reads on its own
        let data = SystemSettings::inline(&s, &area).unwrap_or_default();
        assert_eq!(SystemSettings::read(&data, &data), Some(read));
        assert!(SystemSettings::inline(&s[..SIZE - 1], &area).is_none());
        // a DataRef outside the area is an empty string
        assert_eq!(
            SystemSettings::read(&s, &area[..SIZE]).map(|r| r.locale),
            Some(String::new())
        );
    }
}
