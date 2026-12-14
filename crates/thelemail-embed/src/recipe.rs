use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::text::{JS_SPACE, Utf16Cursor, is_js_space, js_trim_is_empty};

pub const FIELD_BODY: u8 = 3;
pub const FIELD_QUOTED: u8 = 4;
pub const FIELD_ATTACHMENT_TEXT: u8 = 6;
pub const FIELD_SIGNATURE: u8 = 8;

pub struct Recipe {
    pub version: u32,
    pub prefix: &'static str,
    pub query_prefix: &'static str,
    pub context: usize,
    pub content: usize,
    pub overlap: usize,
    pub total: usize,
    pub max_passages: usize,
    pub fields: [u8; 4],
}

pub const RECIPE: Recipe = Recipe {
    version: 1,
    prefix: "passage:",
    query_prefix: "query:",
    context: 48,
    content: 384,
    overlap: 48,
    total: 512,
    max_passages: 1024,
    fields: [
        FIELD_BODY,
        FIELD_QUOTED,
        FIELD_SIGNATURE,
        FIELD_ATTACHMENT_TEXT,
    ],
};

static PARAGRAPH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"\n[ \t\r\x0C\x0B]*\n[{JS_SPACE}]*")).expect("paragraph pattern")
});
static SENTENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r#"[.!?。！？…]+["'”’»)\]]*[{JS_SPACE}]+"#)).expect("sentence pattern")
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourcePart {
    pub ordinal: i64,
    pub field: u8,
    pub text: String,
    pub attachment_id: Option<String>,
    pub place: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassageRef {
    pub part: i64,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Passage {
    pub field: u8,
    pub attachment_id: Option<String>,
    pub place: Option<String>,
    pub ids: Vec<u32>,
    pub refs: Vec<PassageRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Specials {
    pub cls: u32,
    pub sep: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RecipeError {
    #[error("too many passages")]
    TooMany,
    #[error("passage over the token limit")]
    TooLong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unit {
    pub start: usize,
    pub end: usize,
    pub byte_start: usize,
    pub byte_end: usize,
}

#[derive(Clone)]
struct Slice<'a> {
    part: i64,
    place: Option<&'a str>,
    start: usize,
    end: usize,
    ids: Vec<u32>,
}

fn boundaries(text: &str, pattern: &Regex, from: usize, to: usize) -> Vec<usize> {
    pattern
        .find_iter(&text[from..to])
        .map(|m| from + m.end())
        .collect()
}

pub fn units(text: &str) -> Vec<Unit> {
    let mut out = Vec::new();
    let mut cursor = Utf16Cursor::new(text);
    let mut push = |mut start: usize, mut end: usize| {
        while start < end {
            let c = text[start..].chars().next().expect("char boundary");
            if !is_js_space(c) {
                break;
            }
            start += c.len_utf8();
        }
        while end > start {
            let c = text[..end].chars().next_back().expect("char boundary");
            if !is_js_space(c) {
                break;
            }
            end -= c.len_utf8();
        }
        if end > start {
            let s = cursor.at(start);
            let e = cursor.at(end);
            out.push(Unit {
                start: s,
                end: e,
                byte_start: start,
                byte_end: end,
            });
        }
    };
    let mut paragraph = 0;
    let mut cuts = boundaries(text, &PARAGRAPH, 0, text.len());
    cuts.push(text.len());
    for cut in cuts {
        let mut sentence = paragraph;
        let mut stops = boundaries(text, &SENTENCE, paragraph, cut);
        stops.push(cut);
        for s in stops {
            push(sentence, s);
            sentence = s;
        }
        paragraph = cut;
    }
    out
}

fn sliced<'a>(part: &'a SourcePart, tokenize: &mut dyn FnMut(&str) -> Vec<u32>) -> Vec<Slice<'a>> {
    let piece = RECIPE.content - RECIPE.overlap;
    let mut out = Vec::new();
    for u in units(&part.text) {
        let ids = tokenize(&part.text[u.byte_start..u.byte_end]);
        if ids.is_empty() {
            continue;
        }
        let base = |ids: Vec<u32>| Slice {
            part: part.ordinal,
            place: part.place.as_deref(),
            start: u.start,
            end: u.end,
            ids,
        };
        if ids.len() <= RECIPE.content {
            out.push(base(ids));
            continue;
        }
        for chunk in ids.chunks(piece) {
            out.push(base(chunk.to_vec()));
        }
    }
    out
}

fn tail<'a>(slices: &[Slice<'a>]) -> Vec<Slice<'a>> {
    let mut out: Vec<Slice<'a>> = Vec::new();
    let mut size = 0;
    for s in slices.iter().rev() {
        if size + s.ids.len() > RECIPE.overlap {
            break;
        }
        out.insert(0, s.clone());
        size += s.ids.len();
    }
    if out.is_empty()
        && let Some(last) = slices.last()
    {
        let from = last.ids.len().saturating_sub(RECIPE.overlap);
        out.push(Slice {
            ids: last.ids[from..].to_vec(),
            ..last.clone()
        });
    }
    out
}

