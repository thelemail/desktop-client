pub mod html;
pub mod js;

mod odf;
mod ooxml;
mod pdf;
pub mod scan;

pub use pdf::page_scan;
mod text;
mod xml;
mod zip;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::js::{is_space, trim, utf16_len, utf16_prefix};

const MIB: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub max_input: usize,
    pub max_expanded: usize,
    pub max_entries: usize,
    pub max_ratio: usize,
    pub max_depth: usize,
    pub max_node: usize,
    pub max_text: usize,
    pub max_cells: usize,
    pub max_pages: usize,
    pub max_part: usize,
}

pub const LIMITS: Limits = Limits {
    max_input: 25 * MIB,
    max_expanded: 100 * MIB,
    max_entries: 2000,
    max_ratio: 100,
    max_depth: 64,
    max_node: MIB,
    max_text: 8 * MIB,
    max_cells: 1_000_000,
    max_pages: 500,
    max_part: 4096,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Complete,
    Partial,
    PasswordRequired,
    Unsupported,
    Malformed,
}

pub mod warning {
    pub const CHARSET: u32 = 1 << 0;
    pub const REPLACEMENT: u32 = 1 << 1;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub place: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileText {
    pub state: State,
    pub parts: Vec<Part>,
    pub warnings: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ocr: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stop(pub State);

pub(crate) type Step<T = ()> = Result<T, Stop>;

pub(crate) struct Sink {
    pub limits: Limits,
    pub parts: Vec<Part>,
    pub warnings: u32,
    pub ocr: bool,
    size: usize,
}

fn tidy(raw: &str) -> String {
    let mut flat = String::with_capacity(raw.len());
    let mut run = false;
    for c in raw.chars() {
        if matches!(c, ' ' | '\t' | '\u{0C}' | '\u{0B}' | '\u{A0}') {
            if !run {
                flat.push(' ');
            }
            run = true;
        } else {
            flat.push(c);
            run = false;
        }
    }
    let mut out = String::with_capacity(flat.len());
    let mut spaces = String::new();
    for c in flat.chars() {
        if is_space(c) {
            spaces.push(c);
            continue;
        }
        if spaces.contains('\n') {
            out.push('\n');
        } else {
            out.push_str(&spaces);
        }
        spaces.clear();
        out.push(c);
    }
    if spaces.contains('\n') {
        out.push('\n');
    } else {
        out.push_str(&spaces);
    }
    trim(&out).to_owned()
}

impl Sink {
    fn new(limits: Limits) -> Self {
        Self {
            limits,
            parts: Vec::new(),
            warnings: 0,
            ocr: false,
            size: 0,
        }
    }

    pub fn add(&mut self, place: &str, raw: &str) -> Step {
        let text = tidy(raw);
        if text.is_empty() {
            return Ok(());
        }
        if text.contains('\u{FFFD}') {
            self.warnings |= warning::REPLACEMENT;
        }
        let room = self.limits.max_text.saturating_sub(self.size);
        let len = utf16_len(&text);
        if len > room {
            if room > 0 {
                self.parts.push(Part {
                    place: place.to_owned(),
                    text: utf16_prefix(&text, room).to_owned(),
                });
            }
            self.size = self.limits.max_text;
            return Err(Stop(State::Partial));
        }
        self.size += len;
        self.parts.push(Part {
            place: place.to_owned(),
            text,
        });
        Ok(())
    }

    fn result(self, state: State) -> FileText {
        FileText {
            state,
            parts: self.parts,
            warnings: self.warnings,
            ocr: self.ocr,
        }
    }
}

pub(crate) struct Chunker {
    place: String,
    buffer: Vec<String>,
    length: usize,
}

impl Chunker {
    pub fn new(place: impl Into<String>) -> Self {
        Self {
            place: place.into(),
            buffer: Vec::new(),
            length: 0,
        }
    }

    pub fn line(&mut self, sink: &mut Sink, text: &str) -> Step {
        if trim(text).is_empty() {
            return Ok(());
        }
        let len = utf16_len(text);
        if self.length > 0 && self.length + len > sink.limits.max_part {
            self.flush(sink)?;
        }
        self.buffer.push(text.to_owned());
        self.length += len + 1;
        Ok(())
    }

    pub fn flush(&mut self, sink: &mut Sink) -> Step {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.buffer).join("\n");
        self.length = 0;
        sink.add(&self.place, &text)
    }
}

const TEXT_EXT: &[&str] = &[
    "txt", "text", "md", "markdown", "csv", "tsv", "tab", "json", "jsonl", "ndjson", "xml", "log",
    "ini", "cfg", "conf", "yaml", "yml", "toml", "eml", "ics", "vcf", "rtf", "tex", "srt", "vtt",
    "sql", "sh", "bash", "zsh", "ps1", "bat", "js", "mjs", "cjs", "ts", "tsx", "jsx", "py", "rb",
    "go", "rs", "java", "kt", "swift", "c", "h", "cc", "cpp", "hpp", "cs", "php", "pl", "lua", "r",
    "scala", "dart", "css", "scss", "less", "svelte", "vue", "diff", "patch",
];
const HTML_EXT: &[&str] = &["html", "htm", "xhtml"];
const OOXML_EXT: &[&str] = &[
    "docx", "docm", "dotx", "dotm", "xlsx", "xlsm", "xltx", "xltm", "pptx", "pptm", "potx", "potm",
    "ppsx", "ppsm",
];
const OLE: [u8; 8] = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];

