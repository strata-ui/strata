//! Styles and theme modes in the kernel (spec 22.1, 22.2): the active style and the mode of
//! each window, for the token references of template instances.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::Kernel;
use crate::resource::Loaded;
use crate::resource::style::{self, Style};
use crate::schema::{NodeId, prop};

/// The bundled style and what the instances were last resolved with.
#[derive(Debug)]
pub(super) struct Theme {
    /// "Strata Standard", the style without `app_style` (spec 22.1).
    bundled: Arc<Style>,
    /// A hash of the active style and the modes; a change resolves the tokens again.
    signature: Option<u64>,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            bundled: Arc::new(style::standard()),
            signature: None,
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

    /// The active style: `app_style` once loaded, else the bundled standard style.
    pub(super) fn active_style(&self) -> Arc<Style> {
        self.loaded_style(self.style_resource())
            .unwrap_or_else(|| Arc::clone(&self.theme.bundled))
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
            // the system settings report light and normal contrast until the platform's are
            // read (docs/implementation-status.md)
            style.system_mode(false, false)
        } else {
            style.resolve_mode(&wanted)
        }
    }

    /// Whether the style or a mode changed since the instances were last resolved.
    pub(super) fn theme_changed(&mut self) -> bool {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // by identity: the same resource ID with new contents counts as a new style
        (Arc::as_ptr(&self.active_style()) as usize).hash(&mut h);
        if let Some(s) = self.nodes.slot(NodeId::APP) {
            self.text(s, prop::APP_STYLE_MODE).hash(&mut h);
        }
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