fn pack(slices: Vec<Slice<'_>>) -> Vec<Vec<Slice<'_>>> {
    let mut chunks = Vec::new();
    let mut current: Vec<Slice<'_>> = Vec::new();
    let mut size = 0;
    for s in slices {
        if !current.is_empty() && size + s.ids.len() > RECIPE.content {
            let next = tail(&current);
            chunks.push(std::mem::replace(&mut current, next));
            size = current.iter().map(|c| c.ids.len()).sum();
            if size + s.ids.len() > RECIPE.content {
                current.clear();
                size = 0;
            }
        }
        size += s.ids.len();
        current.push(s);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn refs_of(chunk: &[Slice<'_>]) -> Vec<PassageRef> {
    let mut out: Vec<PassageRef> = Vec::new();
    for s in chunk {
        match out.last_mut() {
            Some(last) if last.part == s.part => {
                last.start = last.start.min(s.start);
                last.end = last.end.max(s.end);
            }
            _ => out.push(PassageRef {
                part: s.part,
                start: s.start,
                end: s.end,
            }),
        }
    }
    out
}

pub fn model_input(
    specials: Specials,
    prefix: &[u32],
    context: &[u32],
    content: &[u32],
) -> Result<Vec<u32>, RecipeError> {
    let context = &context[..context.len().min(RECIPE.context)];
    let mut ids = Vec::with_capacity(2 + prefix.len() + context.len() + content.len());
    ids.push(specials.cls);
    ids.extend_from_slice(prefix);
    ids.extend_from_slice(context);
    ids.extend_from_slice(content);
    ids.push(specials.sep);
    if content.len() > RECIPE.content || ids.len() > RECIPE.total {
        return Err(RecipeError::TooLong);
    }
    Ok(ids)
}

pub fn chunk(
    subject: Option<&str>,
    parts: &[SourcePart],
    tokenize: &mut dyn FnMut(&str) -> Vec<u32>,
    specials: Specials,
) -> Result<Vec<Passage>, RecipeError> {
    let prefix = tokenize(RECIPE.prefix);
    let context: Vec<u32> = match subject {
        Some(s) if !s.is_empty() => tokenize(s).into_iter().take(RECIPE.context).collect(),
        _ => Vec::new(),
    };
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<&SourcePart>> = HashMap::new();
    for p in parts {
        if !RECIPE.fields.contains(&p.field) || js_trim_is_empty(&p.text) {
            continue;
        }
        let key = match (&p.attachment_id, p.field) {
            (Some(id), FIELD_ATTACHMENT_TEXT) if !id.is_empty() => format!("a:{id}"),
            _ => format!("p:{}", p.ordinal),
        };
        groups
            .entry(key.clone())
            .or_insert_with(|| {
                order.push(key);
                Vec::new()
            })
            .push(p);
    }
    let mut seen: HashMap<Vec<u32>, usize> = HashMap::new();
    let mut passages: Vec<Passage> = Vec::new();
    for key in &order {
        let group = &groups[key];
        let first = group[0];
        let slices: Vec<Slice<'_>> = group.iter().flat_map(|p| sliced(p, tokenize)).collect();
        for c in pack(slices) {
            let content: Vec<u32> = c.iter().flat_map(|s| s.ids.iter().copied()).collect();
            let refs = refs_of(&c);
            if let Some(&at) = seen.get(&content) {
                passages[at].refs.extend(refs);
                continue;
            }
            if passages.len() >= RECIPE.max_passages {
                return Err(RecipeError::TooMany);
            }
            let ids = model_input(specials, &prefix, &context, &content)?;
            seen.insert(content, passages.len());
            passages.push(Passage {
                field: first.field,
                attachment_id: if first.field == FIELD_ATTACHMENT_TEXT {
                    first.attachment_id.clone()
                } else {
                    None
                },
                place: c[0].place.map(str::to_owned),
                ids,
                refs,
            });
        }
    }
    Ok(passages)
}

pub fn query_input(
    specials: Specials,
    query_prefix: &[u32],
    content: &[u32],
) -> Result<Vec<u32>, RecipeError> {
    if content.len() > RECIPE.total - 2 - query_prefix.len() {
        return Err(RecipeError::TooLong);
    }
    let mut ids = Vec::with_capacity(content.len() + query_prefix.len() + 2);
    ids.push(specials.cls);
    ids.extend_from_slice(query_prefix);
    ids.extend_from_slice(content);
    ids.push(specials.sep);
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Vec<String> {
        units(text)
            .into_iter()
            .map(|u| text[u.byte_start..u.byte_end].to_owned())
            .collect()
    }

    #[test]
    fn splits_paragraphs_and_sentences_like_web() {
        assert_eq!(
            texts("First one. Second one!\n\nThird paragraph here"),
            ["First one.", "Second one!", "Third paragraph here"]
        );
        assert_eq!(
            texts("This sentence wraps\nonto a second line."),
            ["This sentence wraps\nonto a second line."]
        );
    }

    #[test]
    fn reports_utf16_offsets() {
        let u = units("😀 one. two");
        assert_eq!((u[0].start, u[0].end), (0, 7));
        assert_eq!((u[1].start, u[1].end), (8, 11));
    }
}
