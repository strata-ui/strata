use super::*;
use crate::schema::enums::{pixel_format, resource_kind};

/// A PNG of `w` x `h` RGBA pixels.
pub(crate) fn png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(rgba).unwrap();
    drop(writer);
    out
}

#[test]
fn decodes_png_premultiplied() {
    let data = png(2, 1, &[255, 0, 0, 255, 255, 255, 255, 128]);
    let Ok(Loaded::Image(img, scaled)) = decode(resource_kind::IMAGE, &data) else {
        panic!("not an image");
    };
    assert!(!scaled);
    assert_eq!((img.width, img.height), (2, 1));
    assert_eq!(&img.pixels[..], &[255, 0, 0, 255, 128, 128, 128, 128]);
}

#[test]
fn rejects_garbage_and_unknown_kinds() {
    assert!(matches!(
        decode(resource_kind::IMAGE, b"not an image at all"),
        Err(LoadError::Decode(_))
    ));
    assert!(matches!(
        decode(resource_kind::FONT, b"nope"),
        Err(LoadError::Decode(_))
    ));
    assert!(matches!(
        decode(resource_kind::SHADER, b"fn main() {}"),
        Err(LoadError::Unsupported(_))
    ));
    // a truncated PNG fails cleanly
    let data = png(4, 4, &[7; 64]);
    assert!(decode(resource_kind::IMAGE, &data[..data.len() / 2]).is_err());
}

fn pixel_write(iw: u32, ih: u32, rect: [u32; 4], stride: u32, pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for w in [iw, ih, rect[0], rect[1], rect[2], rect[3], stride, 0] {
        out.extend(w.to_le_bytes());
    }
    out.extend(pixels);
    out
}

#[test]
fn writes_sub_rectangles_in_every_format() {
    let full = pixel_write(2, 2, [0, 0, 2, 2], 8, &[0; 16]);
    let img = write(None, pixel_format::RGBA8_SRGB, &full).unwrap();
    let part = pixel_write(2, 2, [1, 1, 1, 1], 4, &[10, 20, 30, 255]);
    let img2 = write(Some(&img), pixel_format::BGRA8_SRGB, &part).unwrap();
    assert_ne!(img.id, img2.id);
    assert_eq!(&img2.pixels[12..16], &[30, 20, 10, 255]);
    let alpha = pixel_write(2, 2, [0, 0, 1, 1], 1, &[200]);
    let img3 = write(Some(&img2), pixel_format::R8_ALPHA, &alpha).unwrap();
    assert_eq!(&img3.pixels[..4], &[200; 4]);
    let premul = pixel_write(2, 2, [0, 1, 1, 1], 4, &[255, 0, 0, 100]);
    let img4 = write(Some(&img3), pixel_format::RGBA8_SRGB_PREMUL, &premul).unwrap();
    assert_eq!(&img4.pixels[8..12], &[100, 0, 0, 100], "clamped to alpha");
}

#[test]
fn rejects_malformed_writes() {
    let fmt = pixel_format::RGBA8_SRGB;
    assert!(write(None, fmt, &[0; 31]).is_err(), "short header");
    let outside = pixel_write(2, 2, [1, 1, 2, 1], 8, &[0; 8]);
    assert!(write(None, fmt, &outside).is_err());
    let overflow = pixel_write(2, 2, [u32::MAX, 0, 2, 1], 8, &[0; 8]);
    assert!(write(None, fmt, &overflow).is_err());
    let short = pixel_write(2, 2, [0, 0, 2, 2], 8, &[0; 15]);
    assert!(write(None, fmt, &short).is_err());
    let narrow = pixel_write(2, 2, [0, 0, 2, 1], 4, &[0; 8]);
    assert!(write(None, fmt, &narrow).is_err(), "stride below a row");
    let huge = pixel_write(MAX_IMAGE_EDGE + 1, 1, [0, 0, 0, 0], 0, &[]);
    assert_eq!(write(None, fmt, &huge).unwrap_err(), LoadError::Limit);
    assert!(write(None, 99, &pixel_write(1, 1, [0, 0, 1, 1], 4, &[0; 4])).is_err());
}
