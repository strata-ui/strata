//! Resources (spec 05.6, 06.4): decoding the data of `RESOURCE_CREATE` and applying
//! `RESOURCE_WRITE`. Pure functions; loading files and running them on background threads is
//! the context's job.
//!
//! Decoders are memory-safe libraries with size limits (spec 26.2, rule N6).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::schema::enums::{easing, pixel_format, resource_kind};

/// Largest image edge (spec 05.7); larger images are scaled down while decoding.
pub const MAX_IMAGE_EDGE: u32 = 16384;

/// Largest encoded resource the core accepts, the size of a command buffer (spec 05.7).
pub const MAX_ENCODED: usize = 256 << 20;

/// Decoded bytes at most, before the conversion to RGBA8: a 16384 x 16384 image with 16-bit
/// RGBA fits. Larger images fail with `LIMIT_EXCEEDED` instead of being scaled (rule N6).
const MAX_DECODED: u64 = 2 << 30;

static NEXT_IMAGE: AtomicU64 = AtomicU64::new(1);

/// Decoded image pixels: RGBA8, sRGB, premultiplied alpha (spec 14.4), rows top to bottom.
#[derive(Clone, Debug)]
pub struct Image {
    /// Unique per decoded or written image; caches key on it.
    pub id: u64,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes; shared until a write changes them.
    pub pixels: Arc<Vec<u8>>,
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Image {
    fn new(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        Self {
            id: NEXT_IMAGE.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            pixels: Arc::new(pixels),
        }
    }
}

/// Largest edge of a `cursor_image` in pixels; larger cursors fail with `LIMIT_EXCEEDED`
/// (rule N6: platforms cap cursors far below that anyway).
pub const MAX_CURSOR_EDGE: u32 = 256;

/// A decoded `cursor_image` (spec 05.6): RGBA8, sRGB, straight alpha as platforms take cursors,
/// rows top to bottom; 1 pixel is 1 logical px.
#[derive(Clone, Debug)]
pub struct CursorImage {
    /// Unique per decoded cursor; platforms cache their native cursor on it.
    pub id: u64,
    /// Width in pixels, 1 to [`MAX_CURSOR_EDGE`].
    pub width: u32,
    /// Height in pixels, 1 to [`MAX_CURSOR_EDGE`].
    pub height: u32,
    /// The hot spot in pixels, inside the image.
    pub hotspot: [u32; 2],
    /// `width * height * 4` bytes.
    pub pixels: Arc<Vec<u8>>,
}

impl PartialEq for CursorImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

/// A loaded resource.
#[derive(Clone, Debug)]
pub enum Loaded {
    /// An image, with a note when it was scaled down to the size limit.
    Image(Image, bool),
    /// Font file data, registered with the text engine.
    Font(Arc<[u8]>),
    /// Keyframes for `ANIMATE_KEYFRAMES` (spec 04.4).
    Keyframes(Keyframes),
    /// A compiled template file (spec 21.1).
    Template(Arc<template::TemplateFile>),
    /// A style's metadata and tokens (spec 22.1), merged with its base.
    Style(Arc<style::Style>),
    /// A mouse cursor (spec 13.6).
    Cursor(CursorImage),
}

/// One keyframe (spec 04.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Keyframe {
    /// Position in the iteration, 0..=1, ascending.
    pub offset: f32,
    /// Enum `Easing` towards the next keyframe.
    pub easing: u32,
    /// Its parameters.
    pub params: [f32; 4],
    /// The value, as the words of `SET`.
    pub value: [u32; 4],
}

/// A keyframes resource: the value type and at least one keyframe.
#[derive(Clone, Debug, PartialEq)]
pub struct Keyframes {
    /// 0 f32, 1 vec2, 2 vec4, 3 color, 4 length.
    pub value_type: u32,
    /// The keyframes in ascending offset order.
    pub frames: Arc<[Keyframe]>,
}

/// Most keyframes in one resource; more are a malformed resource (rule N6).
const MAX_KEYFRAMES: usize = 4096;

/// Highest `value_type` of a keyframes resource.
const MAX_KEYFRAME_TYPE: u32 = 4;

