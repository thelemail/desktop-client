use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use icu_normalizer::DecomposingNormalizerBorrowed;
use serde::Deserialize;
use thelemail_keystore::Keystore;

use crate::api::collections::CollectionKind;

#[derive(Debug, Clone, PartialEq)]
pub struct CollectionNode {
    pub id: String,
    pub kind: CollectionKind,
    pub parent_id: Option<String>,
    pub position: f64,
    pub name: String,
    pub color: Option<String>,
    pub favorite: bool,
    pub sealed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CollectionEntry {
    pub node: CollectionNode,
    pub depth: usize,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    pub name: String,
    pub color: Option<String>,
    pub favorite: bool,
}

#[derive(Deserialize)]
struct RawMeta {
    n: Option<serde_json::Value>,
    c: Option<serde_json::Value>,
    f: Option<serde_json::Value>,
}

pub fn parse_meta(plain: &[u8]) -> Option<Meta> {
    let raw: RawMeta = serde_json::from_slice(plain).ok()?;
    let name = raw.n?.as_str()?.to_owned();
    if name.trim().is_empty() {
        return None;
    }
    Some(Meta {
        name,
        color: raw.c.and_then(|c| c.as_str().map(str::to_owned)),
        favorite: raw.f.and_then(|f| f.as_bool()) == Some(true),
    })
}

pub fn open_meta(ks: &Keystore, account_id: &str, sealed_meta: &str) -> Option<Meta> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(sealed_meta)
        .ok()?;
    let plain = ks.decrypt_bytes(account_id, &bytes, None).ok()?;
    parse_meta(&plain)
}

fn base_key(s: &str) -> String {
    DecomposingNormalizerBorrowed::new_nfd()
        .normalize(s)
        .chars()
        .filter(|c| !matches!(*c as u32, 0x300..=0x36f))
        .flat_map(char::to_lowercase)
        .collect()
}

fn sibling_order(a: &CollectionNode, b: &CollectionNode) -> Ordering {
    a.position
        .partial_cmp(&b.position)
        .unwrap_or(Ordering::Equal)
        .then_with(|| base_key(&a.name).cmp(&base_key(&b.name)))
        .then_with(|| a.id.cmp(&b.id))
}

pub fn order_tree(nodes: &[CollectionNode]) -> Vec<CollectionEntry> {
    let ids: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let mut by_parent: HashMap<Option<&str>, Vec<&CollectionNode>> = HashMap::new();
    for n in nodes {
        let parent = n.parent_id.as_deref().filter(|p| ids.contains(p));
        by_parent.entry(parent).or_default().push(n);
    }
    for list in by_parent.values_mut() {
        list.sort_by(|a, b| sibling_order(a, b));
    }
    let mut out = Vec::with_capacity(nodes.len());
    let mut seen = HashSet::new();
    walk(&by_parent, None, 0, "", &mut seen, &mut out);
    out
}

fn walk<'a>(
    by_parent: &HashMap<Option<&'a str>, Vec<&'a CollectionNode>>,
    parent: Option<&'a str>,
    depth: usize,
    prefix: &str,
    seen: &mut HashSet<&'a str>,
    out: &mut Vec<CollectionEntry>,
) {
    let Some(children) = by_parent.get(&parent) else {
        return;
    };
    for n in children {
        if !seen.insert(n.id.as_str()) {
            continue;
        }
        let path = if prefix.is_empty() {
            n.name.clone()
        } else {
            format!("{prefix} / {}", n.name)
        };
        out.push(CollectionEntry {
            node: (*n).clone(),
            depth,
            path: path.clone(),
        });
        walk(by_parent, Some(n.id.as_str()), depth + 1, &path, seen, out);
    }
}

#[cfg(test)]
pub(crate) fn node(id: &str, parent: Option<&str>, position: f64, name: &str) -> CollectionNode {
    CollectionNode {
        id: id.to_owned(),
        kind: CollectionKind::Folder,
        parent_id: parent.map(str::to_owned),
        position,
        name: name.to_owned(),
        color: None,
        favorite: false,
        sealed: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_orders_by_position_then_name_with_paths() {
        let entries = order_tree(&[
            node("b", None, 2.0, "Home"),
            node("a", None, 1.0, "Work"),
            node("c", Some("a"), 1.0, "Zed"),
            node("d", Some("a"), 1.0, "émile"),
            node("e", Some("missing"), 0.5, "Orphan"),
        ]);
        let flat: Vec<_> = entries
            .iter()
            .map(|e| (e.node.id.as_str(), e.depth, e.path.as_str()))
            .collect();
        assert_eq!(
            flat,
            [
                ("e", 0, "Orphan"),
                ("a", 0, "Work"),
                ("d", 1, "Work / émile"),
                ("c", 1, "Work / Zed"),
                ("b", 0, "Home"),
            ]
        );
    }

    #[test]
    fn a_parent_cycle_is_left_out() {
        let entries = order_tree(&[
            node("a", Some("b"), 1.0, "A"),
            node("b", Some("a"), 1.0, "B"),
        ]);
        assert!(entries.is_empty());
    }

    #[test]
    fn meta_needs_a_name() {
        assert_eq!(
            parse_meta(br##"{"n":"Clients","c":"#aa0000","f":true}"##),
            Some(Meta {
                name: "Clients".into(),
                color: Some("#aa0000".into()),
                favorite: true
            })
        );
        assert_eq!(parse_meta(br#"{"n":"  "}"#), None);
        assert_eq!(parse_meta(br#"{"c":"red"}"#), None);
        assert_eq!(parse_meta(b"nope"), None);
    }
}
