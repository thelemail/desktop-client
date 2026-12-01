use std::panic::{AssertUnwindSafe, catch_unwind};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use thelemail_preview_proto::{MAX_PAGES, fit_pixels};

pub enum Opened {
    Document(Pdf),
    Password,
    Failed,
}

pub fn open(bytes: Vec<u8>) -> Opened {
    match catch_unwind(AssertUnwindSafe(|| Pdf::new(bytes))) {
        Ok(Ok(pdf)) => Opened::Document(pdf),
        Ok(Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected))) => Opened::Password,
        _ => Opened::Failed,
    }
}

pub fn sizes(pdf: &Pdf) -> Option<Vec<(f32, f32)>> {
    catch_unwind(AssertUnwindSafe(|| {
        let pages = pdf.pages();
        if pages.is_empty() {
            return None;
        }
        Some(
            pages
                .iter()
                .take(MAX_PAGES)
                .map(|p| {
                    let (w, h) = p.render_dimensions();
                    if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
                        (w, h)
                    } else {
                        (612.0, 792.0)
                    }
                })
                .collect(),
        )
    }))
    .ok()
    .flatten()
}

pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

pub fn page<'a>(
    pdf: &'a Pdf,
    cache: &RenderCache<'a>,
    settings: &InterpreterSettings,
    index: usize,
    scale: f32,
) -> Option<Bitmap> {
    catch_unwind(AssertUnwindSafe(|| {
        let page = pdf.pages().get(index)?;
        let (w, h) = page.render_dimensions();
        let (width, height) = fit_pixels(w, h, scale)?;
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
        let mut bgra = pixmap.data_as_u8_slice().to_vec();
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        Some(Bitmap {
            width: pw,
            height: ph,
            bgra,
        })
    }))
    .ok()
    .flatten()
}
