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
    let mut img = None;
    let full = pixel_write(2, 2, [0, 0, 2, 2], 8, &[0; 16]);
    write(&mut img, pixel_format::RGBA8_SRGB, &full).unwrap();
    let first = img.clone().unwrap();
    let part = pixel_write(2, 2, [1, 1, 1, 1], 4, &[10, 20, 30, 255]);
    write(&mut img, pixel_format::BGRA8_SRGB, &part).unwrap();
    let second = img.clone().unwrap();
    assert_ne!(first.id, second.id, "caches see the change");
    assert_eq!(
        &first.pixels[12..16],
        &[0; 4],
        "a shared image is not changed in place"
    );
    assert_eq!(&second.pixels[12..16], &[30, 20, 10, 255]);
    let alpha = pixel_write(2, 2, [0, 0, 1, 1], 1, &[200]);
    write(&mut img, pixel_format::R8_ALPHA, &alpha).unwrap();
    assert_eq!(&img.as_ref().unwrap().pixels[..4], &[200; 4]);
    let premul = pixel_write(2, 2, [0, 1, 1, 1], 4, &[255, 0, 0, 100]);
    write(&mut img, pixel_format::RGBA8_SRGB_PREMUL, &premul).unwrap();
    assert_eq!(
        &img.as_ref().unwrap().pixels[8..12],
        &[100, 0, 0, 100],
        "clamped to alpha"
    );
    // a failed write leaves the image alone
    let before = img.clone();
    assert!(write(&mut img, pixel_format::RGBA8_SRGB, &[0; 8]).is_err());
    assert_eq!(img, before);
}

#[test]
fn rejects_malformed_writes() {
    let fmt = pixel_format::RGBA8_SRGB;
    assert!(write(&mut None, fmt, &[0; 31]).is_err(), "short header");
    let outside = pixel_write(2, 2, [1, 1, 2, 1], 8, &[0; 8]);
    assert!(write(&mut None, fmt, &outside).is_err());
    let overflow = pixel_write(2, 2, [u32::MAX, 0, 2, 1], 8, &[0; 8]);
    assert!(write(&mut None, fmt, &overflow).is_err());
    let short = pixel_write(2, 2, [0, 0, 2, 2], 8, &[0; 15]);
    assert!(write(&mut None, fmt, &short).is_err());
    let narrow = pixel_write(2, 2, [0, 0, 2, 1], 4, &[0; 8]);
    assert!(
        write(&mut None, fmt, &narrow).is_err(),
        "stride below a row"
    );
    let huge = pixel_write(MAX_IMAGE_EDGE + 1, 1, [0, 0, 0, 0], 0, &[]);
    assert_eq!(write(&mut None, fmt, &huge).unwrap_err(), LoadError::Limit);
    assert!(write(&mut None, 99, &pixel_write(1, 1, [0, 0, 1, 1], 4, &[0; 4])).is_err());
}

