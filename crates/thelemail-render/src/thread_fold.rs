use std::collections::HashSet;

const FOLD_ABOVE: usize = 4;

const TAIL: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldEntry {
    pub id: Option<String>,
    pub unread: bool,
    pub me: bool,
}

impl FoldEntry {
    fn key(&self) -> Option<&str> {
        self.id.as_deref().filter(|id| !id.is_empty())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldRow {
    Entry(usize),
    Fold { start: usize, count: usize },
}

fn always_shown(n: usize) -> Vec<bool> {
    if n <= FOLD_ABOVE {
        return vec![true; n];
    }
    let mut shown = vec![false; n];
    shown[0] = true;
    for slot in shown.iter_mut().skip(1.max(n - TAIL)) {
        *slot = true;
    }
    shown
}

pub fn focus_id_of<'a>(entries: &'a [FoldEntry], preferred: Option<&str>) -> Option<&'a str> {
    if let Some(preferred) = preferred.filter(|p| !p.is_empty())
        && let Some(entry) = entries.iter().find(|e| e.id.as_deref() == Some(preferred))
    {
        return entry.id.as_deref();
    }
    entries.last().and_then(|e| e.id.as_deref())
}

pub fn initial_open_ids(entries: &[FoldEntry], focus_id: Option<&str>) -> Vec<String> {
    let shown = always_shown(entries.len());
    let mut ids: Vec<String> = Vec::new();
    let mut add = |id: &str| {
        if !ids.iter().any(|existing| existing == id) {
            ids.push(id.to_owned());
        }
    };
    if let Some(focus) = focus_id.filter(|f| !f.is_empty()) {
        add(focus);
    }
    if let Some(last) = entries.last().and_then(FoldEntry::key) {
        add(last);
    }
    for (i, entry) in entries.iter().enumerate() {
        if let Some(id) = entry.key()
            && entry.unread
            && !entry.me
            && shown[i]
        {
            add(id);
        }
    }
    ids
}

pub fn fold_rows(entries: &[FoldEntry], open: &HashSet<String>, revealed: bool) -> Vec<FoldRow> {
    let n = entries.len();
    let mut shown = always_shown(n);
    for (i, entry) in entries.iter().enumerate() {
        if entry.key().is_some_and(|id| open.contains(id)) {
            shown[i] = true;
        }
    }
    let mut rows = Vec::new();
    let mut i = 0;
    while i < n {
        if revealed || shown[i] {
            rows.push(FoldRow::Entry(i));
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && !shown[j] {
            j += 1;
        }
        if j - i == 1 {
            rows.push(FoldRow::Entry(i));
        } else {
            rows.push(FoldRow::Fold {
                start: i,
                count: j - i,
            });
        }
        i = j;
    }
    rows
}
