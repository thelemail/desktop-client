use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{
    DynamicImage, ImageDecoder, ImageFormat as Codec, ImageReader, Limits, imageops::FilterType,
};
use resvg::{tiny_skia, usvg};

use super::policy::{self, ImageFormat};

pub const EDGE: u32 = 128;
pub const UPLOAD_EDGE: u32 = 512;
pub const UPLOAD_MAX: usize = 5 * 1024 * 1024;
const UPLOAD_QUALITY: u8 = 88;
const MAX_SIDE: u32 = 4096;
const MAX_ALLOC: u64 = 64 * 1024 * 1024;

fn codec(format: ImageFormat) -> Option<Codec> {
    match format {
        ImageFormat::Png => Some(Codec::Png),
        ImageFormat::Jpeg => Some(Codec::Jpeg),
        ImageFormat::Gif => Some(Codec::Gif),
        ImageFormat::Webp => Some(Codec::WebP),
        ImageFormat::Svg => None,
    }
}

fn encode(image: &image::RgbaImage) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut out), Codec::Png)
        .ok()?;
    Some(out)
}

pub fn photo(bytes: &[u8]) -> Option<Vec<u8>> {
    let format = codec(policy::photo(bytes)?)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let side = decoded.width().min(decoded.height()).clamp(1, EDGE);
    let scaled = decoded.resize_to_fill(side, side, FilterType::Lanczos3);
    encode(&scaled.to_rgba8())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadError {
    TooLarge,
    Unsupported,
}

pub fn upload_photo(bytes: &[u8]) -> Result<Vec<u8>, UploadError> {
    if bytes.len() > UPLOAD_MAX {
        return Err(UploadError::TooLarge);
    }
    let format = match policy::sniff(bytes) {
        Some(ImageFormat::Jpeg) => Codec::Jpeg,
        Some(ImageFormat::Png) => Codec::Png,
        Some(ImageFormat::Webp) => Codec::WebP,
        _ => return Err(UploadError::Unsupported),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| UploadError::Unsupported)?;
    let orientation = decoder.orientation().ok();
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(|_| UploadError::Unsupported)?;
    if let Some(orientation) = orientation {
        decoded.apply_orientation(orientation);
    }
    let side = decoded.width().min(decoded.height()).clamp(1, UPLOAD_EDGE);
    let scaled = decoded.resize_to_fill(side, side, FilterType::Lanczos3);
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, UPLOAD_QUALITY)
        .encode_image(&DynamicImage::ImageRgb8(scaled.to_rgb8()))
        .map_err(|_| UploadError::Unsupported)?;
    Ok(out)
}

fn sealed_options() -> usvg::Options<'static> {
    usvg::Options {
        resources_dir: None,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    }
}

pub fn logo(svg: &[u8]) -> Option<Vec<u8>> {
    if !policy::logo(svg) {
        return None;
    }
    let tree = usvg::Tree::from_data(svg, &sealed_options()).ok()?;
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let scale = EDGE as f32 / w.max(h);
    let (pw, ph) = (
        ((w * scale).round() as u32).clamp(1, EDGE),
        ((h * scale).round() as u32).clamp(1, EDGE),
    );
    let mut pixmap = tiny_skia::Pixmap::new(pw, ph)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 120, 60, 255]));
        encode(&image).expect("png")
    }

    fn dimensions(bytes: &[u8]) -> (u32, u32) {
        let image = image::load_from_memory_with_format(bytes, Codec::Png).expect("decode");
        (image.width(), image.height())
    }

    #[test]
    fn a_large_photo_is_scaled_down_to_a_square() {
        assert_eq!(
            dimensions(&photo(&png(900, 600)).expect("photo")),
            (EDGE, EDGE)
        );
    }

    #[test]
    fn a_small_photo_is_never_upscaled() {
        assert_eq!(dimensions(&photo(&png(40, 64)).expect("photo")), (40, 40));
    }

    fn jpeg_dimensions(bytes: &[u8]) -> (u32, u32) {
        assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
        let image = image::load_from_memory_with_format(bytes, Codec::Jpeg).expect("decode");
        (image.width(), image.height())
    }

    #[test]
    fn an_upload_is_cropped_to_a_capped_jpeg_square() {
        let out = upload_photo(&png(1600, 900)).expect("upload");
        assert_eq!(jpeg_dimensions(&out), (UPLOAD_EDGE, UPLOAD_EDGE));
        assert!(out.len() < policy::PHOTO_MAX);
    }

    #[test]
    fn a_small_upload_is_never_upscaled() {
        assert_eq!(
            jpeg_dimensions(&upload_photo(&png(90, 200)).expect("upload")),
            (90, 90)
        );
    }

    #[test]
    fn an_upload_follows_exif_orientation() {
        let image = DynamicImage::ImageRgb8(image::RgbImage::from_fn(40, 20, |x, _| {
            if x < 20 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            }
        }));
        let mut jpeg = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, 95);
        let exif = [
            b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0,
            0,
        ];
        image::ImageEncoder::set_exif_metadata(&mut encoder, exif.to_vec()).expect("exif");
        encoder.encode_image(&image).expect("jpeg");
        let out = upload_photo(&jpeg).expect("upload");
        let decoded = image::load_from_memory(&out).expect("decode").to_rgb8();
        assert_eq!(decoded.dimensions(), (20, 20));
        let top = decoded.get_pixel(10, 2);
        let bottom = decoded.get_pixel(10, 17);
        assert!(top[0] > 200 && top[2] < 60, "top {top:?}");
        assert!(bottom[2] > 200 && bottom[0] < 60, "bottom {bottom:?}");
    }

    #[test]
    fn an_upload_refuses_oversize_and_foreign_input() {
        assert_eq!(
            upload_photo(&vec![0u8; UPLOAD_MAX + 1]),
            Err(UploadError::TooLarge)
        );
        assert_eq!(upload_photo(b"GIF89a....."), Err(UploadError::Unsupported));
        assert_eq!(upload_photo(b"plain text"), Err(UploadError::Unsupported));
    }

    #[test]
    fn a_truncated_photo_is_refused() {
        let mut bytes = png(64, 64);
        bytes.truncate(bytes.len() / 2);
        assert_eq!(photo(&bytes), None);
        assert_eq!(photo(b"\x89PNG\r\n\x1a\nnot really"), None);
    }

    #[test]
    fn a_logo_is_rasterised_to_fit() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="2000" viewBox="0 0 4 2"><rect width="4" height="2" fill="red"/></svg>"#;
        assert_eq!(dimensions(&logo(svg).expect("logo")), (EDGE, EDGE / 2));
    }

    #[test]
    fn a_logo_that_references_files_is_never_rendered() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><image href="/etc/hosts" width="4" height="4"/></svg>"#;
        assert_eq!(logo(svg), None);
    }

    #[test]
    fn the_sealed_resolver_loads_nothing_even_past_the_filter() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 4 4"><image xlink:href="/etc/hosts" width="4" height="4"/></svg>"#;
        let tree = usvg::Tree::from_data(svg, &sealed_options()).expect("parse");
        assert!(!tree.root().has_children());
    }
}