/// Decodes a keyframes resource (spec 04.4): header, then 48 bytes per keyframe, offsets in
/// 0..=1 and ascending.
fn decode_keyframes(bytes: &[u8]) -> Result<Loaded, LoadError> {
    let bad = |why: &str| LoadError::Decode(format!("keyframes: {why}"));
    let word = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let (Some(value_type), Some(count)) = (word(0), word(4)) else {
        return Err(bad("shorter than the header"));
    };
    if value_type > MAX_KEYFRAME_TYPE {
        return Err(bad("unknown value type"));
    }
    let count = usize::try_from(count).unwrap_or(usize::MAX);
    if count == 0 || count > MAX_KEYFRAMES {
        return Err(bad("needs 1 to 4096 keyframes"));
    }
    if bytes.len() != 8 + 48 * count {
        return Err(bad("length does not match the count"));
    }
    let mut frames = Vec::with_capacity(count);
    let mut last = 0.0f32;
    for i in 0..count {
        let at = 8 + 48 * i;
        let w = |k: usize| word(at + 4 * k).unwrap_or(0);
        let offset = f32::from_bits(w(0));
        if !(0.0..=1.0).contains(&offset) || offset < last {
            return Err(bad("offsets must ascend within 0..1"));
        }
        last = offset;
        let params = [w(2), w(3), w(4), w(5)].map(f32::from_bits);
        if w(1) > easing::STEPS || params.iter().any(|p| !p.is_finite()) {
            return Err(bad("unknown easing or parameter that is not finite"));
        }
        if w(10) != 0 || w(11) != 0 {
            return Err(bad("reserved words must be 0"));
        }
        frames.push(Keyframe {
            offset,
            easing: w(1),
            params,
            value: [w(6), w(7), w(8), w(9)],
        });
    }
    Ok(Loaded::Keyframes(Keyframes {
        value_type,
        frames: frames.into(),
    }))
}

/// Why a resource could not be loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// The kind or source is not supported by this core yet.
    Unsupported(String),
    /// The data is not a valid file of the kind (`RESOURCE_DECODE_FAILED`).
    Decode(String),
    /// Too large (`LIMIT_EXCEEDED`).
    Limit,
    /// A template file that does not compile (`TEMPLATE_ERROR`, spec 21.1).
    Template(String),
}

fn premultiply(mut rgba: Vec<u8>) -> Vec<u8> {
    for px in rgba.chunks_exact_mut(4) {
        let a = u16::from(px[3]);
        for c in &mut px[..3] {
            // rounding (c * a + 127) / 255, exact for 0 and 255
            *c = u8::try_from((u16::from(*c) * a + 127) / 255).unwrap_or(u8::MAX);
        }
    }
    rgba
}

