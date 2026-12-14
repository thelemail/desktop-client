use std::collections::HashMap;

use crate::js::{trim, utf16_len};
use crate::xml::{Attrs, Visitor, attr, walk};
use crate::zip::Package;
use crate::{Chunker, Sink, State, Step, Stop};

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Docx,
    Xlsx,
    Pptx,
}

struct Rel {
    id: String,
    kind: String,
    target: String,
}

fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..=i])
}

fn resolve(base: &str, target: &str) -> String {
    let joined = match target.strip_prefix('/') {
        Some(rest) => rest.to_owned(),
        None => format!("{}{target}", dir_of(base)),
    };
    let mut out: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        if part == ".." {
            out.pop();
        } else if !part.is_empty() && part != "." {
            out.push(part);
        }
    }
    out.join("/")
}

fn rels_path(part: &str) -> String {
    let dir = dir_of(part);
    format!("{dir}_rels/{}.rels", &part[dir.len()..])
}

struct Collect<F: FnMut(&str, &Attrs) -> Step>(F);

impl<F: FnMut(&str, &Attrs) -> Step> Visitor for Collect<F> {
    fn open(&mut self, _: &mut Sink, name: &str, attrs: &Attrs) -> Step {
        (self.0)(name, attrs)
    }
    fn close(&mut self, _: &mut Sink, _: &str) -> Step {
        Ok(())
    }
    fn text(&mut self, _: &mut Sink, _: &str) -> Step {
        Ok(())
    }
}

fn rels(pkg: &mut Package<'_>, sink: &mut Sink, part: &str) -> Step<Vec<Rel>> {
    let Some(bytes) = pkg.read(&rels_path(part), sink)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    walk(
        &bytes,
        sink,
        &mut Collect(|name: &str, a: &Attrs| {
            if name != "Relationship" {
                return Ok(());
            }
            let (Some(id), Some(target)) = (attr(a, "Id", false), attr(a, "Target", false)) else {
                return Ok(());
            };
            if id.is_empty() || target.is_empty() {
                return Ok(());
            }
            if attr(a, "TargetMode", false)
                .unwrap_or_default()
                .to_lowercase()
                == "external"
            {
                return Ok(());
            }
            out.push(Rel {
                id: id.to_owned(),
                kind: attr(a, "Type", false).unwrap_or_default().to_owned(),
                target: resolve(part, target),
            });
            Ok(())
        }),
    )?;
    Ok(out)
}

fn typed<'r>(list: &'r [Rel], suffix: &str) -> Vec<&'r Rel> {
    let suffix = format!("/{suffix}");
    list.iter().filter(|r| r.kind.ends_with(&suffix)).collect()
}

pub(crate) fn kind_of(pkg: &Package<'_>) -> Option<Kind> {
    if pkg.has("word/document.xml") {
        Some(Kind::Docx)
    } else if pkg.has("xl/workbook.xml") {
        Some(Kind::Xlsx)
    } else if pkg.has("ppt/presentation.xml") {
        Some(Kind::Pptx)
    } else {
        None
    }
}

fn main_part(pkg: &mut Package<'_>, sink: &mut Sink, fallback: &str) -> Step<String> {
    let root = rels(pkg, sink, "")?;
    match typed(&root, "officeDocument").first() {
        Some(r) if pkg.has(&r.target) => Ok(r.target.clone()),
        _ => Ok(fallback.to_owned()),
    }
}

struct Paragraphs<'s> {
    chunks: Chunker,
    line: String,
    in_text: i64,
    skipping: i64,
    text_tags: &'s [&'s str],
    para_tags: &'s [&'s str],
    skip: &'s [&'s str],
}

impl Visitor for Paragraphs<'_> {
    fn open(&mut self, _: &mut Sink, name: &str, _: &Attrs) -> Step {
        if self.skip.contains(&name) {
            self.skipping += 1;
        } else if self.text_tags.contains(&name) {
            self.in_text += 1;
        } else if self.skipping == 0 && (name == "tab" || name == "ptab") {
            self.line.push('\t');
        } else if self.skipping == 0 && (name == "br" || name == "cr") {
            self.line.push('\n');
        }
        Ok(())
    }

    fn close(&mut self, sink: &mut Sink, name: &str) -> Step {
        if self.skip.contains(&name) {
            self.skipping -= 1;
        } else if self.text_tags.contains(&name) {
            self.in_text -= 1;
        } else if self.para_tags.contains(&name) && self.skipping == 0 {
            let line = std::mem::take(&mut self.line);
            self.chunks.line(sink, &line)?;
        }
        Ok(())
    }

    fn text(&mut self, _: &mut Sink, text: &str) -> Step {
        if self.in_text > 0 && self.skipping == 0 {
            self.line.push_str(text);
        }
        Ok(())
    }
}

