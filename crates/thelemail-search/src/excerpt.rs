use std::sync::LazyLock;

use regex::Regex;

use crate::text::{decompose_compat, is_space};
use crate::types::field;

pub const EXCERPT_CHARS: usize = 180;
const LEAD_CHARS: usize = 48;
const MAX_SPANS: usize = 32;
const PREFERENCE: [i64; 5] = [
    field::BODY,
    field::ATTACHMENT_TEXT,
    field::ATTACHMENT_NAME,
    field::QUOTED,
    field::SIGNATURE,
];

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").unwrap());
static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{M}").unwrap());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HighlightKind {
    Words,
    Prefix,
    Literal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Highlight {
    pub kind: HighlightKind,
    pub text: String,
    pub fields: Vec<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExcerptPart {
    pub field: i64,
    pub text: String,
    pub attachment_id: Option<String>,
    pub locator: Option<i64>,
    pub place: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub text: String,
    pub spans: Vec<Span>,
    pub field: Option<i64>,
    pub attachment_id: Option<String>,
    pub locator: Option<i64>,
    pub place: Option<String>,
    pub clipped_start: bool,
    pub clipped_end: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Highlighted {
    pub subject: Vec<Span>,
    pub excerpt: Option<Excerpt>,
    pub fields: Vec<i64>,
}

struct Folded {
    text: String,
    origin: Vec<usize>,
    unit_at_byte: Vec<usize>,
}

impl Folded {
    fn unit(&self, byte: usize) -> usize {
        self.unit_at_byte[byte]
    }
}

fn fold(text: &str) -> Folded {
    let mut out = String::new();
    let mut origin = Vec::new();
    let mut i = 0;
    for ch in text.chars() {
        let mut buf = [0u8; 4];
        let decomposed = decompose_compat(ch.encode_utf8(&mut buf));
        let piece = MARK.replace_all(&decomposed, "").to_lowercase();
        for _ in piece.encode_utf16() {
            origin.push(i);
        }
        out.push_str(&piece);
        i += ch.len_utf16();
    }
    origin.push(i);
    let mut unit_at_byte = vec![0; out.len() + 1];
    let mut unit = 0;
    for (byte, c) in out.char_indices() {
        unit_at_byte[byte] = unit;
        unit += c.len_utf16();
    }
    unit_at_byte[out.len()] = unit;
    Folded {
        text: out,
        origin,
        unit_at_byte,
    }
}

struct Word {
    start: usize,
    end: usize,
    token: String,
}

fn words(f: &Folded) -> Vec<Word> {
    WORD.find_iter(&f.text)
        .map(|m| Word {
            start: f.origin[f.unit(m.start())],
            end: f.origin[f.unit(m.end())],
            token: m.as_str().to_owned(),
        })
        .collect()
}

fn tokens_of(text: &str) -> Vec<String> {
    WORD.find_iter(&fold(text).text)
        .map(|m| m.as_str().to_owned())
        .collect()
}

fn find(text: &str, highlights: &[Highlight], field: i64) -> Vec<Span> {
    let relevant: Vec<&Highlight> = highlights
        .iter()
        .filter(|h| h.fields.contains(&field))
        .collect();
    if relevant.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let folded = fold(text);
    let list = words(&folded);
    let mut spans = Vec::new();
    for h in relevant {
        if h.kind == HighlightKind::Literal {
            let needle = fold(&h.text).text;
            if needle.is_empty() {
                continue;
            }
            let mut from = 0;
            while spans.len() < MAX_SPANS {
                let Some(found) = folded.text[from..].find(&needle) else {
                    break;
                };
                let at = from + found;
                let end = at + needle.len();
                spans.push(Span {
                    start: folded.origin[folded.unit(at)],
                    end: folded.origin[folded.unit(end)],
                });
                from = end;
            }
            continue;
        }
        let want = tokens_of(&h.text);
        if want.is_empty() {
            continue;
        }
        let mut i = 0;
        while i + want.len() <= list.len() && spans.len() < MAX_SPANS {
            let ok = want.iter().enumerate().all(|(j, t)| {
                let w = &list[i + j].token;
                if h.kind == HighlightKind::Prefix && j == want.len() - 1 {
                    w.starts_with(t.as_str())
                } else {
                    w == t
                }
            });
            if ok {
                spans.push(Span {
                    start: list[i].start,
                    end: list[i + want.len() - 1].end,
                });
            }
            i += 1;
        }
    }
    merge(spans)
}

fn merge(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut out: Vec<Span> = Vec::new();
    for s in spans {
        match out.last_mut() {
            Some(last) if s.start <= last.end => last.end = last.end.max(s.end),
            _ => out.push(s),
        }
    }
    out
}

fn unit_is_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(is_space)
}

fn boundary(text: &[u16], at: usize, forward: bool) -> usize {
    if at == 0 {
        return 0;
    }
    if at >= text.len() {
        return text.len();
    }
    for k in 0..16usize {
        let i = if forward { at + k } else { at.wrapping_sub(k) };
        if !forward && k > at {
            break;
        }
        if i == 0 || i >= text.len() {
            break;
        }
        if unit_is_space(text[i]) {
            return if forward { i } else { i + 1 };
        }
    }
    at
}

fn flatten(text: &str) -> Vec<u16> {
    let mut out = Vec::new();
    let mut in_space = false;
    for c in text.chars() {
        if is_space(c) {
            if !in_space {
                out.push(u16::from(b' '));
            }
            in_space = true;
        } else {
            let mut buf = [0u16; 2];
            out.extend_from_slice(c.encode_utf16(&mut buf));
            in_space = false;
        }
    }
    out
}

fn shift_for_whitespace(text: &[u16], spans: &[Span]) -> Vec<Span> {
    let mut map = Vec::with_capacity(text.len() + 1);
    let mut j = 0;
    let mut in_space = false;
    for &unit in text {
        let space = unit_is_space(unit);
        map.push(j);
        if !space || !in_space {
            j += 1;
        }
        in_space = space;
    }
    map.push(j);
    spans
        .iter()
        .map(|s| Span {
            start: map[s.start],
            end: (map[s.start] + 1).max(map[s.end - 1] + 1),
        })
        .collect()
}

struct Clipped {
    text: String,
    spans: Vec<Span>,
    clipped_start: bool,
    clipped_end: bool,
}

fn clip(text: &str, spans: &[Span]) -> Clipped {
    let original: Vec<u16> = text.encode_utf16().collect();
    let flat = flatten(text);
    let shifted = shift_for_whitespace(&original, spans);
    if flat.len() <= EXCERPT_CHARS {
        return Clipped {
            text: String::from_utf16_lossy(&flat),
            spans: shifted,
            clipped_start: false,
            clipped_end: false,
        };
    }
    let first = shifted.first().map_or(0, |s| s.start);
    let mut start = boundary(&flat, first.saturating_sub(LEAD_CHARS), true);
    if start > first {
        start = first.saturating_sub(LEAD_CHARS);
    }
    let mut end = boundary(&flat, flat.len().min(start + EXCERPT_CHARS), false);
    if end <= first {
        end = flat.len().min(start + EXCERPT_CHARS);
    }
    let inside = shifted
        .iter()
        .filter(|s| s.end > start && s.start < end)
        .map(|s| Span {
            start: s.start.max(start) - start,
            end: s.end.min(end) - start,
        })
        .collect();
    Clipped {
        text: String::from_utf16_lossy(&flat[start..end]),
        spans: inside,
        clipped_start: start > 0,
        clipped_end: end < flat.len(),
    }
}

pub fn highlight(
    subject: Option<&str>,
    parts: &[ExcerptPart],
    highlights: &[Highlight],
) -> Highlighted {
    let mut fields = Vec::new();
    let subject_spans = subject
        .map(|s| find(s, highlights, field::SUBJECT))
        .unwrap_or_default();
    if !subject_spans.is_empty() {
        fields.push(field::SUBJECT);
    }
    let mut best: Option<(&ExcerptPart, Vec<Span>, usize)> = None;
    for part in parts {
        if part.field == field::SUBJECT {
            continue;
        }
        let spans = find(&part.text, highlights, part.field);
        if spans.is_empty() {
            continue;
        }
        if !fields.contains(&part.field) {
            fields.push(part.field);
        }
        let Some(rank) = PREFERENCE.iter().position(|f| *f == part.field) else {
            continue;
        };
        let better = match &best {
            None => true,
            Some((_, b, r)) => rank < *r || (rank == *r && spans.len() > b.len()),
        };
        if better {
            best = Some((part, spans, rank));
        }
    }
    let excerpt = match best {
        Some((part, spans, _)) => {
            let c = clip(&part.text, &spans);
            Some(Excerpt {
                text: c.text,
                spans: c.spans,
                field: Some(part.field),
                attachment_id: part.attachment_id.clone(),
                locator: part.locator,
                place: part.place.clone(),
                clipped_start: c.clipped_start,
                clipped_end: c.clipped_end,
            })
        }
        None => parts
            .iter()
            .find(|p| p.field == field::BODY && !crate::text::trim(&p.text).is_empty())
            .map(|body| {
                let c = clip(&body.text, &[]);
                Excerpt {
                    text: c.text,
                    spans: c.spans,
                    field: None,
                    attachment_id: None,
                    locator: None,
                    place: None,
                    clipped_start: c.clipped_start,
                    clipped_end: c.clipped_end,
                }
            }),
    };
    fields.sort_unstable();
    Highlighted {
        subject: subject_spans,
        excerpt,
        fields,
    }
}
