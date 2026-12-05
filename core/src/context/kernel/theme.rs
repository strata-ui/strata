//! Styles and theme modes in the kernel (spec 22.1, 22.2): the active style and the mode of
//! each window, for the token references of template instances.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::Kernel;
use crate::resource::Loaded;
use crate::resource::style::{self, Style};
use crate::schema::enums::{color_scheme, contrast};
use crate::schema::{NodeId, prop};

/// The style with its accent tokens derived from the system accent (spec 22.3): the style it
/// was made from, the accent's bits and the result.
type Accented = (Arc<Style>, [u32; 4], Arc<Style>);

/// The bundled style and what the instances were last resolved with.
#[derive(Debug)]
pub(super) struct Theme {
    /// "Strata Standard", the style without `app_style` (spec 22.1).
    bundled: Arc<Style>,
    /// A hash of the active style and the modes; a change resolves the tokens again.
    signature: Option<u64>,
    /// The active style with the system's accent, when it differs from the one styles are
    /// loaded with.
    accented: Option<Accented>,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            bundled: Arc::new(style::standard()),
            signature: None,
            accented: None,
        }
    }
}

impl Kernel {
    /// The style resource `app_style` names when it is a loaded style, else 0.
    fn style_resource(&self) -> u32 {
        let id = self
            .nodes
            .slot(NodeId::APP)
            .map_or(0, |s| self.words(s, prop::APP_STYLE)[0]);
        if self.loaded_style(id).is_some() {
            id
        } else {
            0
        }
    }

    /// The active style: `app_style` once loaded, else the bundled standard style; with the
    /// system's accent where the style asks for it (spec 22.3).
    pub(super) fn active_style(&self) -> Arc<Style> {
        let base = self.base_style();
        match &self.theme.accented {
            Some((from, accent, style))
                if Arc::ptr_eq(from, &base) && *accent == self.system.accent.map(f32::to_bits) =>
            {
                Arc::clone(style)
            }
            _ => base,
        }
    }

    /// `app_style` once loaded, else the bundled standard style, as loaded.
    fn base_style(&self) -> Arc<Style> {
        self.loaded_style(self.style_resource())
            .unwrap_or_else(|| Arc::clone(&self.theme.bundled))
    }

    /// Derives the accent tokens again when the style or the system accent changed: styles
    /// are loaded with the default accent (spec 22.3).
    fn refresh_accent(&mut self) {
        let base = self.base_style();
        let accent = self.system.accent.map(f32::to_bits);
        if base.accent_from_system != Some(true) || accent == style::SYSTEM_ACCENT.map(f32::to_bits)
        {
            self.theme.accented = None;
            return;
        }
        let fresh = self
            .theme
            .accented
            .as_ref()
            .is_some_and(|(from, a, _)| Arc::ptr_eq(from, &base) && *a == accent);
        if !fresh {
            let derived = Style::clone(&base).with_system_accent(self.system.accent);
            self.theme.accented = Some((base, accent, Arc::new(derived)));
        }
    }

    fn loaded_style(&self, id: u32) -> Option<Arc<Style>> {
        match self.resource_loaded(id)? {
            Loaded::Style(s) => Some(Arc::clone(s)),
            _ => None,
        }
    }

    /// The mode a window's instances use (spec 22.2): the window's `style_mode`, else the
    /// app's `app_style_mode`, with `auto` following the system's color scheme and contrast.
    pub(super) fn mode_of(&self, window: Option<u32>) -> String {
        let style = self.active_style();
        let own = window
            .and_then(|w| self.nodes.slot(NodeId(w)))
            .map(|s| self.text(s, prop::STYLE_MODE))
            .filter(|m| !m.is_empty());
        let wanted = own.unwrap_or_else(|| {
            self.nodes
                .slot(NodeId::APP)
                .map_or_else(String::new, |s| self.text(s, prop::APP_STYLE_MODE))
        });
        if wanted.is_empty() || wanted == "auto" {
            style.system_mode(
                self.system.color_scheme == color_scheme::DARK,
                self.system.contrast != contrast::NORMAL,
            )
        } else {
            style.resolve_mode(&wanted)
        }
    }

    /// Whether the style or a mode changed since the instances were last resolved.
    pub(super) fn theme_changed(&mut self) -> bool {
        self.refresh_accent();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // by identity: the same resource ID with new contents counts as a new style
        (Arc::as_ptr(&self.active_style()) as usize).hash(&mut h);
        if let Some(s) = self.nodes.slot(NodeId::APP) {
            self.text(s, prop::APP_STYLE_MODE).hash(&mut h);
        }
        // spec 22.2 step 3: `auto` follows the system's color scheme and contrast
        (self.system.color_scheme, self.system.contrast).hash(&mut h);
        for &w in self.windows.keys() {
            w.hash(&mut h);
            if let Some(s) = self.nodes.slot(NodeId(w)) {
                self.text(s, prop::STYLE_MODE).hash(&mut h);
            }
        }
        let now = h.finish();
        let changed = self.theme.signature.is_some_and(|old| old != now);
        self.theme.signature = Some(now);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::PlatformEvent;
    use crate::schema::enums;

    #[test]
    fn the_accent_follows_the_system_where_the_style_asks_for_it() {
        let mut k = Kernel::new(
            crate::platform::headless().info(),
            enums::renderer::SOFTWARE,
        );
        // Fluent 2 sets `accent-from-system #true`
        k.theme.bundled = Arc::new(style::official("fluent-2").unwrap());
        assert!(!k.theme_changed());
        let before = k.active_style().color("accent/default", "light");
        let mut s = k.system.clone();
        s.accent = [0.8, 0.1, 0.1, 1.0];
        k.platform_event(PlatformEvent::SystemSettings(Box::new(s)));
        assert!(k.theme_changed());
        let after = k.active_style().color("accent/default", "light");
        assert_ne!(before, after);
        // a style without it keeps its own accent
        k.theme.bundled = Arc::new(style::standard());
        let _ = k.theme_changed();
        assert_eq!(
            k.active_style().color("accent/default", "light"),
            style::standard().color("accent/default", "light")
        );
    }
}
