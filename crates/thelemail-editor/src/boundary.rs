use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::model::{BREAK, OBJECT};

pub fn next_grapheme(text: &str, offset: usize) -> usize {
    text[offset..]
        .graphemes(true)
        .next()
        .map_or(text.len(), |g| offset + g.len())
}

pub fn prev_grapheme(text: &str, offset: usize) -> usize {
    text[..offset]
        .graphemes(true)
        .next_back()
        .map_or(0, |g| offset - g.len())
}

fn is_word(segment: &str) -> bool {
    segment.chars().any(|c| c.is_alphanumeric()) || segment.starts_with(OBJECT)
}

pub fn next_word_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .split_word_bound_indices()
        .find(|(_, segment)| is_word(segment))
        .map_or(text.len(), |(index, segment)| {
            offset + index + segment.len()
        })
}

pub fn prev_word_start(text: &str, offset: usize) -> usize {
    text[..offset]
        .split_word_bound_indices()
        .rev()
        .find(|(_, segment)| is_word(segment))
        .map_or(0, |(index, _)| index)
}

pub fn word_at(text: &str, offset: usize) -> Range<usize> {
    let segments: Vec<(usize, &str)> = text.split_word_bound_indices().collect();
    let range = |(index, segment): &(usize, &str)| *index..*index + segment.len();
    let containing = segments
        .iter()
        .find(|(index, segment)| *index <= offset && offset < index + segment.len());
    let before = segments
        .iter()
        .find(|(index, segment)| index + segment.len() == offset);
    match (containing, before) {
        (Some(c), _) if is_word(c.1) => range(c),
        (_, Some(b)) if is_word(b.1) => range(b),
        (Some(c), _) => range(c),
        (None, Some(b)) => range(b),
        (None, None) => offset..offset,
    }
}

pub fn hard_line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind(BREAK).map_or(0, |i| i + 1)
}

pub fn hard_line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find(BREAK)
        .map_or(text.len(), |i| offset + i)
}
