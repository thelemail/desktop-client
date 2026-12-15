use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

use hayro::hayro_interpret::{InterpreterCache, InterpreterSettings};
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use thelemail_files::scan::{
    FILE_PAGES, MAX_DECODE_PIXELS, MAX_DPI, MAX_PIXELS, MIN_DPI, Source, fit_scale, image_size,
    poor_text_layer, source,
};
use thelemail_preview_proto::OcrPage;

use crate::ocr::{Engine, Gray};
use crate::render::{self, Opened};

pub enum Document {
    Image(Vec<u8>),
    Pdf(Box<Pdf>),
}

pub enum Prepared {
    Ready(Document),
    Done(OcrPage),
}

pub fn prepare(bytes: Vec<u8>, filename: &str, mime: &str) -> Prepared {
    match source(filename, mime, thelemail_files::is_pdf(&bytes)) {
        Some(Source::Pdf) => match render::open(bytes) {
            Opened::Document(pdf) => Prepared::Ready(Document::Pdf(Box::new(pdf))),
            Opened::Password => Prepared::Done(OcrPage::PasswordRequired),
            Opened::Failed => Prepared::Done(OcrPage::Malformed),
        },
        Some(Source::Image) => Prepared::Ready(Document::Image(bytes)),
        None => Prepared::Done(OcrPage::Unsupported),
    }
}

pub fn next(engine: &Engine, document: &Document, from: u32) -> OcrPage {
    match document {
        Document::Image(bytes) => image_page(engine, bytes, from),
        Document::Pdf(pdf) => pdf_page(engine, pdf, from),
    }
}

fn image_page(engine: &Engine, bytes: &[u8], from: u32) -> OcrPage {
    if from > 1 {
        return OcrPage::Done { pages: 1 };
    }
    let (gray, reduced) = match decode(bytes) {
        Ok(decoded) => decoded,
        Err(page) => return page,
    };
    match engine.read(&gray) {
        Some((text, confidence)) => OcrPage::Page {
            page: 1,
            pages: 1,
            text,
            confidence,
            reduced,
            image: true,
        },
        None => OcrPage::Malformed,
    }
}

fn luma(r: u8, g: u8, b: u8, a: u8) -> u8 {
    let alpha = f64::from(a) / 255.0;
    let l = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
    (l * alpha + 255.0 * (1.0 - alpha))
        .round()
        .clamp(0.0, 255.0) as u8
}

fn decode(bytes: &[u8]) -> Result<(Gray, bool), OcrPage> {
    let Some((w, h)) = image_size(bytes).filter(|(w, h)| *w >= 1 && *h >= 1) else {
        return Err(OcrPage::Malformed);
    };
    if u64::from(w) * u64::from(h) > MAX_DECODE_PIXELS {
        return Err(OcrPage::Limit);
    }
    let scale = fit_scale(w, h, MAX_PIXELS);
    let decoded = catch_unwind(AssertUnwindSafe(|| {
        let mut reader = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(w.max(1));
        limits.max_image_height = Some(h.max(1));
        limits.max_alloc = Some(MAX_DECODE_PIXELS * 8);
        reader.limits(limits);
        let mut decoder = reader.into_decoder().ok()?;
        let orientation = decoder.orientation().ok();
        let mut image = DynamicImage::from_decoder(decoder).ok()?;
        if let Some(orientation) = orientation {
            image.apply_orientation(orientation);
        }
        Some(image)
    }))
    .ok()
    .flatten()
    .ok_or(OcrPage::Malformed)?;
    let image = if scale < 1.0 {
        let width = ((f64::from(decoded.width()) * scale).floor() as u32).max(1);
        let height = ((f64::from(decoded.height()) * scale).floor() as u32).max(1);
        decoded.resize_exact(width, height, FilterType::CatmullRom)
    } else {
        decoded
    };
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let pixels = rgba
        .pixels()
        .map(|p| luma(p[0], p[1], p[2], p[3]))
        .collect();
    Ok((
        Gray {
            width,
            height,
            pixels,
            dpi: 300.0 * scale,
        },
        scale < 1.0,
    ))
}

fn pdf_page(engine: &Engine, pdf: &Pdf, from: u32) -> OcrPage {
    let pages = pdf.pages().len();
    let last = pages.min(FILE_PAGES);
    let cache = InterpreterCache::new();
    let render_cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    for n in (from.max(1) as usize)..=last {
        let Some((text, images)) = thelemail_files::page_scan(pdf, n - 1, &cache) else {
            return OcrPage::Malformed;
        };
        if !poor_text_layer(&text) || !images {
            continue;
        }
        let Some((gray, reduced)) = rasterize(pdf, &render_cache, &settings, n - 1) else {
            return OcrPage::Malformed;
        };
        return match engine.read(&gray) {
            Some((text, confidence)) => OcrPage::Page {
                page: n as u32,
                pages: pages as u32,
                text,
                confidence,
                reduced,
                image: false,
            },
            None => OcrPage::Malformed,
        };
    }
    OcrPage::Done {
        pages: pages as u32,
    }
}

fn rasterize<'a>(
    pdf: &'a Pdf,
    cache: &RenderCache<'a>,
    settings: &InterpreterSettings,
    index: usize,
) -> Option<(Gray, bool)> {
    catch_unwind(AssertUnwindSafe(|| {
        let page = pdf.pages().get(index)?;
        let (w, h) = page.render_dimensions();
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
            return None;
        }
        let base = f64::from(MAX_DPI) / 72.0;
        let px = f64::from(w) * base * f64::from(h) * base;
        let fit = if px <= MAX_PIXELS as f64 {
            1.0
        } else {
            (MAX_PIXELS as f64 / px).sqrt()
        };
        let scale = base * fit;
        let width = ((f64::from(w) * scale).floor() as u32).max(1);
        let height = ((f64::from(h) * scale).floor() as u32).max(1);
        let pixmap = render(
            page,
            cache,
            settings,
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: width as f32 / w,
                y_scale: height as f32 / h,
                bg_color: WHITE,
            },
        );
        let (pw, ph) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
        if pw == 0 || ph == 0 {
            return None;
        }
        let pixels = pixmap
            .data_as_u8_slice()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| luma(p[0], p[1], p[2], p[3]))
            .collect();
        let dpi = scale * 72.0;
        Some((
            Gray {
                width: pw,
                height: ph,
                pixels,
                dpi,
            },
            dpi < f64::from(MIN_DPI),
        ))
    }))
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_pixels_read_as_white() {
        assert_eq!(luma(0, 0, 0, 0), 255);
        assert_eq!(luma(0, 0, 0, 255), 0);
        assert_eq!(luma(255, 255, 255, 255), 255);
        assert_eq!(luma(255, 0, 0, 255), 76);
    }

    #[test]
    fn an_oversized_image_is_scaled_to_the_pixel_cap() {
        let mut png = Vec::new();
        DynamicImage::new_luma8(4000, 4000)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (gray, reduced) = decode(&png).ok().unwrap();
        assert!(reduced);
        assert!(u64::from(gray.width) * u64::from(gray.height) <= MAX_PIXELS);
        assert!((gray.dpi - 300.0 * fit_scale(4000, 4000, MAX_PIXELS)).abs() < 1e-9);
    }

    #[test]
    fn a_broken_image_is_malformed() {
        assert!(matches!(decode(b"not an image"), Err(OcrPage::Malformed)));
        let mut header = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        header.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
        header.extend_from_slice(&20_000u32.to_be_bytes());
        header.extend_from_slice(&20_000u32.to_be_bytes());
        assert!(matches!(decode(&header), Err(OcrPage::Limit)));
    }
}