fn paragraphs(
    bytes: &[u8],
    sink: &mut Sink,
    place: &str,
    text_tags: &[&str],
    para_tags: &[&str],
    skip: &[&str],
) -> Step {
    let mut p = Paragraphs {
        chunks: Chunker::new(place),
        line: String::new(),
        in_text: 0,
        skipping: 0,
        text_tags,
        para_tags,
        skip,
    };
    walk(bytes, sink, &mut p)?;
    let line = std::mem::take(&mut p.line);
    p.chunks.line(sink, &line)?;
    p.chunks.flush(sink)
}

const DOCX_TEXT: &[&str] = &["t"];
const DOCX_PARA: &[&str] = &["p"];
const DOCX_SKIP: &[&str] = &["instrText", "delText", "delInstrText"];

fn docx(pkg: &mut Package<'_>, sink: &mut Sink) -> Step {
    let main = main_part(pkg, sink, "word/document.xml")?;
    let related = rels(pkg, sink, &main)?;
    let body = pkg.read(&main, sink)?.ok_or(Stop(State::Malformed))?;
    paragraphs(&body, sink, "body", DOCX_TEXT, DOCX_PARA, DOCX_SKIP)?;
    let mut extra: Vec<(String, String)> = Vec::new();
    for (i, r) in typed(&related, "header").into_iter().enumerate() {
        extra.push((r.target.clone(), format!("header:{}", i + 1)));
    }
    for (i, r) in typed(&related, "footer").into_iter().enumerate() {
        extra.push((r.target.clone(), format!("footer:{}", i + 1)));
    }
    for (kind, place) in [
        ("footnotes", "footnotes"),
        ("endnotes", "endnotes"),
        ("comments", "comments"),
    ] {
        for r in typed(&related, kind) {
            extra.push((r.target.clone(), place.to_owned()));
        }
    }
    for (path, place) in extra {
        if let Some(bytes) = pkg.read(&path, sink)? {
            paragraphs(&bytes, sink, &place, DOCX_TEXT, DOCX_PARA, DOCX_SKIP)?;
        }
    }
    Ok(())
}

fn column(reference: &str) -> usize {
    let mut n = 0usize;
    for c in reference.chars() {
        if !c.is_ascii_uppercase() {
            break;
        }
        n = n * 26 + (c as usize - 64);
    }
    n
}

pub(crate) fn cell_name(col: usize, row: i64) -> String {
    let mut name = Vec::new();
    let mut n = col;
    while n > 0 {
        name.push((b'A' + ((n - 1) % 26) as u8) as char);
        n = (n - 1) / 26;
    }
    name.reverse();
    format!("{}{row}", name.into_iter().collect::<String>())
}

fn sheet_place(sheet: &str, from: &str, to: &str) -> String {
    if from == to {
        format!("{sheet}!{from}")
    } else {
        format!("{sheet}!{from}:{to}")
    }
}

pub(crate) struct RowChunks {
    sheet: String,
    lines: Vec<String>,
    length: usize,
    first: String,
    last: String,
}

pub(crate) struct Cell {
    pub reference: String,
    pub text: String,
}

impl RowChunks {
    pub fn new(sheet: &str) -> Self {
        Self {
            sheet: sheet.to_owned(),
            lines: Vec::new(),
            length: 0,
            first: String::new(),
            last: String::new(),
        }
    }

    pub fn row(&mut self, sink: &mut Sink, cells: &[Cell]) -> Step {
        let values: Vec<&Cell> = cells.iter().filter(|c| !trim(&c.text).is_empty()).collect();
        let (Some(first), Some(last)) = (values.first(), values.last()) else {
            return Ok(());
        };
        let line = values
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join("\t");
        let len = utf16_len(&line);
        if self.length > 0 && self.length + len > sink.limits.max_part {
            self.flush(sink)?;
        }
        if self.lines.is_empty() {
            self.first = first.reference.clone();
        }
        self.last = last.reference.clone();
        self.lines.push(line);
        self.length += len + 1;
        Ok(())
    }

    pub fn flush(&mut self, sink: &mut Sink) -> Step {
        if self.lines.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.lines).join("\n");
        self.length = 0;
        sink.add(&sheet_place(&self.sheet, &self.first, &self.last), &text)
    }
}

#[derive(Default)]
struct Shared {
    out: Vec<String>,
    current: String,
    in_item: bool,
    in_text: i64,
    phonetic: i64,
}

