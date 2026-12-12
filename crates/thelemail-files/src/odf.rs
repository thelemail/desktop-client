use crate::js::trim;
use crate::ooxml::{Cell, RowChunks, cell_name};
use crate::xml::{Attrs, Visitor, attr, walk};
use crate::zip::Package;
use crate::{Chunker, Sink, State, Step, Stop};

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Text,
    Spreadsheet,
    Presentation,
}

const PARAGRAPH: &[&str] = &["p", "h"];
const MAX_REPEAT: usize = 1024;

fn kind_for(mimetype: &str) -> Option<Kind> {
    Some(match mimetype {
        "application/vnd.oasis.opendocument.text"
        | "application/vnd.oasis.opendocument.text-template" => Kind::Text,
        "application/vnd.oasis.opendocument.spreadsheet"
        | "application/vnd.oasis.opendocument.spreadsheet-template" => Kind::Spreadsheet,
        "application/vnd.oasis.opendocument.presentation"
        | "application/vnd.oasis.opendocument.presentation-template" => Kind::Presentation,
        _ => return None,
    })
}

pub(crate) fn kind_of(pkg: &mut Package<'_>, sink: &mut Sink) -> Step<Option<Kind>> {
    if !pkg.has("mimetype") {
        return Ok(None);
    }
    let Some(bytes) = pkg.read("mimetype", sink)? else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&bytes);
    Ok(kind_for(trim(&text)))
}

struct Encrypted(bool);

impl Visitor for Encrypted {
    fn open(&mut self, _: &mut Sink, name: &str, _: &Attrs) -> Step {
        if name == "encryption-data" {
            self.0 = true;
        }
        Ok(())
    }
    fn close(&mut self, _: &mut Sink, _: &str) -> Step {
        Ok(())
    }
    fn text(&mut self, _: &mut Sink, _: &str) -> Step {
        Ok(())
    }
}

fn encrypted(pkg: &mut Package<'_>, sink: &mut Sink) -> Step<bool> {
    let Some(manifest) = pkg.read("META-INF/manifest.xml", sink)? else {
        return Ok(false);
    };
    let mut found = Encrypted(false);
    walk(&manifest, sink, &mut found)?;
    Ok(found.0)
}

fn js_count(value: Option<&str>) -> usize {
    let Some(value) = value.map(trim) else {
        return 0;
    };
    match value.parse::<f64>() {
        Ok(n) if n.is_finite() && n >= 1.0 => n as usize,
        _ => 0,
    }
}

#[derive(Default)]
struct Text {
    line: String,
    depth: i64,
}

impl Text {
    fn open(&mut self, name: &str, a: &Attrs) {
        if PARAGRAPH.contains(&name) {
            self.depth += 1;
        } else if self.depth > 0 && name == "s" {
            let count = js_count(attr(a, "c", true)).clamp(1, 64);
            self.line.push_str(&" ".repeat(count));
        } else if self.depth > 0 && name == "tab" {
            self.line.push('\t');
        } else if self.depth > 0 && name == "line-break" {
            self.line.push('\n');
        }
    }

    fn close(&mut self, name: &str) -> bool {
        if !PARAGRAPH.contains(&name) {
            return false;
        }
        self.depth -= 1;
        if self.depth > 0 {
            return false;
        }
        self.line.push('\n');
        true
    }

    fn text(&mut self, text: &str) {
        if self.depth > 0 {
            self.line.push_str(text);
        }
    }

    fn take(&mut self) -> String {
        std::mem::take(&mut self.line)
    }
}

struct Writer {
    chunks: Chunker,
    text: Text,
    skip: i64,
}

impl Visitor for Writer {
    fn open(&mut self, _: &mut Sink, name: &str, a: &Attrs) -> Step {
        if name == "tracked-changes" {
            self.skip += 1;
        }
        if self.skip == 0 {
            self.text.open(name, a);
        }
        Ok(())
    }
    fn close(&mut self, sink: &mut Sink, name: &str) -> Step {
        if name == "tracked-changes" {
            self.skip -= 1;
        } else if self.skip == 0 && self.text.close(name) {
            let line = self.text.take();
            self.chunks.line(sink, &line)?;
        }
        Ok(())
    }
    fn text(&mut self, _: &mut Sink, text: &str) -> Step {
        if self.skip == 0 {
            self.text.text(text);
        }
        Ok(())
    }
}

struct OpenCell {
    repeat: usize,
}

struct Spreadsheet {
    text: Text,
    rows: Option<RowChunks>,
    row: i64,
    row_repeat: i64,
    col: usize,
    cells: Vec<Cell>,
    cell: Option<OpenCell>,
    visited: usize,
}

