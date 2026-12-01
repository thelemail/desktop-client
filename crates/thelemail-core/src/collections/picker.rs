use std::collections::{BTreeMap, HashMap, HashSet};

use super::tree::CollectionEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    On,
    Off,
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LabelTally {
    pub counts: BTreeMap<String, u64>,
    pub total: u64,
}

impl LabelTally {
    pub fn of(labels: &[String]) -> Self {
        Self {
            counts: labels.iter().map(|id| (id.clone(), 1)).collect(),
            total: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LabelChanges {
    pub add: Vec<String>,
    pub remove: Vec<String>,
}

fn fold(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut rest = lower.as_str();
    while let Some(i) = rest.find('/') {
        out.push_str(rest[..i].trim_end());
        out.push('/');
        rest = rest[i + 1..].trim_start();
    }
    out.push_str(rest);
    out.trim().to_owned()
}

fn match_rank(entry: &CollectionEntry, q: &str) -> Option<u8> {
    let name = fold(&entry.node.name);
    let path = fold(&entry.path);
    if name.starts_with(q) {
        Some(0)
    } else if path.starts_with(q) || path.contains(&format!("/{q}")) {
        Some(1)
    } else if name.contains(q) {
        Some(2)
    } else if path.contains(q) {
        Some(3)
    } else {
        None
    }
}

pub fn search_entries<'a>(entries: &'a [CollectionEntry], query: &str) -> Vec<&'a CollectionEntry> {
    let q = fold(query);
    if q.is_empty() {
        return entries.iter().collect();
    }
    let mut ranked: Vec<_> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| match_rank(e, &q).map(|rank| (rank, i, e)))
        .collect();
    ranked.sort_by_key(|(rank, i, _)| (*rank, *i));
    ranked.into_iter().map(|(_, _, e)| e).collect()
}

pub fn has_exact_name(entries: &[CollectionEntry], query: &str) -> bool {
    let q = fold(query);
    entries
        .iter()
        .any(|e| fold(&e.node.name) == q || fold(&e.path) == q)
}

pub fn label_states(label_sets: &[Vec<String>]) -> HashMap<String, CheckState> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for set in label_sets {
        let unique: HashSet<&str> = set.iter().map(String::as_str).collect();
        for id in unique {
            *counts.entry(id).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .map(|(id, n)| {
            let state = if n == label_sets.len() {
                CheckState::On
            } else {
                CheckState::Mixed
            };
            (id.to_owned(), state)
        })
        .collect()
}

pub fn label_states_from_tallies(tallies: &[LabelTally]) -> HashMap<String, CheckState> {
    let mut counts: HashMap<&str, u64> = HashMap::new();
    let mut total = 0;
    for t in tallies {
        total += t.total;
        for (id, n) in &t.counts {
            *counts.entry(id.as_str()).or_default() += n;
        }
    }
    counts
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(id, n)| {
            let state = if n >= total {
                CheckState::On
            } else {
                CheckState::Mixed
            };
            (id.to_owned(), state)
        })
        .collect()
}

pub fn next_check_state(current: CheckState, initial: CheckState) -> CheckState {
    match current {
        CheckState::Mixed => CheckState::On,
        CheckState::On => CheckState::Off,
        CheckState::Off if initial == CheckState::Mixed => CheckState::Mixed,
        CheckState::Off => CheckState::On,
    }
}