impl Visitor for Shared {
    fn open(&mut self, _: &mut Sink, name: &str, _: &Attrs) -> Step {
        match name {
            "si" => {
                self.in_item = true;
                self.current.clear();
            }
            "rPh" => self.phonetic += 1,
            "t" => self.in_text += 1,
            _ => {}
        }
        Ok(())
    }
    fn close(&mut self, _: &mut Sink, name: &str) -> Step {
        match name {
            "si" => {
                self.out.push(std::mem::take(&mut self.current));
                self.in_item = false;
            }
            "rPh" => self.phonetic -= 1,
            "t" => self.in_text -= 1,
            _ => {}
        }
        Ok(())
    }
    fn text(&mut self, _: &mut Sink, text: &str) -> Step {
        if self.in_item && self.in_text > 0 && self.phonetic == 0 {
            self.current.push_str(text);
        }
        Ok(())
    }
}

fn shared_strings(pkg: &mut Package<'_>, sink: &mut Sink, path: Option<&str>) -> Step<Vec<String>> {
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    let Some(bytes) = pkg.read(path, sink)? else {
        return Ok(Vec::new());
    };
    let mut shared = Shared::default();
    walk(&bytes, sink, &mut shared)?;
    Ok(shared.out)
}

#[derive(PartialEq)]
enum Target {
    None,
    Value,
    Inline,
}

struct OpenCell {
    reference: String,
    kind: String,
}

struct Sheet<'a> {
    rows: RowChunks,
    strings: &'a [String],
    cells_seen: &'a mut usize,
    cells: Vec<Cell>,
    row_index: i64,
    cell: Option<OpenCell>,
    value: String,
    target: Target,
    in_t: i64,
    next_col: usize,
}

fn valid_ref(r: &str) -> bool {
    let letters = r.chars().take_while(char::is_ascii_uppercase).count();
    letters > 0 && letters < r.len() && r[letters..].chars().all(|c| c.is_ascii_digit())
}

fn js_number(text: Option<&str>) -> Option<f64> {
    let text = trim(text?);
    if text.is_empty() {
        return Some(0.0);
    }
    text.parse::<f64>().ok().filter(|n| n.is_finite())
}

impl Visitor for Sheet<'_> {
    fn open(&mut self, sink: &mut Sink, name: &str, a: &Attrs) -> Step {
        if name == "row" {
            self.row_index = match js_number(attr(a, "r", false)) {
                Some(n) if n != 0.0 => n as i64,
                _ => self.row_index + 1,
            };
            self.cells.clear();
            self.next_col = 1;
        } else if name == "c" {
            *self.cells_seen += 1;
            if *self.cells_seen > sink.limits.max_cells {
                return Err(Stop(State::Partial));
            }
            let reference = match attr(a, "r", false) {
                Some(r) if valid_ref(r) => r.to_owned(),
                _ => cell_name(self.next_col, self.row_index),
            };
            self.next_col = column(&reference) + 1;
            self.cell = Some(OpenCell {
                reference,
                kind: attr(a, "t", false).unwrap_or("n").to_owned(),
            });
            self.value.clear();
            self.target = Target::None;
        } else if self.cell.is_some() && name == "v" {
            self.target = Target::Value;
        } else if self.cell.is_some() && name == "is" {
            self.target = Target::Inline;
        } else if self.cell.is_some() && self.target == Target::Inline && name == "t" {
            self.in_t += 1;
        }
        Ok(())
    }

    fn close(&mut self, sink: &mut Sink, name: &str) -> Step {
        if name == "c" && self.cell.is_some() {
            let cell = self.cell.take().unwrap_or(OpenCell {
                reference: String::new(),
                kind: String::new(),
            });
            let text = match cell.kind.as_str() {
                "s" => js_number(Some(&self.value))
                    .filter(|n| n.fract() == 0.0 && *n >= 0.0)
                    .and_then(|n| self.strings.get(n as usize))
                    .cloned()
                    .unwrap_or_default(),
                "inlineStr" | "str" | "n" | "d" => self.value.clone(),
                _ => String::new(),
            };
            self.cells.push(Cell {
                reference: cell.reference,
                text,
            });
        } else if name == "row" {
            let cells = std::mem::take(&mut self.cells);
            self.rows.row(sink, &cells)?;
        } else if name == "v" || name == "is" {
            self.target = Target::None;
        } else if name == "t" && self.in_t > 0 {
            self.in_t -= 1;
        }
        Ok(())
    }

    fn text(&mut self, _: &mut Sink, text: &str) -> Step {
        if self.cell.is_none() {
            return Ok(());
        }
        if self.target == Target::Value || (self.target == Target::Inline && self.in_t > 0) {
            self.value.push_str(text);
        }
        Ok(())
    }
}