impl Visitor for Spreadsheet {
    fn open(&mut self, sink: &mut Sink, name: &str, a: &Attrs) -> Step {
        if name == "table" {
            let sheet = match attr(a, "name", true) {
                Some(n) => n.to_owned(),
                None => format!("Sheet{}", self.row),
            };
            sink.add(&format!("sheet:{sheet}"), &sheet)?;
            self.rows = Some(RowChunks::new(&sheet));
            self.row = 0;
        } else if name == "table-row" {
            self.row_repeat = js_count(attr(a, "number-rows-repeated", true)).max(1) as i64;
            self.row += 1;
            self.col = 0;
            self.cells.clear();
        } else if name == "table-cell" || name == "covered-table-cell" {
            let repeat = js_count(attr(a, "number-columns-repeated", true)).max(1);
            self.col += 1;
            self.cell = Some(OpenCell { repeat });
            self.text.take();
        } else if self.cell.is_some() {
            self.text.open(name, a);
        }
        Ok(())
    }

    fn close(&mut self, sink: &mut Sink, name: &str) -> Step {
        if (name == "table-cell" || name == "covered-table-cell") && self.cell.is_some() {
            let repeat = self.cell.take().map_or(1, |c| c.repeat);
            let taken = self.text.take();
            let value = trim(&taken);
            if !value.is_empty() {
                let copies = repeat.min(MAX_REPEAT);
                self.visited += copies;
                if self.visited > sink.limits.max_cells {
                    return Err(Stop(State::Partial));
                }
                for i in 0..copies {
                    self.cells.push(Cell {
                        reference: cell_name(self.col + i, self.row),
                        text: value.to_owned(),
                    });
                }
            }
            self.col += repeat - 1;
        } else if name == "table-row" {
            if !self.cells.is_empty()
                && let Some(rows) = self.rows.as_mut()
            {
                let cells = std::mem::take(&mut self.cells);
                rows.row(sink, &cells)?;
            }
            self.row += self.row_repeat - 1;
        } else if name == "table" {
            if let Some(mut rows) = self.rows.take() {
                rows.flush(sink)?;
            }
        } else if self.cell.is_some() {
            self.text.close(name);
        }
        Ok(())
    }

    fn text(&mut self, _: &mut Sink, text: &str) -> Step {
        if self.cell.is_some() {
            self.text.text(text);
        }
        Ok(())
    }
}

struct Presentation {
    text: Text,
    page: usize,
    notes: i64,
    chunks: Option<Chunker>,
    notes_chunks: Option<Chunker>,
}

impl Visitor for Presentation {
    fn open(&mut self, _: &mut Sink, name: &str, a: &Attrs) -> Step {
        if name == "page" {
            self.page += 1;
            self.chunks = Some(Chunker::new(format!("slide:{}", self.page)));
            self.notes_chunks = Some(Chunker::new(format!("notes:{}", self.page)));
        } else if name == "notes" {
            self.notes += 1;
        } else {
            self.text.open(name, a);
        }
        Ok(())
    }

    fn close(&mut self, sink: &mut Sink, name: &str) -> Step {
        if name == "page" {
            if let Some(mut c) = self.chunks.take() {
                c.flush(sink)?;
            }
            if let Some(mut c) = self.notes_chunks.take() {
                c.flush(sink)?;
            }
        } else if name == "notes" {
            self.notes -= 1;
        } else if self.text.close(name) {
            let line = self.text.take();
            let target = if self.notes > 0 {
                self.notes_chunks.as_mut()
            } else {
                self.chunks.as_mut()
            };
            if let Some(chunks) = target {
                chunks.line(sink, &line)?;
            }
        }
        Ok(())
    }

    fn text(&mut self, _: &mut Sink, text: &str) -> Step {
        self.text.text(text);
        Ok(())
    }
}

pub(crate) fn extract(pkg: &mut Package<'_>, kind: Kind, sink: &mut Sink) -> Step {
    if encrypted(pkg, sink)? {
        return Err(Stop(State::PasswordRequired));
    }
    let content = pkg
        .read("content.xml", sink)?
        .ok_or(Stop(State::Malformed))?;
    match kind {
        Kind::Text => {
            let mut writer = Writer {
                chunks: Chunker::new("body"),
                text: Text::default(),
                skip: 0,
            };
            walk(&content, sink, &mut writer)?;
            writer.chunks.flush(sink)
        }
        Kind::Spreadsheet => walk(
            &content,
            sink,
            &mut Spreadsheet {
                text: Text::default(),
                rows: None,
                row: 0,
                row_repeat: 1,
                col: 0,
                cells: Vec::new(),
                cell: None,
                visited: 0,
            },
        ),
        Kind::Presentation => walk(
            &content,
            sink,
            &mut Presentation {
                text: Text::default(),
                page: 0,
                notes: 0,
                chunks: None,
                notes_chunks: None,
            },
        ),
    }
}
