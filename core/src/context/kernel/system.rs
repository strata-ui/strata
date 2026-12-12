//! System settings in the kernel (spec 17.1): what the platform reported, `SYSTEM_SETTINGS`
//! on every change, and what the kernel applies itself with `follow_system_settings`: text
//! scaling here, reduced motion in `animation` and `scroll`. The theme mode and the accent
//! follow the settings in `theme` (spec 22.2 step 3, 22.3).

use super::Kernel;
use crate::context::events::Event;
use crate::context::platform_info;
use crate::nodes::Slot;
use crate::platform::settings::SystemSettings;
use crate::schema::{NodeId, event_type, prop};

impl Kernel {
    /// The settings at startup, before `SYSTEM_SETTINGS` goes out (no event of its own).
    pub fn set_system_settings(&mut self, settings: SystemSettings) {
        self.system = settings;
    }

    /// The platform reported the settings: a change goes to the app as `SYSTEM_SETTINGS`
    /// with all values (spec 08), and everything that depends on them is updated.
    pub(super) fn system_settings_reported(&mut self, settings: SystemSettings) {
        if settings == self.system {
            return;
        }
        let scale_before = self.text_scale();
        let blink_before = self.system.caret_blink_ms;
        self.system = settings;
        let mut e = Event::new(event_type::SYSTEM_SETTINGS);
        e.data = Some(platform_info::system_settings(&self.system));
        self.events.push(e);
        if self.text_scale().to_bits() != scale_before.to_bits() {
            // spec 17.1: every `font_size` is scaled, so every text is shaped again
            self.layout_restyle_all();
        }
        if self.system.caret_blink_ms != blink_before {
            self.caret_restart();
        }
        // the selection color and the theme (mode, accent) show in every window
        let windows: Vec<u32> = self.windows.keys().copied().collect();
        for w in windows {
            self.layout_repaint(w);
        }
    }

    /// `follow_system_settings` on the app node (spec 07, 17.1).
    pub(super) fn follows_system_settings(&self) -> bool {
        self.nodes
            .slot(NodeId::APP)
            .is_some_and(|s| self.words(s, prop::FOLLOW_SYSTEM_SETTINGS)[0] != 0)
    }

    /// The factor every `font_size` is scaled by (spec 17.1): the system's text scale with
    /// `follow_system_settings`, else 1.
    pub(super) fn text_scale(&self) -> f32 {
        if self.follows_system_settings() {
            self.system.clamped_text_scale()
        } else {
            1.0
        }
    }

    /// Reduced motion as the kernel applies it (spec 15.6, 17.1): the system's setting with
    /// `follow_system_settings`, else off.
    pub(super) fn reduce_motion(&self) -> bool {
        self.system.reduce_motion && self.follows_system_settings()
    }

    /// A property's effective words as text and layout use them: `font_size` with the
    /// system's text scale applied (spec 17.1), every other property as stored.
    pub(super) fn scaled_words(&self, slot: Slot, p: u16) -> [u32; 4] {
        let mut w = self.words(slot, p);
        if p == prop::FONT_SIZE {
            let scale = self.text_scale();
            if scale.to_bits() != 1.0f32.to_bits() {
                w[0] = (f32::from_bits(w[0]) * scale).to_bits();
            }
        }
        w
    }

    /// The double click limits of the system (spec 13.2, 17.1): time in ms and distance in
    /// logical px.
    pub(super) fn double_click(&self) -> (f64, f32) {
        let distance = self.system.double_click_distance;
        (
            f64::from(self.system.double_click_ms),
            if distance.is_finite() {
                distance.max(0.0)
            } else {
                0.0
            },
        )
    }