fn sheet_cells(
    bytes: &[u8],
    sink: &mut Sink,
    sheet: &str,
    strings: &[String],
    cells_seen: &mut usize,
) -> Step {
    let mut visitor = Sheet {
        rows: RowChunks::new(sheet),
        strings,
        cells_seen,
        cells: Vec::new(),
        row_index: 0,
        cell: None,
        value: String::new(),
        target: Target::None,
        in_t: 0,
        next_col: 1,
    };
    walk(bytes, sink, &mut visitor)?;
    visitor.rows.flush(sink)
}

fn xlsx(pkg: &mut Package<'_>, sink: &mut Sink) -> Step {
    let main = main_part(pkg, sink, "xl/workbook.xml")?;
    let related = rels(pkg, sink, &main)?;
    let by_id: HashMap<&str, &Rel> = related.iter().map(|r| (r.id.as_str(), r)).collect();
    let shared_path = typed(&related, "sharedStrings")
        .first()
        .map(|r| r.target.clone());
    let strings = shared_strings(pkg, sink, shared_path.as_deref())?;
    let workbook = pkg.read(&main, sink)?.ok_or(Stop(State::Malformed))?;
    let mut sheets: Vec<(String, String)> = Vec::new();
    walk(
        &workbook,
        sink,
        &mut Collect(|name: &str, a: &Attrs| {
            if name != "sheet" {
                return Ok(());
            }
            if let Some(rel) = by_id.get(attr(a, "id", true).unwrap_or_default()) {
                let name = match attr(a, "name", false) {
                    Some(n) => n.to_owned(),
                    None => format!("Sheet{}", sheets.len() + 1),
                };
                sheets.push((name, rel.target.clone()));
            }
            Ok(())
        }),
    )?;
    let mut cells_seen = 0usize;
    for (name, target) in sheets {
        sink.add(&format!("sheet:{name}"), &name)?;
        if let Some(bytes) = pkg.read(&target, sink)? {
            sheet_cells(&bytes, sink, &name, &strings, &mut cells_seen)?;
        }
        let sheet_rels = rels(pkg, sink, &target)?;
        for c in typed(&sheet_rels, "comments") {
            if let Some(comments) = pkg.read(&c.target, sink)? {
                paragraphs(
                    &comments,
                    sink,
                    &format!("{name}!comments"),
                    DOCX_TEXT,
                    &["comment"],
                    &["rPh"],
                )?;
            }
        }
    }
    Ok(())
}

const DRAWING_TEXT: &[&str] = &["t"];
const DRAWING_PARA: &[&str] = &["p"];

fn pptx(pkg: &mut Package<'_>, sink: &mut Sink) -> Step {
    let main = main_part(pkg, sink, "ppt/presentation.xml")?;
    let related = rels(pkg, sink, &main)?;
    let by_id: HashMap<&str, &Rel> = related.iter().map(|r| (r.id.as_str(), r)).collect();
    let presentation = pkg.read(&main, sink)?.ok_or(Stop(State::Malformed))?;
    let mut slides: Vec<String> = Vec::new();
    walk(
        &presentation,
        sink,
        &mut Collect(|name: &str, a: &Attrs| {
            if name == "sldId"
                && let Some(rel) = by_id.get(attr(a, "id", true).unwrap_or_default())
            {
                slides.push(rel.target.clone());
            }
            Ok(())
        }),
    )?;
    for (i, slide) in slides.iter().enumerate() {
        let n = i + 1;
        let Some(bytes) = pkg.read(slide, sink)? else {
            continue;
        };
        paragraphs(
            &bytes,
            sink,
            &format!("slide:{n}"),
            DRAWING_TEXT,
            DRAWING_PARA,
            &[],
        )?;
        let slide_rels = rels(pkg, sink, slide)?;
        for r in typed(&slide_rels, "notesSlide") {
            if let Some(notes) = pkg.read(&r.target, sink)? {
                paragraphs(
                    &notes,
                    sink,
                    &format!("notes:{n}"),
                    DRAWING_TEXT,
                    DRAWING_PARA,
                    &["sldNum"],
                )?;
            }
        }
        for r in typed(&slide_rels, "comments") {
            if let Some(comments) = pkg.read(&r.target, sink)? {
                paragraphs(
                    &comments,
                    sink,
                    &format!("comments:{n}"),
                    &["text"],
                    &["cm"],
                    &[],
                )?;
            }
        }
    }
    Ok(())
}

pub(crate) fn extract(pkg: &mut Package<'_>, kind: Kind, sink: &mut Sink) -> Step {
    match kind {
        Kind::Docx => docx(pkg, sink),
        Kind::Xlsx => xlsx(pkg, sink),
        Kind::Pptx => pptx(pkg, sink),
    }
}
