//! System materials in the kernel (spec 17.2): the backdrop each window shows, the opaque
//! `bg/canvas` fallback where it cannot, and what the platform is told about it.

use super::{D, Kernel, diag};
use crate::nodes::Slot;
use crate::schema::enums::{backdrop, color_scheme};
use crate::schema::{NodeId, prop};

/// A window's material as the platform and the renderer see it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Material {
    /// The material shown (enum `Backdrop`); `none` without one, also where it falls back.
    pub(super) backdrop: u32,
    /// The window's mode is dark, so the material is too (only with a material).
    pub(super) dark: bool,
    /// The color every frame starts with, as bits; `None` without `backdrop`.
    clear: Option<[u32; 4]>,
}

/// Materials that stand in for one the platform does not offer (spec 17.2 table: `glass`
/// on Windows 11 is `acrylic`). A stand-in is a fallback, so it is reported like one.
const SUBSTITUTES: [(u32, u32); 1] = [(backdrop::GLASS, backdrop::ACRYLIC)];

/// Perceived lightness of a gamma-encoded sRGB color (Rec. 709 weights on the encoded
/// components, not relative luminance), enough to tell a light canvas from a dark one.
fn luma(c: [f32; 4]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

impl Kernel {
    /// "Reduce transparency" as the kernel applies it (spec 14, 17.1): the system's setting
    /// with `follow_system_settings`, else off.
    pub(super) fn reduce_transparency(&self) -> bool {
        self.system.reduce_transparency && self.follows_system_settings()
    }

    /// The platform shows this `Backdrop` value as a system material (`CAPABILITIES`).
    fn backdrop_offered(&self, value: u32) -> bool {
        value < u32::BITS && self.info.backdrops & (1 << value) != 0
    }

    /// The material the platform shows for `Backdrop` value `wanted`: itself where it is
    /// offered, else its offered stand-in (`SUBSTITUTES`), else none.
    fn backdrop_shown(&self, wanted: u32) -> Option<u32> {
        if self.backdrop_offered(wanted) {
            return Some(wanted);
        }
        SUBSTITUTES
            .iter()
            .find(|(missing, _)| *missing == wanted)
            .map(|(_, stand_in)| *stand_in)
            .filter(|stand_in| self.backdrop_offered(*stand_in))
    }

    /// The material of a window node (spec 17.2): `backdrop` (or its stand-in) where the
    /// platform offers it and "reduce transparency" does not apply, otherwise an opaque
    /// surface in the style's `bg/canvas` of the window's mode.
    pub(super) fn material(&self, slot: Slot) -> Material {
        let wanted = self.words(slot, prop::BACKDROP)[0];
        if wanted == backdrop::NONE {
            return Material::default();
        }
        let mode = self.mode_of(Some(self.nodes.id(slot).0));
        let canvas = self.active_style().color("bg/canvas", &mode);
        if let Some(shown) = self.backdrop_shown(wanted)
            && !self.reduce_transparency()
        {
            // the material's light or dark look follows the mode's canvas
            let dark = canvas.map_or(self.system.color_scheme == color_scheme::DARK, |c| {
                luma(c) < 0.5
            });
            return Material {
                backdrop: shown,
                dark,
                clear: Some([0; 4]),
            };
        }
        // a style without `bg/canvas` falls back to white, like a window without a style
        let [r, g, b, _] = canvas.unwrap_or([1.0; 4]);
        Material {
            backdrop: backdrop::NONE,
            dark: false,
            clear: Some([r, g, b, 1.0].map(f32::to_bits)),
        }
    }

    /// The color a window's frame starts with: transparent behind a material, the fallback
    /// color where a material cannot show; without `backdrop`, white for an opaque window
    /// until styles give it a background (docs/implementation-status.md), transparent for a
    /// `transparent` one, which shows the desktop.
    pub(super) fn window_clear(&self, slot: Slot) -> [f32; 4] {
        if let Some(c) = self.material(slot).clear {
            c.map(f32::from_bits)
        } else if self.words(slot, prop::TRANSPARENT)[0] == 0 {
            [1.0; 4]
        } else {
            [0.0; 4]
        }
    }

    /// Marks the open windows whose material changed since the platform last heard of it
    /// (a property, a setting, a style or a mode) and draws them again; a material the
    /// platform lacks is reported once per context (spec 17: `UNSUPPORTED_ON_PLATFORM`).
    pub(super) fn sync_materials(&mut self) {
        let open: Vec<u32> = self
            .windows
            .iter()
            .filter(|(_, m)| m.open)
            .map(|(id, _)| *id)
            .collect();
        for id in open {
            let Some(slot) = self.nodes.slot(NodeId(id)) else {
                continue;
            };
            let wanted = self.words(slot, prop::BACKDROP)[0];
            if wanted != backdrop::NONE && !self.backdrop_offered(wanted) && !self.backdrop_reported
            {
                self.backdrop_reported = true;
                let fallback = match self.backdrop_shown(wanted) {
                    Some(stand_in) => format!("the window shows backdrop value {stand_in}"),
                    None => "the window uses the opaque bg/canvas fallback".to_owned(),
                };
                // the diagnostic belongs to no command, so it names neither batch nor command
                self.push_load_diag(&diag(
                    D::UnsupportedOnPlatform,
                    id,
                    format!(
                        "node {id}: backdrop: this platform shows no system material of this \
                         kind; {fallback} (spec 17.2)"
                    ),
                ));
            }
            let now = self.material(slot);
            let Some(model) = self.windows.get_mut(&id) else {
                continue;
            };
            if model.material == now {
                continue;
            }
            if (model.material.backdrop, model.material.dark) != (now.backdrop, now.dark) {
                model.changed |= crate::platform::field::BACKDROP;
            }
            model.material = now;
            self.repaint.insert(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Batch;
    use crate::platform::{PlatformEvent, PlatformInfo, WindowOp, field};
    use crate::schema::enums::{self, node_type as nt, platform, window_action};
    use crate::schema::{DiagnosticCode, event_type, opcode};
    use crate::testing::{Buf, decode};

    /// Every `Backdrop` value.
    const ALL_BACKDROPS: u32 = (1 << 6) - 1;
    /// The `Backdrop` values Windows 11 build 22621 and later offer: all but `glass`.
    const WINDOWS_11: u32 = ALL_BACKDROPS & !(1 << backdrop::GLASS);

    fn kernel(platform: u32, backdrops: u32) -> Kernel {
        Kernel::new(
            PlatformInfo {
                platform,
                features: 1,
                monitors: false,
                backdrops,
            },
            enums::renderer::SOFTWARE,
        )
    }

    /// Applies a batch and returns the diagnostic codes it produced.
    fn run(k: &mut Kernel, b: &Buf) -> Vec<u32> {
        k.apply(&Batch::new(&b.bytes()).unwrap());
        let mut out = vec![0u8; 1 << 16];
        let written = k.write_events(&mut out).unwrap();
        decode(&out[..written.bytes])
            .1
            .into_iter()
            .filter(|e| e.ty == event_type::DIAGNOSTIC)
            .map(|e| e.b)
            .collect()
    }

    /// A shown window with `backdrop` set.
    fn window(k: &mut Kernel, id: u32, value: u32) -> Vec<u32> {
        let mut b = Buf::new(id);
        b.create(id, nt::WINDOW)
            .set(id, prop::BACKDROP, 0, [value, 0, 0, 0])
            .rec(opcode::WINDOW_ACTION, 0, id, window_action::SHOW, 0, [0; 4]);
        run(k, &b)
    }

    /// The backdrop and the dark flag of the `Sync` operations of window `id`, with whether
    /// they name the backdrop field.
    fn synced(k: &mut Kernel, id: u32) -> Vec<(u32, bool, bool)> {
        k.take_platform_ops()
            .into_iter()
            .filter_map(|op| match op {
                WindowOp::Sync(w, spec, fields) if w == id => {
                    Some((spec.backdrop, spec.dark, fields & field::BACKDROP != 0))
                }
                _ => None,
            })
            .collect()
    }

    /// The clear color of window `id`, as bits.
    fn clear(k: &Kernel, id: u32) -> [u32; 4] {
        k.window_clear(k.nodes.slot(NodeId(id)).unwrap())
            .map(f32::to_bits)
    }

    /// `bg/canvas` of the bundled style, opaque, as bits.
    fn canvas(mode: &str) -> [u32; 4] {
        let [r, g, b, _] = crate::resource::style::standard()
            .color("bg/canvas", mode)
            .unwrap();
        [r, g, b, 1.0].map(f32::to_bits)
    }

    #[test]
    fn headless_falls_back_to_the_canvas_color_and_reports_it_once() {
        let mut k = kernel(platform::HEADLESS, 1 << backdrop::NONE);
        assert_eq!(
            window(&mut k, 1, backdrop::MICA),
            [DiagnosticCode::UnsupportedOnPlatform as u32]
        );
        assert_eq!(synced(&mut k, 1), [(backdrop::NONE, false, true)]);
        assert_eq!(clear(&k, 1), canvas("light"));
        // once per context, not once per window
        assert!(window(&mut k, 2, backdrop::ACRYLIC).is_empty());
        assert_eq!(clear(&k, 2), canvas("light"));
        // without `backdrop` nothing changes: an opaque window starts white
        assert!(window(&mut k, 3, backdrop::NONE).is_empty());
        assert_eq!(clear(&k, 3), [1.0f32; 4].map(f32::to_bits));
    }

    #[test]
    fn windows_11_shows_the_material_behind_a_transparent_frame() {
        let mut k = kernel(platform::WINDOWS, WINDOWS_11);
        assert!(window(&mut k, 1, backdrop::MICA).is_empty());
        assert_eq!(synced(&mut k, 1), [(backdrop::MICA, false, true)]);
        assert_eq!(clear(&k, 1), [0; 4]);
        // a property change goes to the platform live
        let mut b = Buf::new(2);
        b.set(1, prop::BACKDROP, 0, [backdrop::MICA_ALT, 0, 0, 0]);
        assert!(run(&mut k, &b).is_empty());
        assert_eq!(synced(&mut k, 1), [(backdrop::MICA_ALT, false, true)]);
        // a dark mode makes the material dark
        let mut b = Buf::new(3);
        b.set_text(1, prop::STYLE_MODE, "dark");
        run(&mut k, &b);
        assert_eq!(synced(&mut k, 1), [(backdrop::MICA_ALT, true, true)]);
        // and back to none
        let mut b = Buf::new(4);
        b.set(1, prop::BACKDROP, 0, [backdrop::NONE, 0, 0, 0]);
        run(&mut k, &b);
        assert_eq!(synced(&mut k, 1), [(backdrop::NONE, false, true)]);
        assert_eq!(clear(&k, 1), [1.0f32; 4].map(f32::to_bits));
    }

    #[test]
    fn glass_shows_acrylic_where_only_that_is_offered_and_reports_it() {
        let mut k = kernel(platform::WINDOWS, WINDOWS_11);
        assert_eq!(
            window(&mut k, 1, backdrop::GLASS),
            [DiagnosticCode::UnsupportedOnPlatform as u32]
        );
        assert_eq!(synced(&mut k, 1), [(backdrop::ACRYLIC, false, true)]);
        assert_eq!(clear(&k, 1), [0; 4]);
        // where `glass` is offered it shows itself
        let mut k = kernel(platform::MACOS, ALL_BACKDROPS);
        assert!(window(&mut k, 1, backdrop::GLASS).is_empty());
        assert_eq!(synced(&mut k, 1), [(backdrop::GLASS, false, true)]);
        // without `acrylic` either, the opaque fallback
        let mut k = kernel(platform::WINDOWS, 1 << backdrop::NONE);
        window(&mut k, 1, backdrop::GLASS);
        assert_eq!(synced(&mut k, 1), [(backdrop::NONE, false, true)]);
        assert_eq!(clear(&k, 1), canvas("light"));
    }

    #[test]
    fn windows_10_falls_back_like_any_platform_without_materials() {
        let mut k = kernel(platform::WINDOWS, 1 << backdrop::NONE);
        assert_eq!(
            window(&mut k, 1, backdrop::MICA),
            [DiagnosticCode::UnsupportedOnPlatform as u32]
        );
        assert_eq!(synced(&mut k, 1), [(backdrop::NONE, false, true)]);
        assert_eq!(clear(&k, 1), canvas("light"));
    }

    #[test]
    fn reduce_transparency_falls_back_live_when_followed() {
        let mut k = kernel(platform::WINDOWS, WINDOWS_11);
        assert!(window(&mut k, 1, backdrop::ACRYLIC).is_empty());
        let _ = k.take_platform_ops();
        let mut s = k.system.clone();
        s.reduce_transparency = true;
        k.platform_event(PlatformEvent::SystemSettings(Box::new(s.clone())));
        // a setting of the user, not a gap of the platform: no diagnostic
        assert_eq!(synced(&mut k, 1), [(backdrop::NONE, false, true)]);
        assert_eq!(clear(&k, 1), canvas("light"));
        // in dark mode the fallback is the dark canvas
        s.color_scheme = color_scheme::DARK;
        k.platform_event(PlatformEvent::SystemSettings(Box::new(s.clone())));
        assert!(
            synced(&mut k, 1).is_empty(),
            "the platform shows no material"
        );
        assert_eq!(clear(&k, 1), canvas("dark"));
        // without `follow_system_settings` the material stays (spec 17.1)
        let mut b = Buf::new(2);
        b.set(NodeId::APP.0, prop::FOLLOW_SYSTEM_SETTINGS, 0, [0; 4]);
        run(&mut k, &b);
        assert_eq!(synced(&mut k, 1), [(backdrop::ACRYLIC, true, true)]);
        assert_eq!(clear(&k, 1), [0; 4]);
    }
}