/// Decodes the data of a resource of `kind` (enum `ResourceKind`).
///
/// # Errors
///
/// [`LoadError`] when the kind is not supported or the data is invalid or too large.
pub fn decode(kind: u32, bytes: &[u8]) -> Result<Loaded, LoadError> {
    if bytes.len() > MAX_ENCODED {
        return Err(LoadError::Limit);
    }
    match kind {
        resource_kind::IMAGE => decode_image(bytes),
        resource_kind::KEYFRAMES => decode_keyframes(bytes),
        resource_kind::CURSOR_IMAGE => decode_cursor(bytes),
        resource_kind::TEMPLATE => template::compile(bytes)
            .map(|f| Loaded::Template(Arc::new(f)))
            .map_err(|e| LoadError::Template(e.0)),
        // spec 22.1: `style.kdl`; a style that extends the standard style inherits its tokens
        // spec 22.6: the meta style System, and `extends` of the bundled official styles
        resource_kind::STYLE => style::load(bytes, style::SYSTEM_ACCENT)
            .map(|s| Loaded::Style(Arc::new(s)))
            .map_err(LoadError::Decode),
        resource_kind::FONT => {
            // the font is parsed by the text engine; a quick check keeps garbage out
            let tag = bytes.get(..4).unwrap_or_default();
            if matches!(tag, [0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf") {
                Ok(Loaded::Font(Arc::from(bytes)))
            } else {
                Err(LoadError::Decode("not a TrueType or OpenType font".into()))
            }
        }
        _ => Err(LoadError::Unsupported(format!(
            "resource kind {kind} is not supported by this core yet"
        ))),
    }
}

fn decode_image(bytes: &[u8]) -> Result<Loaded, LoadError> {
    use image::ImageDecoder as _;
    let fail = |e: image::ImageError| match e {
        image::ImageError::Limits(_) => LoadError::Limit,
        other => LoadError::Decode(other.to_string()),
    };
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| LoadError::Decode(e.to_string()))?;
    let mut decoder = reader.into_decoder().map_err(fail)?;
    // the size is known before any pixel is decoded: bound the memory up front (spec 26.2)
    let (w, h) = decoder.dimensions();
    let bytes_per_pixel = u64::from(decoder.color_type().bytes_per_pixel());
    if u64::from(w) * u64::from(h) * bytes_per_pixel.max(4) > MAX_DECODED {
        return Err(LoadError::Limit);
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODED);
    decoder.set_limits(limits).map_err(fail)?;
    let rgba = image::DynamicImage::from_decoder(decoder)
        .map_err(fail)?
        .into_rgba8();
    let scaled = w > MAX_IMAGE_EDGE || h > MAX_IMAGE_EDGE;
    // spec 05.7: scaled down while decoding; `thumbnail` works in RGBA8 and allocates only
    // the result, unlike the filtered resize
    let rgba = if scaled {
        let edge = f64::from(MAX_IMAGE_EDGE);
        let s = (edge / f64::from(w)).min(edge / f64::from(h));
        // the aspect ratio stays; both edges are at most the limit
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 1..=16384"
        )]
        let fit = |v: u32| (f64::from(v) * s).round().clamp(1.0, edge) as u32;
        image::imageops::thumbnail(&rgba, fit(w), fit(h))
    } else {
        rgba
    };
    let (width, height) = rgba.dimensions();
    Ok(Loaded::Image(
        Image::new(width, height, premultiply(rgba.into_raw())),
        scaled,
    ))
}

