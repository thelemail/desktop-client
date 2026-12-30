use icu_normalizer::ComposingNormalizerBorrowed;
use thelemail_i18n::messages as m;
use zeroize::Zeroizing;

pub const FILENAME: &str = "thelemail-recovery-phrase.pdf";

const PAGE_W: f64 = 595.28;
const PAGE_H: f64 = 841.89;
const MARGIN: f64 = 56.0;
const CONTENT_W: f64 = PAGE_W - MARGIN * 2.0;

const INK: &str = "0.071 0.078 0.055";
const MUTED: &str = "0.416 0.447 0.373";
const PINE: &str = "0.125 0.251 0.188";
const RULE: &str = "0.835 0.816 0.753";
const CELL: &str = "0.965 0.957 0.933";

const HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

const HELVETICA_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Font {
    Regular,
    Bold,
    Mono,
}

impl Font {
    fn key(self) -> &'static str {
        match self {
            Self::Regular => "F1",
            Self::Bold => "F2",
            Self::Mono => "F3",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub heading: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KitText {
    pub eyebrow: String,
    pub title: String,
    pub account_label: String,
    pub created_label: String,
    pub phrase_heading: String,
    pub sections: Vec<Section>,
    pub footer: String,
}

impl KitText {
    pub fn current() -> Self {
        let section = |heading: &str, body: &str| Section {
            heading: heading.to_owned(),
            body: body.to_owned(),
        };
        Self {
            eyebrow: m::recovery_kit_eyebrow().to_owned(),
            title: m::recovery_kit_title().to_owned(),
            account_label: m::recovery_kit_account().to_owned(),
            created_label: m::recovery_kit_created().to_owned(),
            phrase_heading: m::recovery_kit_phrase_heading().to_owned(),
            sections: vec![
                section(m::recovery_kit_what_heading(), m::recovery_kit_what_body()),
                section(m::recovery_kit_keep_heading(), m::recovery_kit_keep_body()),
                section(m::recovery_kit_new_heading(), m::recovery_kit_new_body()),
            ],
            footer: m::recovery_kit_footer().to_owned(),
        }
    }
}

pub struct KitInput<'a> {
    pub words: &'a [Zeroizing<String>],
    pub email: &'a str,
    pub created: &'a str,
    pub text: &'a KitText,
}

fn win_ansi_extra(cp: u32) -> Option<u8> {
    Some(match cp {
        0x20ac => 0x80,
        0x201a => 0x82,
        0x0192 => 0x83,
        0x201e => 0x84,
        0x2026 => 0x85,
        0x2020 => 0x86,
        0x2021 => 0x87,
        0x02c6 => 0x88,
        0x2030 => 0x89,
        0x0160 => 0x8a,
        0x2039 => 0x8b,
        0x0152 => 0x8c,
        0x017d => 0x8e,
        0x2018 => 0x91,
        0x2019 => 0x92,
        0x201c => 0x93,
        0x201d => 0x94,
        0x2022 => 0x95,
        0x2013 => 0x96,
        0x2014 => 0x97,
        0x02dc => 0x98,
        0x2122 => 0x99,
        0x0161 => 0x9a,
        0x203a => 0x9b,
        0x0153 => 0x9c,
        0x017e => 0x9e,
        0x0178 => 0x9f,
        0x202f | 0x2009 => 0x20,
        _ => return None,
    })
}

fn win_ansi(text: &str) -> Zeroizing<Vec<u8>> {
    let normalized = ComposingNormalizerBorrowed::new_nfc().normalize(text);
    let mut out = Zeroizing::new(Vec::with_capacity(normalized.len()));
    for ch in normalized.chars() {
        let cp = u32::from(ch);
        out.push(match cp {
            0x20..=0x7e | 0xa0..=0xff => cp as u8,
            _ => win_ansi_extra(cp).unwrap_or(0x3f),
        });
    }
    out
}

fn hex_string(out: &mut String, text: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('<');
    for byte in win_ansi(text).iter() {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out.push('>');
}

fn text_width(text: &str, font: Font, size: f64) -> f64 {
    let bytes = win_ansi(text);
    let table = match font {
        Font::Mono => return (bytes.len() as f64 * 600.0) * (size / 1000.0),
        Font::Regular => &HELVETICA,
        Font::Bold => &HELVETICA_BOLD,
    };
    let units: f64 = bytes
        .iter()
        .map(|&b| match b {
            0x20..=0x7e => f64::from(table[usize::from(b - 0x20)]),
            _ => 556.0,
        })
        .sum();
    units * (size / 1000.0)
}

fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn wrap(text: &str, font: Font, size: f64, max_width: f64) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(is_js_space).filter(|w| !w.is_empty()) {
        let next = if line.is_empty() {
            word.to_owned()
        } else {
            format!("{line} {word}")
        };
        if !line.is_empty() && text_width(&next, font, size) > max_width {
            lines.push(std::mem::replace(&mut line, word.to_owned()));
        } else {
            line = next;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn num(v: f64) -> String {
    let negative = v < 0.0;
    let exact = format!("{:.60}", v.abs());
    let (whole, frac) = exact.split_once('.').unwrap_or((&exact, ""));
    let digit = |i: usize| u64::from(frac.as_bytes().get(i).map_or(0, |d| d - b'0'));
    let whole: u64 = whole.parse().unwrap_or(0);
    let cents = whole * 100 + digit(0) * 10 + digit(1) + u64::from(digit(2) >= 5);
    let mut out = String::new();
    if negative && cents != 0 {
        out.push('-');
    }
    out.push_str(&(cents / 100).to_string());
    let rest = cents % 100;
    if rest != 0 {
        let frac = format!("{rest:02}");
        out.push('.');
        out.push_str(frac.trim_end_matches('0'));
    }
    out
}

struct Canvas {
    ops: Zeroizing<String>,
}

impl Canvas {
    fn op(&mut self) -> &mut String {
        if !self.ops.is_empty() {
            self.ops.push('\n');
        }
        &mut self.ops
    }

    fn text(&mut self, x: f64, y: f64, text: &str, font: Font, size: f64, color: &str) {
        let out = self.op();
        out.push_str(&format!(
            "BT {color} rg /{} {} Tf {} {} Td ",
            font.key(),
            num(size),
            num(x),
            num(y)
        ));
        hex_string(out, text);
        out.push_str(" Tj ET");
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, fill: &str, stroke: &str) {
        let line = format!(
            "{fill} rg {stroke} RG 0.75 w {} {} {} {} re B",
            num(x),
            num(y),
            num(w),
            num(h)
        );
        self.op().push_str(&line);
    }

    fn line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64) {
        let line = format!(
            "{RULE} RG 0.75 w {} {} m {} {} l S",
            num(x1),
            num(y1),
            num(x2),
            num(y2)
        );
        self.op().push_str(&line);
    }
}

fn draw_page(input: &KitInput<'_>) -> Zeroizing<String> {
    let text = input.text;
    let mut c = Canvas {
        ops: Zeroizing::new(String::new()),
    };
    let mut y = PAGE_H - MARGIN;

    c.text(
        MARGIN,
        y - 9.0,
        &text.eyebrow.to_uppercase(),
        Font::Bold,
        8.5,
        PINE,
    );
    y -= 40.0;
    c.text(MARGIN, y, &text.title, Font::Bold, 22.0, INK);
    y -= 30.0;

    let label_w = text_width(&text.account_label, Font::Regular, 10.0).max(text_width(
        &text.created_label,
        Font::Regular,
        10.0,
    ));
    c.text(MARGIN, y, &text.account_label, Font::Regular, 10.0, MUTED);
    c.text(
        MARGIN + label_w + 14.0,
        y,
        input.email,
        Font::Bold,
        10.0,
        INK,
    );
    y -= 16.0;
    c.text(MARGIN, y, &text.created_label, Font::Regular, 10.0, MUTED);
    c.text(
        MARGIN + label_w + 14.0,
        y,
        input.created,
        Font::Regular,
        10.0,
        INK,
    );
    y -= 24.0;
    c.line(MARGIN, y, PAGE_W - MARGIN, y);
    y -= 30.0;

    c.text(MARGIN, y, &text.phrase_heading, Font::Bold, 11.0, INK);
    y -= 16.0;

    let cols = if input.words.len() > 12 { 4usize } else { 3 };
    let gap = 8.0;
    let cell_w = (CONTENT_W - gap * (cols as f64 - 1.0)) / cols as f64;
    let cell_h = 34.0;
    for (i, word) in input.words.iter().enumerate() {
        let col = (i % cols) as f64;
        let row = (i / cols) as f64;
        let x = MARGIN + col * (cell_w + gap);
        let top = y - row * (cell_h + gap);
        c.rect(x, top - cell_h, cell_w, cell_h, CELL, RULE);
        let number = (i + 1).to_string();
        c.text(
            x + 22.0 - text_width(&number, Font::Regular, 8.0),
            top - cell_h / 2.0 - 3.0,
            &number,
            Font::Regular,
            8.0,
            MUTED,
        );
        c.text(
            x + 30.0,
            top - cell_h / 2.0 - 4.5,
            word,
            Font::Mono,
            13.0,
            PINE,
        );
    }
    y -= input.words.len().div_ceil(cols) as f64 * (cell_h + gap) + 22.0;

    for section in &text.sections {
        c.text(MARGIN, y, &section.heading, Font::Bold, 11.0, INK);
        y -= 16.0;
        for line in wrap(&section.body, Font::Regular, 10.0, CONTENT_W) {
            c.text(MARGIN, y, &line, Font::Regular, 10.0, INK);
            y -= 14.5;
        }
        y -= 12.0;
    }

    c.line(MARGIN, MARGIN + 18.0, PAGE_W - MARGIN, MARGIN + 18.0);
    c.text(MARGIN, MARGIN, &text.footer, Font::Regular, 8.5, MUTED);
    c.ops
}

pub fn build(input: &KitInput<'_>) -> Zeroizing<Vec<u8>> {
    let content = draw_page(input);
    let mut title = String::new();
    hex_string(&mut title, &input.text.title);
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 5 0 R /F2 6 0 R /F3 7 0 R >> >> /Contents 4 0 R >>",
        num(PAGE_W),
        num(PAGE_H)
    );
    let mut stream = Zeroizing::new(format!("<< /Length {} >>\nstream\n", content.len()));
    stream.push_str(&content);
    stream.push_str("\nendstream");
    let objects: [&str; 8] = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        &page,
        &stream,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier-Bold /Encoding /WinAnsiEncoding >>",
        &format!("<< /Title {title} >>"),
    ];
    let mut out = Zeroizing::new(String::from("%PDF-1.4\n"));
    let mut offsets = Vec::with_capacity(objects.len());
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n", i + 1));
        out.push_str(body);
        out.push_str("\nendobj\n");
    }
    let xref = out.len();
    out.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for offset in offsets {
        out.push_str(&format!("{offset:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R /Info {} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1,
        objects.len()
    ));
    Zeroizing::new(std::mem::take(&mut *out).into_bytes())
}

#[cfg(test)]
mod tests;