pub fn label_changes(
    initial: &HashMap<String, CheckState>,
    staged: &[(String, CheckState)],
) -> LabelChanges {
    let mut out = LabelChanges::default();
    for (id, state) in staged {
        let was = initial.get(id).copied().unwrap_or(CheckState::Off);
        if *state == was || *state == CheckState::Mixed {
            continue;
        }
        if *state == CheckState::On {
            out.add.push(id.clone());
        } else {
            out.remove.push(id.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::tree::{node, order_tree};
    use super::*;

    fn entries() -> Vec<CollectionEntry> {
        order_tree(&[
            node("work", None, 1.0, "Work"),
            node("clients", Some("work"), 1.0, "Clients"),
            node("acme", Some("clients"), 1.0, "Acme"),
            node("home", None, 2.0, "Home"),
            node("receipts", Some("home"), 1.0, "Receipts"),
            node("workshop", None, 3.0, "Workshop notes"),
        ])
    }

    fn ids(found: Vec<&CollectionEntry>) -> Vec<&str> {
        found.into_iter().map(|e| e.node.id.as_str()).collect()
    }

    #[test]
    fn name_prefixes_rank_before_path_and_substring_matches() {
        let e = entries();
        assert_eq!(
            ids(search_entries(&e, "work")),
            ["work", "workshop", "clients", "acme"]
        );
    }

    #[test]
    fn full_paths_match_with_or_without_spaces_around_the_slash() {
        let e = entries();
        assert_eq!(ids(search_entries(&e, "work/clients/ac")), ["acme"]);
        assert_eq!(ids(search_entries(&e, "Home / Rec")), ["receipts"]);
    }

    #[test]
    fn an_empty_query_returns_everything_and_a_miss_nothing() {
        let e = entries();
        assert_eq!(search_entries(&e, "  ").len(), e.len());
        assert!(search_entries(&e, "zzz").is_empty());
    }

    #[test]
    fn an_existing_name_or_path_is_detected() {
        let e = entries();
        assert!(has_exact_name(&e, "acme"));
        assert!(has_exact_name(&e, "work / clients"));
        assert!(!has_exact_name(&e, "acm"));
    }

    fn set(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn labels_on_every_message_are_on_and_the_rest_mixed() {
        let states = label_states(&[set(&["a", "b"]), set(&["a", "c"]), set(&["a", "a"])]);
        assert_eq!(states["a"], CheckState::On);
        assert_eq!(states["b"], CheckState::Mixed);
        assert_eq!(states["c"], CheckState::Mixed);
        assert_eq!(states.len(), 3);
    }

    #[test]
    fn mixed_cycles_through_on_and_off_and_back() {
        let mut s = CheckState::Mixed;
        let mut seen = Vec::new();
        for _ in 0..3 {
            s = next_check_state(s, CheckState::Mixed);
            seen.push(s);
        }
        assert_eq!(seen, [CheckState::On, CheckState::Off, CheckState::Mixed]);
        assert_eq!(
            next_check_state(CheckState::Off, CheckState::Off),
            CheckState::On
        );
        assert_eq!(
            next_check_state(CheckState::On, CheckState::On),
            CheckState::Off
        );
    }

    #[test]
    fn only_real_changes_are_sent() {
        let initial: HashMap<String, CheckState> = [
            ("a".to_owned(), CheckState::On),
            ("b".to_owned(), CheckState::Mixed),
            ("c".to_owned(), CheckState::Mixed),
        ]
        .into();
        let mut staged = vec![
            ("a".to_owned(), CheckState::On),
            ("b".to_owned(), CheckState::On),
            ("c".to_owned(), CheckState::Mixed),
            ("d".to_owned(), CheckState::On),
            ("e".to_owned(), CheckState::Off),
        ];
        assert_eq!(
            label_changes(&initial, &staged),
            LabelChanges {
                add: set(&["b", "d"]),
                remove: vec![]
            }
        );
        staged[0].1 = CheckState::Off;
        staged[2].1 = CheckState::Off;
        assert_eq!(
            label_changes(&initial, &staged),
            LabelChanges {
                add: set(&["b", "d"]),
                remove: set(&["a", "c"])
            }
        );
    }

    #[test]
    fn a_label_is_on_only_when_every_message_carries_it() {
        let states = label_states_from_tallies(&[
            LabelTally {
                counts: [("paid".to_owned(), 3), ("client".to_owned(), 1)].into(),
                total: 3,
            },
            LabelTally::of(&set(&["paid"])),
        ]);
        assert_eq!(states["paid"], CheckState::On);
        assert_eq!(states["client"], CheckState::Mixed);
        assert!(!states.contains_key("other"));
        let partial = label_states_from_tallies(&[LabelTally {
            counts: [("paid".to_owned(), 1)].into(),
            total: 4,
        }]);
        assert_eq!(partial["paid"], CheckState::Mixed);
        let empty = label_states_from_tallies(&[LabelTally {
            counts: [("paid".to_owned(), 0)].into(),
            total: 2,
        }]);
        assert!(empty.is_empty());
        assert!(label_states_from_tallies(&[]).is_empty());
    }
}
