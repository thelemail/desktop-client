use std::sync::LazyLock;

use regex::Regex;

pub const PAGES: usize = 50;
pub const DOCUMENT_MS: u64 = 60_000;
pub const PAGE_MS: u64 = 15_000;
pub const MAX_PIXELS: u64 = 12_000_000;
pub const MAX_DECODE_PIXELS: u64 = 64_000_000;
pub const MIN_DPI: f32 = 150.0;
pub const MAX_DPI: f32 = 200.0;
pub const LOW_CONFIDENCE: u32 = 60;
pub const FILE_PAGES: usize = 500;

const IMAGE_MIME: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/pjpeg",
    "image/webp",
    "image/bmp",
    "image/x-ms-bmp",
    "image/gif",
];
const IMAGE_EXT: &[&str] = &["png", "jpg", "jpeg", "jpe", "webp", "bmp", "dib", "gif"];

static USEFUL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]").unwrap());
static JUNK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\x{FFFD}\p{Co}]").unwrap());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Image,
    Pdf,
}

pub fn source(filename: &str, mime: &str, pdf: bool) -> Option<Source> {
    if pdf {
        return Some(Source::Pdf);
    }
    let lower = filename.to_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or_default();
    (IMAGE_MIME.contains(&mime.to_lowercase().as_str()) || IMAGE_EXT.contains(&ext))
        .then_some(Source::Image)
}

pub fn poor_text_layer(text: &str) -> bool {
    let mut useful = 0usize;
    let mut junk = 0usize;
    let mut buf = [0u8; 4];
    for ch in text.chars() {
        let one = ch.encode_utf8(&mut buf);
        if JUNK.is_match(one) {
            junk += 1;
        } else if USEFUL.is_match(one) {
            useful += 1;
        }
    }
    useful < 16 || junk * 3 > useful
}

fn u16be(b: &[u8], o: usize) -> u32 {
    (u32::from(b[o]) << 8) | u32::from(b[o + 1])
}

fn u16le(b: &[u8], o: usize) -> u32 {
    u32::from(b[o]) | (u32::from(b[o + 1]) << 8)
}

fn u32be(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn i32le(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn u24le(b: &[u8], o: usize) -> u32 {
    u32::from(b[o]) | (u32::from(b[o + 1]) << 8) | (u32::from(b[o + 2]) << 16)
}

pub fn image_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() >= 24 && b.starts_with(&[0x89, 0x50, 0x4e, 0x47]) {
        return Some((u32be(b, 16), u32be(b, 20)));
    }
    if b.len() >= 10 && b.starts_with(b"GIF") {
        return Some((u16le(b, 6), u16le(b, 8)));
    }
    if b.len() >= 26 && b.starts_with(b"BM") {
        return Some((i32le(b, 18).unsigned_abs(), i32le(b, 22).unsigned_abs()));
    }
    if b.len() >= 30 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" {
        return match &b[12..16] {
            b"VP8X" => Some((1 + u24le(b, 24), 1 + u24le(b, 27))),
            b"VP8L" => {
                let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
                Some((1 + (bits & 0x3fff), 1 + ((bits >> 14) & 0x3fff)))
            }
            b"VP8 " => Some((u16le(b, 26) & 0x3fff, u16le(b, 28) & 0x3fff)),
            _ => None,
        };
    }
    if b.len() >= 4 && b[0] == 0xff && b[1] == 0xd8 {
        let mut o = 2usize;
        while o + 9 < b.len() {
            if b[o] != 0xff {
                return None;
            }
            let marker = b[o + 1];
            if marker == 0xd8 || (0xd0..=0xd7).contains(&marker) || marker == 0x01 {
                o += 2;
                continue;
            }
            let len = u16be(b, o + 2) as usize;
            if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
                return Some((u16be(b, o + 7), u16be(b, o + 5)));
            }
            o += 2 + len;
        }
    }
    None
}

pub fn fit_scale(width: u32, height: u32, max: u64) -> f64 {
    let px = u64::from(width) * u64::from(height);
    if px <= max {
        1.0
    } else {
        (max as f64 / px as f64).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_or_garbled_pages_are_poor() {
        assert!(poor_text_layer("Invoice QX-4471"));
        assert!(!poor_text_layer("Invoice QX-4471 for Calloway Freight"));
        assert!(poor_text_layer(&format!(
            "{}{}",
            "a".repeat(20),
            "\u{E000}".repeat(7)
        )));
        assert!(!poor_text_layer(&format!(
            "{}{}",
            "a".repeat(21),
            "\u{E000}".repeat(7)
        )));
    }

    #[test]
    fn images_are_recognised_by_type_or_name() {
        assert_eq!(
            source("scan.PNG", "application/octet-stream", false),
            Some(Source::Image)
        );
        assert_eq!(source("x", "image/webp", false), Some(Source::Image));
        assert_eq!(source("photo.heic", "image/heic", false), None);
        assert_eq!(source("a.txt", "text/plain", true), Some(Source::Pdf));
    }

    #[test]
    fn headers_give_sizes() {
        let mut png = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13];
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&100_000u32.to_be_bytes());
        png.extend_from_slice(&7u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((100_000, 7)));
        let mut bmp = vec![0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&3i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-2i32).to_le_bytes());
        assert_eq!(image_size(&bmp), Some((3, 2)));
        assert_eq!(image_size(b"GIF89a"), None);
        assert_eq!(image_size(&[0xff, 0xd8, 0x00, 0x00]), None);
    }

    #[test]
    fn large_images_shrink_to_the_pixel_cap() {
        assert_eq!(fit_scale(4000, 3000, MAX_PIXELS), 1.0);
        let s = fit_scale(4800, 2800, MAX_PIXELS);
        assert!((4800.0 * s) * (2800.0 * s) <= MAX_PIXELS as f64 + 1.0);
    }
}
