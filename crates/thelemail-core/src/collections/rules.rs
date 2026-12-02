use std::collections::{HashMap, HashSet};

use icu_normalizer::ComposingNormalizerBorrowed;

use super::tree::{CollectionNode, subtree_ids};
use crate::api::collections::CollectionKind;

pub const MAX_COLLECTION_NAME: usize = 120;
pub const MAX_COLLECTION_DEPTH: usize = 16;
pub const MAX_CREATE_DEPTH: usize = MAX_COLLECTION_DEPTH - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    TooLong,
    Slash,
    Duplicate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveProblem {
    Inside,
    Missing,
    TooDeep,
    Duplicate,
}

pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{B}' | '\u{C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

pub fn fold_name(name: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(js_trim(name))
        .to_lowercase()
}

fn sibling_named(
    nodes: &[CollectionNode],
    kind: &CollectionKind,
    parent_id: Option<&str>,
    name: &str,
    self_id: Option<&str>,
) -> bool {
    let key = fold_name(name);
    nodes.iter().any(|n| {
        n.kind == *kind
            && Some(n.id.as_str()) != self_id
            && !n.sealed
            && n.parent_id.as_deref() == parent_id
            && fold_name(&n.name) == key
    })
}

pub fn ambiguous_names<'a>(names: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    let mut seen = HashSet::new();
    let mut twice = HashSet::new();
    for name in names {
        let key = fold_name(name);
        if !seen.insert(key.clone()) {
            twice.insert(key);
        }
    }
    twice
}

pub fn name_problem(
    nodes: &[CollectionNode],
    kind: &CollectionKind,
    parent_id: Option<&str>,
    name: &str,
    self_id: Option<&str>,
) -> Option<NameProblem> {
    let trimmed = js_trim(name);
    if trimmed.is_empty() {
        return Some(NameProblem::Empty);
    }
    if trimmed.encode_utf16().count() > MAX_COLLECTION_NAME {
        return Some(NameProblem::TooLong);
    }
    if trimmed.contains('/') {
        return Some(NameProblem::Slash);
    }
    if sibling_named(nodes, kind, parent_id, trimmed, self_id) {
        return Some(NameProblem::Duplicate);
    }
    None
}

pub fn level_of(nodes: &[CollectionNode], id: &str) -> usize {
    let by_id: HashMap<&str, &CollectionNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut seen = HashSet::new();
    let mut cur = by_id.get(id);
    while let Some(n) = cur {
        if !seen.insert(n.id.as_str()) {
            break;
        }
        cur = by_id.get(n.parent_id.as_deref().unwrap_or(""));
    }
    seen.len()
}

pub fn height_of(nodes: &[CollectionNode], id: &str) -> usize {
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for n in nodes {
        if let Some(parent) = n.parent_id.as_deref().filter(|p| !p.is_empty()) {
            children.entry(parent).or_default().push(&n.id);
        }
    }
    fn walk<'a>(
        cur: &'a str,
        children: &HashMap<&'a str, Vec<&'a str>>,
        seen: &mut HashSet<&'a str>,
    ) -> usize {
        if !seen.insert(cur) {
            return 0;
        }
        let mut height = 1;
        for child in children.get(cur).into_iter().flatten() {
            height = height.max(walk(child, children, seen) + 1);
        }
        height
    }
    walk(id, &children, &mut HashSet::new())
}

pub fn move_problem(
    nodes: &[CollectionNode],
    id: &str,
    parent_id: Option<&str>,
) -> Option<MoveProblem> {
    let Some(this) = nodes.iter().find(|n| n.id == id) else {
        return Some(MoveProblem::Missing);
    };
    if let Some(parent_id) = parent_id {
        let links = nodes
            .iter()
            .map(|n| (n.id.as_str(), n.parent_id.as_deref()));
        if parent_id == id || subtree_ids(links, id).iter().any(|x| x == parent_id) {
            return Some(MoveProblem::Inside);
        }
        match nodes.iter().find(|n| n.id == parent_id) {
            Some(parent) if parent.kind == this.kind => {}
            _ => return Some(MoveProblem::Missing),
        }
        if level_of(nodes, parent_id) + height_of(nodes, id) > MAX_COLLECTION_DEPTH {
            return Some(MoveProblem::TooDeep);
        }
    }
    if sibling_named(nodes, &this.kind, parent_id, &this.name, Some(id)) {
        return Some(MoveProblem::Duplicate);
    }
    None
}
