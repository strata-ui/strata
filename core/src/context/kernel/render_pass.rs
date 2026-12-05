//! Frame stages 8 and 9 (spec 10.2): builds the scene of every window with visible changes
//! and renders it (spec 10.3: no frames without changes).

use super::Kernel;
use crate::layout::{Layout, Rect};
use crate::render::{self, Frame, ImageCache, Target};
use crate::resource::Image;
use crate::scene;
use crate::schema::NodeType;
use crate::schema::enums::platform;
use crate::schema::{NodeId, prop};
use crate::text::GlyphRun;

/// Largest frame edge in physical pixels; larger windows are drawn cut off (rule N6). 8192²
/// RGBA is 256 MiB, the most one frame may take.
const MAX_EDGE: f32 = 8192.0;

/// A window to draw: its scene and how. Built under the kernel lock, drawn outside it, so
/// that submits from other threads do not wait for the rasterizer.
#[derive(Debug)]
pub struct Drawing {
    /// The window node.
    pub window: u32,
    scene: scene::Scene,
    width: u16,
    height: u16,
    scale: f32,
    clear: [f32; 4],
    exact: bool,
}

impl Drawing {
    /// Rasterizes the scene (stage 9).
    pub fn draw(&self, images: &mut ImageCache) -> Frame {
        render::render(
            &self.scene,
            Target {
                width: self.width,
                height: self.height,
                scale: self.scale,
                clear: self.clear,
                exact: self.exact,
            },
            images,
        )
    }
}

/// The kernel and the layout result as seen by the scene module.
struct Source<'a> {
    kernel: &'a Kernel,
    layout: &'a Layout,
    /// What the debug aids outline (`DEBUG_SET` bits 0 and 4).
    debug: super::debug_pass::Outlines,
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

    fn scroll(&self, id: u32) -> Option<([f32; 2], [f32; 2])> {
        self.layout.scroll(id)
    }

    fn content(&self, id: u32) -> Option<Rect> {
        self.layout.content(id)
    }

    fn glyphs(&self, id: u32, width: f32) -> Vec<GlyphRun> {
        self.kernel.glyphs_of(id, width)
    }

    fn may_transform(&self, id: u32) -> bool {
        self.kernel.may_transform(id)
    }

    fn stretch(&self, id: u32) -> [f32; 2] {
        self.kernel.stretch_of(id)
    }

    fn debug_outlines(&self, id: u32, depth: usize) -> Vec<(scene::Color, f32)> {
        self.debug.of(id, depth)
    }

    fn input(&self, id: u32, width: f32) -> Option<scene::InputDraw> {
        self.kernel.input_view(id, width)
    }

    fn bytes(&self, id: u32, p: u16) -> Vec<u8> {
        let k = self.kernel;
        let (Some(slot), Some(info)) = (
            k.nodes.slot(NodeId(id)),
            crate::schema::PropertyInfo::get(p),
        ) else {
            return Vec::new();
        };
        match k.effective(slot, info) {
            crate::style::Resolved::Set(crate::style::Value::Data(d)) => d.to_vec(),
            _ => Vec::new(),
        }
    }

    fn path(&self, id: u32) -> Option<(std::sync::Arc<str>, Vec<u8>)> {
        let k = self.kernel;
        let slot = k.nodes.slot(NodeId(id))?;
        if k.nodes.node_type(slot) != Some(NodeType::Path) {
            return None;
        }
        let data = k.text(slot, prop::PATH_DATA);
        if data.is_empty() {
            return None;
        }
        let dash = match k.effective(slot, crate::schema::PropertyInfo::get(prop::STROKE_DASH)?) {
            crate::style::Resolved::Set(crate::style::Value::Data(d)) => d.to_vec(),
            _ => Vec::new(),
        };
        Some((std::sync::Arc::from(data), dash))
    }

    fn resource_image(&self, id: u32) -> Option<Image> {
        self.kernel.resource_image(id).cloned()
    }

    fn is_canvas(&self, id: u32) -> bool {
        let k = self.kernel;
        k.nodes
            .slot(NodeId(id))
            .is_some_and(|s| k.nodes.node_type(s) == Some(NodeType::Canvas))
    }

    fn text_line(&self, id: u32, line: &scene::TextLine<'_>) -> Vec<GlyphRun> {
        self.kernel.canvas_text(id, line)
    }

    fn image(&self, id: u32) -> Option<Image> {
        let k = self.kernel;
        let slot = k.nodes.slot(NodeId(id))?;
        (k.nodes.node_type(slot) == Some(NodeType::Image))
            .then(|| k.image_of(slot).cloned())
            .flatten()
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
            reason = "clamped to 1..=8192 first"
        )]
        let px = v.clamp(1.0, MAX_EDGE) as u16;
        px
    } else {
        1
    }
}

