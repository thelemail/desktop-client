use std::io::Cursor;
use std::sync::{Arc, OnceLock};

use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
use resvg::{tiny_skia, usvg};

pub const MAX_SIDE: u32 = 16_384;
pub const MAX_PIXELS: u64 = 40_000_000;
const MAX_ALLOC: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageError {
    Unsupported,
    TooLarge,
    Invalid,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

fn fits(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= MAX_SIDE
        && height <= MAX_SIDE
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

const RASTER: &[ImageFormat] = &[
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::WebP,
    ImageFormat::Bmp,
    ImageFormat::Ico,
];

pub fn decode(bytes: &[u8], format_hint: &str) -> Result<Decoded, ImageError> {
    if format_hint == "svg" {
        return svg(bytes);
    }
    let format = image::guess_format(bytes).map_err(|_| ImageError::Unsupported)?;
    if !RASTER.contains(&format) {
        return Err(ImageError::Unsupported);
    }
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| ImageError::Invalid)?;
    if !fits(width, height) {
        return Err(ImageError::TooLarge);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let failed = |err: image::ImageError| match err {
        image::ImageError::Limits(_) => ImageError::TooLarge,
        _ => ImageError::Invalid,
    };
    let mut decoder = reader.into_decoder().map_err(failed)?;
    let orientation = decoder.orientation().map_err(failed)?;
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(failed)?;
    image.apply_orientation(orientation);
    let rgba = image.into_rgba8();
    let (width, height) = rgba.dimensions();
    if !fits(width, height) {
        return Err(ImageError::TooLarge);
    }
    Ok(Decoded {
        width,
        height,
        bgra: to_bgra(rgba.into_raw()),
    })
}

fn to_bgra(mut pixels: Vec<u8>) -> Vec<u8> {
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    pixels
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        })
        .clone()
}

fn sealed_options() -> usvg::Options<'static> {
    usvg::Options {
        resources_dir: None,
        fontdb: fonts(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    }
}

fn svg(bytes: &[u8]) -> Result<Decoded, ImageError> {
    let tree = usvg::Tree::from_data(bytes, &sealed_options()).map_err(|_| ImageError::Invalid)?;
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
        return Err(ImageError::Invalid);
    }
    let (width, height) = (w.ceil() as u32, h.ceil() as u32);
    if !fits(width, height) {
        return Err(ImageError::TooLarge);
    }
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or(ImageError::TooLarge)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((u16::from(*c) * 255 + u16::from(a) / 2) / u16::from(a)) as u8;
            }
        }
    }
    Ok(Decoded {
        width,
        height,
        bgra: to_bgra(pixels),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut out), format)
            .expect("encode");
        out
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= u32::from(b);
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

    fn claimed(width: u32, height: u32) -> Vec<u8> {
        let mut png = encoded(1, 1, ImageFormat::Png);
        png[16..20].copy_from_slice(&width.to_be_bytes());
        png[20..24].copy_from_slice(&height.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        png
    }

    #[test]
    fn raster_formats_decode_to_bgra() {
        for format in [
            ImageFormat::Png,
            ImageFormat::Gif,
            ImageFormat::Bmp,
            ImageFormat::Ico,
        ] {
            let got = decode(&encoded(3, 2, format), "").expect("decode");
            assert_eq!((got.width, got.height), (3, 2), "{format:?}");
            assert_eq!(&got.bgra[..4], &[30, 20, 10, 255], "{format:?}");
        }
        let jpeg = {
            let img = image::RgbImage::from_pixel(4, 4, image::Rgb([200, 200, 200]));
            let mut out = Vec::new();
            image::DynamicImage::ImageRgb8(img)
                .write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
                .expect("jpeg");
            out
        };
        assert_eq!(decode(&jpeg, "jpg").expect("jpeg").width, 4);
    }

    #[test]
    fn the_sniffed_format_wins_over_the_hint() {
        assert!(decode(&encoded(2, 2, ImageFormat::Png), "gif").is_ok());
        assert_eq!(decode(b"plain text", "png"), Err(ImageError::Unsupported));
    }

    #[test]
    fn oversized_dimensions_are_refused_before_decoding() {
        assert_eq!(
            decode(&claimed(20_000, 1), "png"),
            Err(ImageError::TooLarge)
        );
        assert_eq!(
            decode(&claimed(8_000, 8_000), "png"),
            Err(ImageError::TooLarge)
        );
    }

    #[test]
    fn truncated_images_are_invalid() {
        let png = encoded(16, 16, ImageFormat::Png);
        assert_eq!(
            decode(&png[..png.len() / 2], "png"),
            Err(ImageError::Invalid)
        );
    }

    #[test]
    fn unsupported_containers_are_refused() {
        assert_eq!(
            decode(b"II*\0\x08\0\0\0rest", "tif"),
            Err(ImageError::Unsupported)
        );
    }

    #[test]
    fn svg_renders_without_external_resources() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4" height="3"><rect width="4" height="3" fill="#ff0000"/><image href="https://tracker.example/p.png" width="4" height="3"/><image xlink:href="file:///etc/passwd" width="4" height="3"/></svg>"##;
        let got = decode(svg, "svg").expect("svg");
        assert_eq!((got.width, got.height), (4, 3));
        assert_eq!(&got.bgra[..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn svg_beyond_the_pixel_cap_is_refused() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20000" height="20000"/>"#;
        assert_eq!(decode(svg, "svg"), Err(ImageError::TooLarge));
        assert_eq!(decode(b"<nope", "svg"), Err(ImageError::Invalid));
    }
}
