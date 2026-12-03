use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::{CollatorBorrowed, CollatorPreferences};

use crate::api::collections::CollectionKind;

pub const POSITION_STEP: f64 = 1024.0;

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

fn collator(strength: Option<Strength>) -> CollatorBorrowed<'static> {
    let mut options = CollatorOptions::default();
    options.strength = strength;
    CollatorBorrowed::try_new(CollatorPreferences::default(), options).expect("root collation")
}

static BASE: LazyLock<CollatorBorrowed<'static>> =
    LazyLock::new(|| collator(Some(Strength::Primary)));
static FULL: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| collator(None));

fn sibling_order(a: &CollectionNode, b: &CollectionNode) -> Ordering {
    a.position
        .partial_cmp(&b.position)
        .unwrap_or(Ordering::Equal)
        .then_with(|| BASE.compare(&a.name, &b.name))
        .then_with(|| FULL.compare(&a.id, &b.id))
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

pub fn child_ids(nodes: &[CollectionNode], id: &str) -> Vec<String> {
    let children: Vec<CollectionNode> = nodes
        .iter()
        .filter(|n| n.parent_id.as_deref() == Some(id))
        .cloned()
        .collect();
    order_tree(&children)
        .into_iter()
        .map(|e| e.node.id)
        .collect()
}

pub fn next_position(nodes: &[CollectionNode], parent_id: Option<&str>) -> f64 {
    nodes
        .iter()
        .filter(|n| n.parent_id.as_deref() == parent_id)
        .map(|n| n.position)
        .fold(0.0, |max, p| if p > max { p } else { max })
        + POSITION_STEP
}

pub fn subtree_ids<'a>(
    links: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
    id: &str,
) -> Vec<String> {
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for (node, parent) in links {
        if let Some(parent) = parent.filter(|p| !p.is_empty()) {
            children.entry(parent).or_default().push(node);
        }
    }
    let mut out = vec![id.to_owned()];
    let mut seen: HashSet<String> = HashSet::from([id.to_owned()]);
    let mut i = 0;
    while i < out.len() {
        if let Some(kids) = children.get(out[i].as_str()) {
            for kid in kids {
                if seen.insert((*kid).to_owned()) {
                    out.push((*kid).to_owned());
                }
            }
        }
        i += 1;
    }
    out
}

pub fn visible_entries<'a>(
    entries: &'a [CollectionEntry],
    expanded: &HashSet<String>,
) -> Vec<&'a CollectionEntry> {
    let mut out = Vec::new();
    let mut hidden_below = usize::MAX;
    for e in entries {
        if e.depth > hidden_below {
            continue;
        }
        hidden_below = if expanded.contains(&e.node.id) {
            usize::MAX
        } else {
            e.depth
        };
        out.push(e);
    }
    out
}

pub fn sibling_ids(entries: &[CollectionEntry], id: &str) -> Vec<String> {
    let Some(this) = entries.iter().find(|e| e.node.id == id) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter(|e| e.depth == this.depth && e.node.parent_id == this.node.parent_id)
        .map(|e| e.node.id.clone())
        .collect()
}

pub fn move_among_siblings(ids: &[String], id: &str, to_index: i64) -> Vec<String> {
    if !ids.iter().any(|x| x == id) {
        return ids.to_vec();
    }
    let mut next: Vec<String> = ids.iter().filter(|x| *x != id).cloned().collect();
    let at = to_index.clamp(0, next.len() as i64) as usize;
    next.insert(at, id.to_owned());
    next
}

pub fn ancestor_ids(entries: &[CollectionEntry], id: &str) -> Vec<String> {
    let by_id: HashMap<&str, &CollectionEntry> =
        entries.iter().map(|e| (e.node.id.as_str(), e)).collect();
    let mut out = Vec::new();
    let mut seen: HashSet<&str> = HashSet::from([id]);
    let mut cur = by_id.get(id).and_then(|e| e.node.parent_id.as_deref());
    while let Some(parent) = cur {
        if !by_id.contains_key(parent) || !seen.insert(parent) {
            break;
        }
        out.push(parent.to_owned());
        cur = by_id[parent].node.parent_id.as_deref();
    }
    out
}