impl Kernel {
    /// Stage 8: the scenes of the windows with visible changes (spec 10.3).
    pub fn scenes(&mut self) -> Vec<Drawing> {
        if self.repaint.is_empty() {
            return Vec::new();
        }
        let Some(layout) = self.layout.get_mut().and_then(Option::take) else {
            return Vec::new();
        };
        let exact = self.info.platform == platform::HEADLESS;
        // the performance overlay shows every frame's times
        self.debug_keep_drawing();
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
            let debug = self.debug_outlines_of(id);
            let mut scene = scene::build(
                &Source {
                    kernel: self,
                    layout: &layout,
                    debug: debug.clone(),
                },
                id,
            );
            // the window buttons the core draws lie above the content (spec 16.3)
            scene.items.extend(self.chrome_items(id));
            // spec 16.5: the open overlays above all of it in opening order, a modal one
            // over its scrim
            for o in self.overlays_of(id) {
                scene.items.extend(self.overlay_scrim(o, size));
                let layer = scene::build(
                    &Source {
                        kernel: self,
                        layout: &layout,
                        debug: debug.clone(),
                    },
                    o,
                );
                scene.items.extend(layer.items);
            }
            // spec 13.5: the dragged node follows the pointer, translucent, above it all
            if let Some((source, shift)) = self.drag_preview(id, &layout) {
                let preview = scene::build(
                    &Source {
                        kernel: self,
                        layout: &layout,
                        debug: super::debug_pass::Outlines::default(),
                    },
                    source,
                );
                if !preview.items.is_empty() {
                    let [dx, dy] = shift.map(f64::from);
                    scene
                        .items
                        .push(scene::Item::PushTransform([1.0, 0.0, 0.0, 1.0, dx, dy]));
                    scene.items.push(scene::Item::Push {
                        opacity: super::dnd::PREVIEW_OPACITY,
                        clip: None,
                    });
                    scene.items.extend(preview.items);
                    scene.items.push(scene::Item::Pop);
                    scene.items.push(scene::Item::PopTransform);
                }
            }
            // spec 06 DEBUG_SET: repaint tint and timings on top
            scene.items.extend(self.debug_items(id, &layout));
            // spec 18.4: the semantics tree goes with the frame that shows the change
            self.semantics_for(id, &layout);
            // an opaque window starts white until styles give it a background
            // (docs/implementation-status.md); a transparent one shows the desktop
            let clear = if self.words(slot, prop::TRANSPARENT)[0] == 0 {
                [1.0; 4]
            } else {
                [0.0; 4]
            };
            out.push(Drawing {
                window: id,
                scene,
                width: physical(size[0], scale),
                height: physical(size[1], scale),
                scale,
                clear,
                exact,
            });
        }
        if let Some(slot) = self.layout.get_mut() {
            *slot = Some(layout);
        }
        out
    }

    /// Keeps a drawn frame for tests when the renderer is the exact headless one; returns it
    /// otherwise, for the platform to present.
    pub fn keep_frame(&mut self, drawing: &Drawing, frame: Frame) -> Option<Frame> {
        // a window closed while it was drawn keeps no frame
        if drawing.exact && self.windows.contains_key(&drawing.window) {
            self.frames.insert(drawing.window, frame);
            None
        } else {
            Some(frame)
        }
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
