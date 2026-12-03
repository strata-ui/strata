//! Frame stages 8 and 9 (spec 10.2): builds the scene of every window with visible changes
//! and renders it (spec 10.3: no frames without changes).

use super::Kernel;
use crate::layout::{Layout, Rect};
use crate::render::{self, Frame};
use crate::scene;
use crate::schema::enums::platform;
use crate::schema::{NodeId, prop};

/// Largest frame edge in physical pixels; larger windows are drawn cut off (rule N6).
const MAX_EDGE: f32 = 16384.0;

/// The kernel and the layout result as seen by the scene module.
struct Source<'a> {
    kernel: &'a Kernel,
    layout: &'a Layout,
}

impl scene::Source for Source<'_> {
    fn children(&self, id: u32) -> Vec<u32> {
        let k = self.kernel;
        k.nodes.slot(NodeId(id)).map_or_else(Vec::new, |s| {
            k.nodes.children(s).map(|c| k.nodes.id(c).0).collect()
        })
    }

    fn fixed(&self, id: u32, p: u16) -> [u32; 4] {
        let k = self.kernel;
        k.nodes.slot(NodeId(id)).map_or([0; 4], |s| k.words(s, p))
    }

    fn rect(&self, id: u32) -> Option<Rect> {
        self.layout.rect(id)
    }
}

/// Physical pixels for a logical length.
fn physical(logical: f32, scale: f32) -> u16 {
    let v = (logical * scale).round();
    if v.is_finite() {
        // the clamp keeps the value inside u16
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 1..=16384 first"
        )]
        let px = v.clamp(1.0, MAX_EDGE) as u16;
        px
    } else {
        1
    }
}

impl Kernel {
    /// Stages 8 and 9: draws the windows that changed and returns their frames for the
    /// platform to present.
    pub fn render(&mut self) -> Vec<(u32, Frame)> {
        if self.repaint.is_empty() {
            return Vec::new();
        }
        let Some(layout) = self.layout.get_mut().and_then(Option::take) else {
            return Vec::new();
        };
        let exact = self.info.platform == platform::HEADLESS;
        let mut out = Vec::new();
        for id in std::mem::take(&mut self.repaint) {
            if !self.is_shown(id) {
                continue;
            }
            let Some(slot) = self.nodes.slot(NodeId(id)) else {
                continue;
            };
            let (size, scale) = self.window_metrics.get(&id).copied().unwrap_or_else(|| {
                let w = self.words(slot, prop::WINDOW_SIZE);
                ([f32::from_bits(w[0]), f32::from_bits(w[1])], 1.0)
            });
            let scene = scene::build(
                &Source {
                    kernel: self,
                    layout: &layout,
                },
                id,
            );
            // an opaque window starts white until styles give it a background
            // (docs/implementation-status.md); a transparent one shows the desktop
            let clear = if self.words(slot, prop::TRANSPARENT)[0] == 0 {
                [1.0; 4]
            } else {
                [0.0; 4]
            };
            let frame = render::render(
                &scene,
                physical(size[0], scale),
                physical(size[1], scale),
                scale,
                clear,
                exact,
            );
            if exact {
                self.frames.insert(id, frame.clone());
            }
            out.push((id, frame));
        }
        if let Some(slot) = self.layout.get_mut() {
            *slot = Some(layout);
        }
        out
    }

    /// The last frame of a window, kept only by the headless renderer (spec 27.1).
    pub fn frame_of(&self, window: u32) -> Option<&Frame> {
        self.frames.get(&window)
    }
}

#[cfg(test)]
impl Kernel {
    /// Drops the kept frames, so a test sees whether the next frame draws anything.
    pub(crate) fn forget_frames(&mut self) {
        self.frames.clear();
    }
}
