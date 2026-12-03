//! Resources (spec 05.6, 06.4): decoding the data of `RESOURCE_CREATE` and applying
//! `RESOURCE_WRITE`. Pure functions; loading files and running them on background threads is
//! the context's job.
//!
//! Decoders are memory-safe libraries with size limits (spec 26.2, rule N6).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::schema::enums::{pixel_format, resource_kind};

/// Largest image edge (spec 05.7); larger images are scaled down while decoding.
pub const MAX_IMAGE_EDGE: u32 = 16384;

/// Largest encoded resource the core accepts, the size of a command buffer (spec 05.7).
pub const MAX_ENCODED: usize = 256 << 20;

/// Pixels in decoding memory at most (the limit decoders allocate up to).
const MAX_DECODE_ALLOC: u64 = 1 << 30;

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
    /// `width * height * 4` bytes.
    pub pixels: Arc<[u8]>,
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
            pixels: pixels.into(),
        }
    }
}

/// A loaded resource.
#[derive(Clone, Debug)]
pub enum Loaded {
    /// An image, with a note when it was scaled down to the size limit.
    Image(Image, bool),
    /// Font file data, registered with the text engine.
    Font(Arc<[u8]>),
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
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| LoadError::Decode(e.to_string()))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|e| match e {
        image::ImageError::Limits(_) => LoadError::Limit,
        other => LoadError::Decode(other.to_string()),
    })?;
    let (w, h) = (decoded.width(), decoded.height());
    let scaled = w > MAX_IMAGE_EDGE || h > MAX_IMAGE_EDGE;
    let decoded = if scaled {
        // spec 05.7: scaled down while decoding
        decoded.resize(
            MAX_IMAGE_EDGE,
            MAX_IMAGE_EDGE,
            image::imageops::FilterType::Triangle,
        )
    } else {
        decoded
    };
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(Loaded::Image(
        Image::new(width, height, premultiply(rgba.into_raw())),
        scaled,
    ))
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Applies a `PixelWrite` (spec 04.4) in `format` (enum `PixelFormat`) to `image`, or creates
/// the image when there is none or the total size changes.
///
/// # Errors
///
/// [`LoadError::Decode`] for a malformed write, [`LoadError::Limit`] for sizes above the limit.
pub fn write(image: Option<&Image>, format: u32, data: &[u8]) -> Result<Image, LoadError> {
    let bad = |what: &str| LoadError::Decode(format!("PixelWrite: {what}"));
    let header: Vec<u32> = (0..8)
        .map(|i| word(data, 4 * i))
        .collect::<Option<_>>()
        .ok_or_else(|| bad("header shorter than 32 bytes"))?;
    let [iw, ih, x, y, w, h, stride, _] = header[..] else {
        return Err(bad("header"));
    };
    if iw > MAX_IMAGE_EDGE || ih > MAX_IMAGE_EDGE {
        return Err(LoadError::Limit);
    }
    if x.checked_add(w).is_none_or(|r| r > iw) || y.checked_add(h).is_none_or(|b| b > ih) {
        return Err(bad("sub-rectangle outside the image"));
    }
    let bpp: u32 = if format == pixel_format::R8_ALPHA {
        1
    } else {
        4
    };
    if !matches!(
        format,
        pixel_format::RGBA8_SRGB
            | pixel_format::BGRA8_SRGB
            | pixel_format::RGBA8_SRGB_PREMUL
            | pixel_format::R8_ALPHA
    ) {
        return Err(bad("unknown pixel format"));
    }
    if stride < w * bpp {
        return Err(bad("stride shorter than a row"));
    }
    let to = |v: u32| usize::try_from(v).map_err(|_| LoadError::Limit);
    let (iw_, ih_, x_, y_, w_, h_, stride_, bpp_) = (
        to(iw)?,
        to(ih)?,
        to(x)?,
        to(y)?,
        to(w)?,
        to(h)?,
        to(stride)?,
        to(bpp)?,
    );
    let pixels = data.get(32..).unwrap_or_default();
    if pixels.len() < stride_ * h_ {
        return Err(bad("fewer pixel bytes than stride * height"));
    }
    let mut out: Vec<u8> = match image {
        Some(img) if img.width == iw && img.height == ih => img.pixels.to_vec(),
        _ => vec![0; iw_ * ih_ * 4],
    };
    for row in 0..h_ {
        for col in 0..w_ {
            let src = &pixels[row * stride_ + col * bpp_..][..bpp_];
            let rgba = match format {
                pixel_format::RGBA8_SRGB => premultiply(src.to_vec()),
                pixel_format::BGRA8_SRGB => premultiply(vec![src[2], src[1], src[0], src[3]]),
                pixel_format::RGBA8_SRGB_PREMUL => {
                    // premultiplied channels cannot exceed alpha
                    src[..3]
                        .iter()
                        .map(|c| (*c).min(src[3]))
                        .chain([src[3]])
                        .collect()
                }
                // r8_alpha: white with this alpha, for masks and icons that are tinted
                _ => vec![src[0], src[0], src[0], src[0]],
            };
            let at = ((y_ + row) * iw_ + x_ + col) * 4;
            out[at..at + 4].copy_from_slice(&rgba);
        }
    }
    Ok(Image::new(iw, ih, out))
}

#[cfg(test)]
mod tests;

/// A 2 x 1 PNG for tests outside this module.
#[cfg(test)]
pub(crate) fn tests_png() -> Vec<u8> {
    tests::png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255])
}
