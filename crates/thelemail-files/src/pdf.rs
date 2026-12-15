use std::panic::{AssertUnwindSafe, catch_unwind};

use hayro::hayro_interpret::font::{Glyph, GlyphRun, PositionedGlyph};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::kurbo::{Affine, BezPath, Rect};
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};

use crate::{Sink, State, Step, Stop};

const UNITS_PER_EM: f64 = 1000.0;

#[derive(Default)]
struct TextDevice {
    out: String,
    end: Option<(f64, f64, f64)>,
    previous_run: Vec<(u32, i64, i64)>,
    images: bool,
}

fn unicode(value: Option<BfString>) -> Option<String> {
    match value? {
        BfString::Char(c) => Some(c.to_string()),
        BfString::String(s) => Some(s),
    }
}

fn advance(glyph: &Glyph<'_>) -> Option<f64> {
    match glyph {
        Glyph::Outline(g) => g.advance_width().map(f64::from),
        Glyph::Type3(g) => g.advance_width().map(f64::from),
    }
}

impl TextDevice {
    fn glyph(&mut self, glyph: &PositionedGlyph<'_>) {
        let c = glyph.transform().as_coeffs();
        let size = (c[2] * c[2] + c[3] * c[3]).sqrt() * UNITS_PER_EM;
        let units = advance(glyph).unwrap_or(UNITS_PER_EM / 2.0);
        let (x, y) = (c[4], c[5]);
        let Some(text) = unicode(glyph.as_unicode()) else {
            return;
        };
        if let Some((ex, ey, esize)) = self.end {
            let height = size.max(esize).max(f64::EPSILON);
            if (y - ey).abs() > height * 0.5 {
                if !self.out.is_empty() && !self.out.ends_with('\n') {
                    self.out.push('\n');
                }
            } else if x - ex > height * 0.15
                && !self.out.ends_with([' ', '\n'])
                && !text.starts_with(' ')
            {
                self.out.push(' ');
            }
        }
        self.out.push_str(&text);
        self.end = Some((x + c[0] * units, y + c[1] * units, size));
    }
}

impl<'a> Device<'a> for TextDevice {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {
        self.images = true;
    }
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, _: DrawProps<'a>, _: &DrawMode) {
        let signature: Vec<(u32, i64, i64)> = run
            .glyphs()
            .iter()
            .map(|g| {
                let c = g.transform().as_coeffs();
                (g.char_code(), (c[4] * 100.0) as i64, (c[5] * 100.0) as i64)
            })
            .collect();
        if signature == self.previous_run {
            return;
        }
        for glyph in run.glyphs() {
            self.glyph(glyph);
        }
        self.previous_run = signature;
    }
}

fn page_text<'a>(pdf: &'a Pdf, index: usize, cache: &InterpreterCache<'a>) -> Option<String> {
    page_device(pdf, index, cache).map(|d| d.out)
}

pub fn page_scan<'a>(
    pdf: &'a Pdf,
    index: usize,
    cache: &InterpreterCache<'a>,
) -> Option<(String, bool)> {
    catch_unwind(AssertUnwindSafe(|| page_device(pdf, index, cache)))
        .ok()
        .flatten()
        .map(|d| (d.out, d.images))
}

fn page_device<'a>(pdf: &'a Pdf, index: usize, cache: &InterpreterCache<'a>) -> Option<TextDevice> {
    let page = pdf.pages().get(index)?;
    let mut context = Context::new(
        Affine::IDENTITY,
        Rect::new(0.0, 0.0, 1.0e6, 1.0e6),
        cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut device = TextDevice::default();
    interpret_page(page, &mut context, &mut device);
    Some(device)
}

pub(crate) fn extract(bytes: &[u8], sink: &mut Sink) -> Step {
    let pdf = match catch_unwind(AssertUnwindSafe(|| Pdf::new(bytes.to_vec()))) {
        Ok(Ok(pdf)) => pdf,
        Ok(Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected))) => {
            return Err(Stop(State::PasswordRequired));
        }
        _ => return Err(Stop(State::Malformed)),
    };
    let total = pdf.pages().len();
    if total == 0 {
        return Err(Stop(State::Malformed));
    }
    let pages = total.min(sink.limits.max_pages);
    let cache = InterpreterCache::new();
    let mut poor = false;
    for index in 0..pages {
        let text = catch_unwind(AssertUnwindSafe(|| page_text(&pdf, index, &cache)))
            .ok()
            .flatten()
            .ok_or(Stop(State::Malformed))?;
        poor = poor || crate::scan::poor_text_layer(&text);
        sink.add(&format!("page:{}", index + 1), &text)?;
    }
    sink.ocr = poor;
    if total > pages {
        return Err(Stop(State::Partial));
    }
    Ok(())
}