static TEXT_MIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(text/(plain|markdown|x-markdown|csv|tab-separated-values|xml|calendar|vcard|x-[a-z0-9.+-]+)|application/(json|xml|ld\+json|x-ndjson|[a-z0-9.-]+\+(json|xml)))$").unwrap()
});
static CHARSET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)charset\s*=\s*"?([A-Za-z0-9._:-]+)"#).unwrap());

fn ext_of(filename: &str) -> String {
    filename
        .rfind('.')
        .map(|i| filename[i + 1..].to_lowercase())
        .unwrap_or_default()
}

fn charset_of(mime: &str) -> Option<String> {
    CHARSET.captures(mime).map(|c| c[1].to_owned())
}

pub fn is_pdf(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(1024)]
        .windows(5)
        .any(|w| w == b"%PDF-")
}

fn package(bytes: &[u8], sink: &mut Sink) -> Step {
    let mut pkg = zip::Package::open(bytes, sink)?;
    if let Some(kind) = ooxml::kind_of(&pkg) {
        return ooxml::extract(&mut pkg, kind, sink);
    }
    if let Some(kind) = odf::kind_of(&mut pkg, sink)? {
        return odf::extract(&mut pkg, kind, sink);
    }
    Err(Stop(State::Unsupported))
}

fn dispatch(bytes: &[u8], filename: &str, mime: &str, sink: &mut Sink) -> Step {
    let mime = mime.to_lowercase();
    let kind = trim(mime.split(';').next().unwrap_or_default());
    let ext = ext_of(filename);
    if bytes.len() > sink.limits.max_input {
        return Err(Stop(State::Partial));
    }
    if is_pdf(bytes) {
        return pdf::extract(bytes, sink);
    }
    if zip::is_zip(bytes) {
        return package(bytes, sink);
    }
    if bytes.starts_with(&OLE) {
        return Err(Stop(if OOXML_EXT.contains(&ext.as_str()) {
            State::PasswordRequired
        } else {
            State::Unsupported
        }));
    }
    let charset = charset_of(&mime);
    if kind == "text/html" || kind == "application/xhtml+xml" || HTML_EXT.contains(&ext.as_str()) {
        return text::extract_html(bytes, charset.as_deref(), sink);
    }
    if TEXT_MIME.is_match(kind) || TEXT_EXT.contains(&ext.as_str()) {
        return text::extract_plain(bytes, charset.as_deref(), sink);
    }
    sink.ocr = scan::source(filename, kind, false) == Some(scan::Source::Image)
        && scan::image_size(bytes).is_some();
    Err(Stop(State::Unsupported))
}

pub fn extract_file(bytes: &[u8], filename: &str, mime: &str, limits: Limits) -> FileText {
    let mut sink = Sink::new(limits);
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        dispatch(bytes, filename, mime, &mut sink)
    }));
    match outcome {
        Ok(Ok(())) => sink.result(State::Complete),
        Ok(Err(Stop(state))) => sink.result(state),
        Err(_) => sink.result(State::Malformed),
    }
}