pub fn filter_entries<'a>(entries: &'a [CollectionEntry], query: &str) -> Vec<&'a CollectionEntry> {
    let q = super::rules::js_trim(query).to_lowercase();
    if q.is_empty() {
        return entries.iter().collect();
    }
    let mut keep = HashSet::new();
    for e in entries {
        if !e.node.name.to_lowercase().contains(&q) {
            continue;
        }
        keep.insert(e.node.id.clone());
        keep.extend(ancestor_ids(entries, &e.node.id));
    }
    entries
        .iter()
        .filter(|e| keep.contains(&e.node.id))
        .collect()
}

pub fn without_sealed(entries: Vec<CollectionEntry>) -> Vec<CollectionEntry> {
    let mut hidden_below = usize::MAX;
    entries
        .into_iter()
        .filter(|e| {
            if e.depth > hidden_below {
                return false;
            }
            hidden_below = if e.node.sealed { e.depth } else { usize::MAX };
            !e.node.sealed
        })
        .collect()
}

pub fn typeahead_target(names: &[&str], from: usize, typed: &str) -> Option<usize> {
    if names.is_empty() || typed.is_empty() {
        return None;
    }
    let q = typed.to_lowercase();
    let start = if typed.chars().count() == 1 {
        from + 1
    } else {
        from
    };
    (0..names.len())
        .map(|k| (start + k) % names.len())
        .find(|&ix| names[ix].to_lowercase().starts_with(&q))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Before,
    After,
    Inside,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drop {
    Reorder {
        parent_id: Option<String>,
        ids: Vec<String>,
    },
    Move {
        parent_id: Option<String>,
        index: Option<usize>,
    },
}

pub fn resolve_drop(
    entries: &[CollectionEntry],
    dragged: &str,
    over: &str,
    zone: Zone,
) -> Option<Drop> {
    let nodes: Vec<CollectionNode> = entries.iter().map(|e| e.node.clone()).collect();
    let this = nodes.iter().find(|n| n.id == dragged)?;
    let target = nodes.iter().find(|n| n.id == over)?;
    let links = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.parent_id.as_deref()));
    if subtree_ids(links, dragged).iter().any(|id| id == over) {
        return None;
    }
    let parent_id = match zone {
        Zone::Inside => Some(target.id.clone()),
        Zone::Before | Zone::After => target.parent_id.clone(),
    };
    let siblings: Vec<String> = entries
        .iter()
        .filter(|e| e.node.parent_id == parent_id && e.node.id != dragged)
        .map(|e| e.node.id.clone())
        .collect();
    let at = match zone {
        Zone::Inside => siblings.len(),
        Zone::Before => siblings.iter().position(|id| id == over)?,
        Zone::After => siblings.iter().position(|id| id == over)? + 1,
    };
    if parent_id == this.parent_id {
        let current = sibling_ids(entries, dragged);
        let ids = move_among_siblings(&current, dragged, at as i64);
        return (ids != current).then_some(Drop::Reorder { parent_id, ids });
    }
    if super::rules::move_problem(&nodes, dragged, parent_id.as_deref()).is_some() {
        return None;
    }
    Some(Drop::Move {
        index: (at < siblings.len()).then_some(at),
        parent_id,
    })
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
    use crate::collections::rules::MAX_COLLECTION_DEPTH;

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
    fn a_sealed_node_hides_its_whole_subtree() {
        let mut locked = node("b", None, 2.0, "");
        locked.sealed = true;
        let entries = order_tree(&[
            node("a", None, 1.0, "A"),
            locked,
            node("c", Some("b"), 1.0, "C"),
            node("d", Some("c"), 1.0, "D"),
            node("e", None, 3.0, "E"),
            node("f", Some("e"), 1.0, "F"),
        ]);
        let kept: Vec<_> = without_sealed(entries)
            .into_iter()
            .map(|e| e.node.id)
            .collect();
        assert_eq!(kept, ["a", "e", "f"]);
    }

    fn drop_tree() -> Vec<CollectionEntry> {
        order_tree(&[
            node("a", None, 1.0, "Alpha"),
            node("b", None, 2.0, "Beta"),
            node("c", None, 3.0, "Gamma"),
            node("a1", Some("a"), 1.0, "One"),
            node("a2", Some("a"), 2.0, "Two"),
            node("x", Some("b"), 1.0, "One"),
        ])
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_drop_beside_a_sibling_reorders() {
        let e = drop_tree();
        assert_eq!(
            resolve_drop(&e, "c", "a", Zone::Before),
            Some(Drop::Reorder {
                parent_id: None,
                ids: ids(&["c", "a", "b"])
            })
        );
        assert_eq!(
            resolve_drop(&e, "a", "b", Zone::After),
            Some(Drop::Reorder {
                parent_id: None,
                ids: ids(&["b", "a", "c"])
            })
        );
        assert_eq!(resolve_drop(&e, "a", "b", Zone::Before), None);
        assert_eq!(resolve_drop(&e, "a2", "a", Zone::Inside), None);
        assert_eq!(
            resolve_drop(&e, "a1", "a", Zone::Inside),
            Some(Drop::Reorder {
                parent_id: Some("a".into()),
                ids: ids(&["a2", "a1"])
            })
        );
    }

    #[test]
    fn a_drop_under_another_parent_moves() {
        let e = drop_tree();
        assert_eq!(
            resolve_drop(&e, "c", "a2", Zone::Before),
            Some(Drop::Move {
                parent_id: Some("a".into()),
                index: Some(1)
            })
        );
        assert_eq!(
            resolve_drop(&e, "c", "a2", Zone::After),
            Some(Drop::Move {
                parent_id: Some("a".into()),
                index: None
            })
        );
        assert_eq!(
            resolve_drop(&e, "c", "b", Zone::Inside),
            Some(Drop::Move {
                parent_id: Some("b".into()),
                index: None
            })
        );
        assert_eq!(
            resolve_drop(&e, "a1", "c", Zone::After),
            Some(Drop::Move {
                parent_id: None,
                index: None
            })
        );
        assert_eq!(
            resolve_drop(&e, "a1", "a", Zone::Before),
            Some(Drop::Move {
                parent_id: None,
                index: Some(0)
            })
        );
    }

    #[test]
    fn a_drop_that_breaks_a_rule_is_refused() {
        let e = drop_tree();
        assert_eq!(resolve_drop(&e, "a", "a", Zone::Inside), None);
        assert_eq!(resolve_drop(&e, "a", "a1", Zone::Inside), None);
        assert_eq!(resolve_drop(&e, "a", "a2", Zone::After), None);
        assert_eq!(resolve_drop(&e, "a1", "b", Zone::Inside), None);
        assert_eq!(resolve_drop(&e, "x", "a1", Zone::After), None);
    }

    #[test]
    fn a_drop_past_the_depth_limit_is_refused() {
        let mut chain: Vec<CollectionNode> = (0..MAX_COLLECTION_DEPTH)
            .map(|i| {
                let parent = (i > 0).then(|| format!("n{}", i - 1));
                node(&format!("n{i}"), parent.as_deref(), 1.0, &format!("N{i}"))
            })
            .collect();
        chain.push(node("p", None, 2.0, "P"));
        chain.push(node("q", Some("p"), 1.0, "Q"));
        let e = order_tree(&chain);
        let deepest = format!("n{}", MAX_COLLECTION_DEPTH - 1);
        assert_eq!(resolve_drop(&e, "p", &deepest, Zone::Inside), None);
        assert_eq!(resolve_drop(&e, "q", &deepest, Zone::Inside), None);
        assert!(resolve_drop(&e, "q", "n14", Zone::Inside).is_some());
    }

    #[test]
    fn typeahead_starts_after_the_row_for_one_key_and_at_it_for_more() {
        let names = ["Alpha", "Archive", "beta", "Bills"];
        assert_eq!(typeahead_target(&names, 0, "a"), Some(1));
        assert_eq!(typeahead_target(&names, 1, "a"), Some(0));
        assert_eq!(typeahead_target(&names, 0, "al"), Some(0));
        assert_eq!(typeahead_target(&names, 1, "ar"), Some(1));
        assert_eq!(typeahead_target(&names, 3, "B"), Some(2));
        assert_eq!(typeahead_target(&names, 0, "z"), None);
        assert_eq!(typeahead_target(&[], 0, "a"), None);
    }
}