/// Decodes a `cursor_image` (spec 05.6): `u32 hotspot_x, hotspot_y`, then a PNG of at most
/// [`MAX_CURSOR_EDGE`] px per edge with the hot spot inside it.
fn decode_cursor(bytes: &[u8]) -> Result<Loaded, LoadError> {
    use image::ImageDecoder as _;
    let bad = |why: &str| LoadError::Decode(format!("cursor_image: {why}"));
    let fail = |e: image::ImageError| match e {
        image::ImageError::Limits(_) => LoadError::Limit,
        other => bad(&other.to_string()),
    };
    let (Some(x), Some(y)) = (word(bytes, 0), word(bytes, 4)) else {
        return Err(bad("shorter than the hot spot"));
    };
    let png = bytes.get(8..).unwrap_or_default();
    if !png.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Err(bad("not a PNG"));
    }
    let mut decoder =
        image::codecs::png::PngDecoder::new(std::io::Cursor::new(png)).map_err(fail)?;
    // the size is known before any pixel is decoded (spec 26.2)
    let (width, height) = decoder.dimensions();
    if width > MAX_CURSOR_EDGE || height > MAX_CURSOR_EDGE {
        return Err(LoadError::Limit);
    }
    if x >= width || y >= height {
        return Err(bad("hot spot outside the image"));
    }
    let mut limits = image::Limits::default();
    // 256 x 256 pixels of 16-bit RGBA, with room for the decoder's own buffers
    limits.max_alloc = Some(4 << 20);
    decoder.set_limits(limits).map_err(fail)?;
    let rgba = image::DynamicImage::from_decoder(decoder)
        .map_err(fail)?
        .into_rgba8();
    Ok(Loaded::Cursor(CursorImage {
        id: NEXT_IMAGE.fetch_add(1, Ordering::Relaxed),
        width,
        height,
        hotspot: [x, y],
        pixels: Arc::new(rgba.into_raw()),
    }))
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Applies a `PixelWrite` (spec 04.4) in `format` (enum `PixelFormat`) to `image`, or creates
/// the image when there is none or the total size changes. Pixels are changed in place when
/// nothing else holds them; on an error `image` is left as it was.
///
/// # Errors
///
/// [`LoadError::Decode`] for a malformed write, [`LoadError::Limit`] for sizes above the limit.
pub fn write(image: &mut Option<Image>, format: u32, data: &[u8]) -> Result<(), LoadError> {
    let bad = |what: &str| LoadError::Decode(format!("PixelWrite: {what}"));
    let header: Vec<u32> = (0..8)
        .map(|i| word(data, 4 * i))
        .collect::<Option<_>>()
        .ok_or_else(|| bad("header shorter than 32 bytes"))?;
    let [iw, ih, rect_x, rect_y, rect_w, rect_h, stride, _] = header[..] else {
        return Err(bad("header"));
    };
    if iw > MAX_IMAGE_EDGE || ih > MAX_IMAGE_EDGE {
        return Err(LoadError::Limit);
    }
    if rect_x.checked_add(rect_w).is_none_or(|r| r > iw)
        || rect_y.checked_add(rect_h).is_none_or(|b| b > ih)
    {
        return Err(bad("sub-rectangle outside the image"));
    }
    let bpp: u32 = match format {
        pixel_format::R8_ALPHA => 1,
        pixel_format::RGBA8_SRGB | pixel_format::BGRA8_SRGB | pixel_format::RGBA8_SRGB_PREMUL => 4,
        _ => return Err(bad("unknown pixel format")),
    };
    // all sizes are at most 16384 x 16384 x 4, but the arithmetic stays checked for 32-bit
    // targets (web)
    let to = |v: u64| usize::try_from(v).map_err(|_| LoadError::Limit);
    let row_bytes = u64::from(rect_w) * u64::from(bpp);
    if u64::from(stride) < row_bytes {
        return Err(bad("stride shorter than a row"));
    }
    let needed = to(u64::from(stride) * u64::from(rect_h))?;
    let pixels = data.get(32..).unwrap_or_default();
    if pixels.len() < needed {
        return Err(bad("fewer pixel bytes than stride * height"));
    }
    let total = to(u64::from(iw) * u64::from(ih) * 4)?;
    let (iw_, x_, y_, stride_, bpp_) = (
        to(iw.into())?,
        to(rect_x.into())?,
        to(rect_y.into())?,
        to(stride.into())?,
        to(bpp.into())?,
    );
    let (row_px, rows) = (to(rect_w.into())?, to(rect_h.into())?);
    // everything is checked: from here on the write cannot fail
    let mut buffer = match image.take() {
        Some(img) if img.width == iw && img.height == ih => img.pixels,
        _ => Arc::new(vec![0; total]),
    };
    let out = Arc::make_mut(&mut buffer);
    for row in 0..rows {
        let src = &pixels[row * stride_..row * stride_ + row_px * bpp_];
        let at = ((y_ + row) * iw_ + x_) * 4;
        let dst = &mut out[at..at + row_px * 4];
        for (d, p) in dst.chunks_exact_mut(4).zip(src.chunks_exact(bpp_)) {
            let rgba = match format {
                pixel_format::RGBA8_SRGB => [p[0], p[1], p[2], p[3]],
                pixel_format::BGRA8_SRGB => [p[2], p[1], p[0], p[3]],
                // premultiplied channels cannot exceed alpha
                pixel_format::RGBA8_SRGB_PREMUL => {
                    d.copy_from_slice(&[p[0].min(p[3]), p[1].min(p[3]), p[2].min(p[3]), p[3]]);
                    continue;
                }
                // r8_alpha: white with this alpha, for masks and icons that are tinted
                _ => [255, 255, 255, p[0]],
            };
            let alpha = u16::from(rgba[3]);
            let pm = |c: u8| u8::try_from((u16::from(c) * alpha + 127) / 255).unwrap_or(u8::MAX);
            d.copy_from_slice(&[pm(rgba[0]), pm(rgba[1]), pm(rgba[2]), rgba[3]]);
        }
    }
    *image = Some(Image {
        id: NEXT_IMAGE.fetch_add(1, Ordering::Relaxed),
        width: iw,
        height: ih,
        pixels: buffer,
    });
    Ok(())
}

pub mod expr;
pub mod grid_data;
pub mod kdl;
pub mod style;
pub mod template;

#[cfg(test)]
mod tests;

/// A 2 x 1 PNG for tests outside this module.
#[cfg(test)]
pub(crate) fn tests_png() -> Vec<u8> {
    tests::png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255])
}