    /// The caret blink interval in ms; 0 = steady.
    pub(super) fn caret_blink_ms(&self) -> f64 {
        f64::from(self.system.caret_blink_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Batch;
    use crate::platform::PlatformEvent;
    use crate::schema::enums::{self, color_scheme, contrast, node_type as nt};
    use crate::schema::opcode;
    use crate::testing::{Buf, Ev, decode};

    fn kernel() -> Kernel {
        Kernel::new(
            crate::platform::headless().info(),
            enums::renderer::SOFTWARE,
        )
    }

    /// The events since the last call, with the data area of each.
    fn events(k: &mut Kernel) -> Vec<(Ev, Vec<u8>)> {
        let mut out = vec![0u8; 1 << 16];
        let Some(written) = k.write_events(&mut out) else {
            return Vec::new();
        };
        let buf = &out[..written.bytes];
        let base = u32::from_le_bytes(buf[12..16].try_into().unwrap()) as usize;
        decode(buf)
            .1
            .into_iter()
            .map(|e| {
                let at = base + e.v[2] as usize;
                let data = buf.get(at..at + e.v[3] as usize).unwrap_or_default();
                let data = data.to_vec();
                (e, data)
            })
            .collect()
    }

    fn apply(k: &mut Kernel, b: &Buf) -> Vec<(Ev, Vec<u8>)> {
        k.apply(&Batch::new(&b.bytes()).unwrap());
        events(k)
    }

    fn report(k: &mut Kernel, change: impl FnOnce(&mut SystemSettings)) {
        let mut s = k.system.clone();
        change(&mut s);
        k.platform_event(PlatformEvent::SystemSettings(Box::new(s)));
    }

    fn word(data: &[u8], index: usize) -> u32 {
        u32::from_le_bytes(data[index * 4..index * 4 + 4].try_into().unwrap())
    }

    #[test]
    fn a_change_is_reported_once_with_all_values() {
        let mut k = kernel();
        // the same values again are no change
        report(&mut k, |_| {});
        assert!(events(&mut k).is_empty());
        report(&mut k, |s| {
            s.color_scheme = color_scheme::DARK;
            s.text_scale = 1.25;
        });
        let got = events(&mut k);
        assert_eq!(got.len(), 1);
        let (e, data) = &got[0];
        assert_eq!(e.ty, event_type::SYSTEM_SETTINGS);
        assert_eq!(word(data, 0), color_scheme::DARK);
        assert_eq!(word(data, 12), 1.25f32.to_bits());
        // the query answers with the values now in force
        let mut b = Buf::new(1);
        b.rec(
            opcode::QUERY,
            0,
            0,
            enums::query_kind::SYSTEM_SETTINGS,
            7,
            [0; 4],
        );
        let answer = apply(&mut k, &b);
        let (_, data) = answer
            .iter()
            .find(|(e, _)| e.ty == event_type::QUERY_RESULT)
            .unwrap();
        assert_eq!(word(data, 0), color_scheme::DARK);
    }

    #[test]
    fn auto_mode_follows_color_scheme_and_contrast() {
        let mut k = kernel();
        assert_eq!(k.mode_of(None), "light");
        assert!(!k.theme_changed());
        report(&mut k, |s| s.color_scheme = color_scheme::DARK);
        assert!(k.theme_changed());
        assert_eq!(k.mode_of(None), "dark");
        report(&mut k, |s| s.contrast = contrast::SYSTEM_HIGH_CONTRAST);
        assert_eq!(k.mode_of(None), "high_contrast_dark");
        report(&mut k, |s| s.color_scheme = color_scheme::LIGHT);
        assert_eq!(k.mode_of(None), "high_contrast_light");
        // a mode the app chose stays
        let mut b = Buf::new(1);
        b.set_text(NodeId::APP.0, prop::APP_STYLE_MODE, "dark");
        apply(&mut k, &b);
        assert_eq!(k.mode_of(None), "dark");
    }

    #[test]
    fn text_scale_applies_to_font_size_with_follow_system_settings() {
        let mut k = kernel();
        let mut b = Buf::new(1);
        b.create(1, nt::TEXT).set_f32(1, prop::FONT_SIZE, 20.0);
        apply(&mut k, &b);
        let slot = k.nodes.slot(NodeId(1)).unwrap();
        assert_eq!(k.text_style(slot).size.to_bits(), 20.0f32.to_bits());
        report(&mut k, |s| s.text_scale = 1.25);
        assert_eq!(k.text_style(slot).size.to_bits(), 25.0f32.to_bits());
        assert!(k.layout_pending());
        // the property itself keeps the app's value
        assert_eq!(k.words(slot, prop::FONT_SIZE)[0], 20.0f32.to_bits());
        let mut b = Buf::new(2);
        b.set(NodeId::APP.0, prop::FOLLOW_SYSTEM_SETTINGS, 0, [0; 4]);
        apply(&mut k, &b);
        assert_eq!(k.text_style(slot).size.to_bits(), 20.0f32.to_bits());
        // a scale out of range is clamped
        let mut b = Buf::new(3);
        b.set(NodeId::APP.0, prop::FOLLOW_SYSTEM_SETTINGS, 0, [1, 0, 0, 0]);
        apply(&mut k, &b);
        report(&mut k, |s| s.text_scale = f32::INFINITY);
        assert_eq!(k.text_style(slot).size.to_bits(), 20.0f32.to_bits());
        report(&mut k, |s| s.text_scale = 100.0);
        assert_eq!(k.text_style(slot).size.to_bits(), 80.0f32.to_bits());
    }

    /// An endless, alternating `ANIMATE` of `opacity` on `node` (spec 15.4).
    fn endless_fade(batch: u32, node: u32) -> Buf {
        let mut b = Buf::new(batch);
        let mut spec = Vec::new();
        let target = [0.5f32.to_bits(), 0, 0, 0];
        // duration, delay, easing, flags
        let timing = [1000.0f32.to_bits(), 0, 0, enums::animation_flags::ALTERNATE];
        for w in target.into_iter().chain(timing) {
            spec.extend(u32::to_le_bytes(w));
        }
        for w in [0, 0, 0, 0, f32::INFINITY.to_bits(), 0] {
            spec.extend(u32::to_le_bytes(w));
        }
        let [o, l] = b.data(&spec);
        b.rec(opcode::ANIMATE, prop::OPACITY, node, 0, 0, [o, l, 0, 0]);
        b
    }

    #[test]
    fn reduced_motion_from_the_platform_stops_endless_animations() {
        let mut k = kernel();
        let mut b = Buf::new(1);
        b.create(1, nt::BOX).create(2, nt::BOX);
        apply(&mut k, &b);
        report(&mut k, |s| s.reduce_motion = true);
        events(&mut k);
        // spec 15.6: an endless animation does not start and ends as cancelled
        let got = apply(&mut k, &endless_fade(2, 1));
        let ends: Vec<&Ev> = got
            .iter()
            .map(|(e, _)| e)
            .filter(|e| e.ty == event_type::ANIMATION_END)
            .collect();
        assert_eq!(ends.len(), 1, "{got:?}");
        assert_eq!(ends[0].node, 1);
        assert_eq!(ends[0].a, u32::from(prop::OPACITY));
        assert_eq!(ends[0].b, 1, "cancelled");
        assert!(!k.animating());
        // without `follow_system_settings` the system's setting does not apply (spec 17.1)
        let mut b = Buf::new(3);
        b.set(NodeId::APP.0, prop::FOLLOW_SYSTEM_SETTINGS, 0, [0; 4]);
        apply(&mut k, &b);
        let got = apply(&mut k, &endless_fade(4, 2));
        assert!(
            got.iter()
                .all(|(e, _)| e.ty != event_type::ANIMATION_END && e.ty != event_type::DIAGNOSTIC),
            "{got:?}"
        );
        assert!(k.animating());
    }

    /// Page Down on a scroll area 50 px high with 500 px of content, under the pointer.
    fn page_down(k: &mut Kernel, batch: u32) -> [f32; 2] {
        use crate::context::kernel::focus::key;
        use crate::schema::enums::{host_pointer_kind, mouse_button, pointer_type};
        let mut b = Buf::new(batch);
        b.create(1, nt::WINDOW)
            .create(2, nt::SCROLL)
            .create(3, nt::BOX);
        b.rec(opcode::APPEND, 0, 1, 2, 0, [0; 4]);
        b.rec(opcode::APPEND, 0, 2, 3, 0, [0; 4]);
        b.set_f32(2, prop::WIDTH, 80.0)
            .set_f32(2, prop::HEIGHT, 50.0)
            .set_f32(3, prop::HEIGHT, 500.0);
        let got = apply(k, &b);
        assert!(
            got.iter().all(|(e, _)| e.ty != event_type::DIAGNOSTIC),
            "{got:?}"
        );
        k.layout();
        let mut b = Buf::new(batch + 1);
        let at = [20f32.to_bits(), 20f32.to_bits(), 0, 0];
        let mouse = (pointer_type::MOUSE << 8) | mouse_button::NONE;
        b.rec(
            opcode::HOST_POINTER,
            0,
            1,
            host_pointer_kind::MOVE,
            mouse,
            at,
        );
        b.rec(opcode::HOST_KEY, 0, 1, key::PAGE_DOWN, 1 << 31, [0; 4]);
        let got = apply(k, &b);
        assert!(
            got.iter().all(|(e, _)| e.ty != event_type::DIAGNOSTIC),
            "{got:?}"
        );
        k.scroll_now(2).expect("a scroll node with a layout").0
    }

    #[test]
    fn reduced_motion_makes_kernel_scrolling_instant_only_when_followed() {
        // spec 15.6, 17.1: with `follow_system_settings`, the scroll jumps at once
        let mut k = kernel();
        report(&mut k, |s| s.reduce_motion = true);
        let pos = page_down(&mut k, 1);
        assert!(pos[1] > 0.0, "{pos:?}");
        // without it the scroll stays smooth: nothing moved yet
        let mut k = kernel();
        report(&mut k, |s| s.reduce_motion = true);
        let mut b = Buf::new(1);
        b.set(NodeId::APP.0, prop::FOLLOW_SYSTEM_SETTINGS, 0, [0; 4]);
        apply(&mut k, &b);
        let pos = page_down(&mut k, 2);
        assert!(pos[1].abs() < f32::EPSILON, "{pos:?}");
        assert!(k.animating());
    }

    #[test]
    fn caret_and_double_click_follow_the_system() {
        let mut k = kernel();
        assert_eq!(k.double_click(), (500.0, 4.0));
        report(&mut k, |s| {
            s.double_click_ms = 300;
            s.double_click_distance = f32::NAN;
            s.caret_blink_ms = 0;
        });
        assert_eq!(k.double_click(), (300.0, 0.0));
        assert!(k.caret_blink_ms() <= 0.0);
    }
}