/// A PNG whose header claims `w` x `h` RGBA16 pixels with almost no data.
fn huge_png_header(w: u32, h: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let chunk = |out: &mut Vec<u8>, kind: &[u8], body: &[u8]| {
        out.extend(u32::try_from(body.len()).unwrap().to_be_bytes());
        let mut crc_input = kind.to_vec();
        crc_input.extend(body);
        out.extend(&crc_input);
        out.extend(crc32(&crc_input).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([16, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    // an empty zlib stream: the decoder needs an IDAT before it reports the size
    chunk(
        &mut out,
        b"IDAT",
        &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
    );
    chunk(&mut out, b"IEND", &[]);
    out
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for b in bytes {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[test]
fn oversized_images_fail_before_allocating() {
    // 40000 x 40000 RGBA16 would need 12.8 GB; the limit is checked from the header
    let start = std::time::Instant::now();
    let result = decode(resource_kind::IMAGE, &huge_png_header(40_000, 40_000));
    assert_eq!(result.unwrap_err(), LoadError::Limit);
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
}

fn keyframes_bytes(value_type: u32, offsets: &[f32]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(value_type.to_le_bytes());
    b.extend(u32::try_from(offsets.len()).unwrap_or(0).to_le_bytes());
    for o in offsets {
        b.extend(o.to_le_bytes());
        b.extend([0u8; 44]);
    }
    b
}

#[test]
fn keyframes_decode_and_reject_bad_data() {
    let ok = decode(
        resource_kind::KEYFRAMES,
        &keyframes_bytes(3, &[0.0, 0.5, 1.0]),
    );
    assert!(matches!(ok, Ok(Loaded::Keyframes(k)) if k.frames.len() == 3 && k.value_type == 3));
    let bad = |bytes: &[u8]| {
        matches!(
            decode(resource_kind::KEYFRAMES, bytes),
            Err(LoadError::Decode(_))
        )
    };
    assert!(bad(&[]));
    assert!(bad(&keyframes_bytes(5, &[0.0])));
    assert!(bad(&keyframes_bytes(0, &[])));
    assert!(bad(&keyframes_bytes(0, &[0.5, 0.2])));
    assert!(bad(&keyframes_bytes(0, &[0.0, 1.5])));
    assert!(bad(&keyframes_bytes(0, &[f32::NAN])));
    let mut short = keyframes_bytes(0, &[0.0, 1.0]);
    short.pop();
    assert!(bad(&short));
    // a count far beyond the data is rejected before anything is allocated
    let mut huge = keyframes_bytes(0, &[0.0]);
    huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(bad(&huge));
    // unknown easing, a NaN parameter and a reserved word
    for (at, word) in [(12usize, 99u32), (16, f32::NAN.to_bits()), (48, 1)] {
        let mut b = keyframes_bytes(0, &[0.0]);
        b[at..at + 4].copy_from_slice(&word.to_le_bytes());
        assert!(bad(&b), "word at {at}");
    }
}

/// `cursor_image` data: the hot spot, then `png`.
fn cursor_bytes(x: u32, y: u32, png: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(x.to_le_bytes());
    b.extend(y.to_le_bytes());
    b.extend(png);
    b
}

#[test]
fn cursor_images_decode_with_their_hotspot_in_straight_alpha() {
    let data = cursor_bytes(1, 0, &png(2, 1, &[255, 0, 0, 255, 255, 255, 255, 128]));
    let Ok(Loaded::Cursor(c)) = decode(resource_kind::CURSOR_IMAGE, &data) else {
        panic!("not a cursor");
    };
    assert_eq!((c.width, c.height, c.hotspot), (2, 1, [1, 0]));
    // not premultiplied, unlike images
    assert_eq!(&c.pixels[..], &[255, 0, 0, 255, 255, 255, 255, 128]);
    // the largest cursor still decodes
    let edge = MAX_CURSOR_EDGE;
    let full = png(edge, edge, &vec![0; (edge * edge * 4) as usize]);
    let data = cursor_bytes(edge - 1, edge - 1, &full);
    assert!(matches!(
        decode(resource_kind::CURSOR_IMAGE, &data),
        Ok(Loaded::Cursor(c)) if c.width == edge && c.hotspot == [edge - 1, edge - 1]
    ));
}

#[test]
fn malformed_cursor_images_fail() {
    let one = png(1, 1, &[0, 0, 0, 255]);
    let bad = |bytes: &[u8]| {
        matches!(
            decode(resource_kind::CURSOR_IMAGE, bytes),
            Err(LoadError::Decode(_))
        )
    };
    assert!(bad(&[]));
    assert!(bad(&[0; 7]));
    assert!(bad(&cursor_bytes(0, 0, &[])));
    // a PNG without the hot spot in front
    assert!(bad(&one));
    // another format than PNG
    assert!(bad(&cursor_bytes(0, 0, b"GIF89a")));
    // the hot spot must lie inside the image
    assert!(bad(&cursor_bytes(1, 0, &one)));
    assert!(bad(&cursor_bytes(0, 1, &one)));
    assert!(bad(&cursor_bytes(u32::MAX, u32::MAX, &one)));
    // a cut-off PNG
    assert!(bad(&cursor_bytes(0, 0, &one[..one.len() - 20])));
    // larger than 256 px per edge fails from the header, before any pixel is decoded
    for (w, h) in [
        (MAX_CURSOR_EDGE + 1, 1),
        (1, MAX_CURSOR_EDGE + 1),
        (40_000, 40_000),
    ] {
        assert_eq!(
            decode(
                resource_kind::CURSOR_IMAGE,
                &cursor_bytes(0, 0, &huge_png_header(w, h))
            )
            .unwrap_err(),
            LoadError::Limit,
            "{w} x {h}"
        );
    }
}
