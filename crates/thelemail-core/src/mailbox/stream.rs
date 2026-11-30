use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::query::ViewQuery;
use super::row::MailRow;
use crate::api::ApiError;
use crate::api::messages::Sort;

#[derive(Debug, Clone)]
pub(crate) struct Stream {
    pub query: ViewQuery,
    pub rows: Arc<Vec<MailRow>>,
    pub next_cursor: Option<String>,
    pub exhausted: bool,
    pub loaded: bool,
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<ApiError>,
    pub more_error: Option<ApiError>,
    pub missing: bool,
    pub offline: bool,
    pub seeded: bool,
}

impl Stream {
    pub fn new(query: ViewQuery) -> Self {
        Self {
            query,
            rows: Arc::default(),
            next_cursor: None,
            exhausted: false,
            loaded: false,
            loading: false,
            loading_more: false,
            error: None,
            more_error: None,
            missing: false,
            offline: false,
            seeded: false,
        }
    }

    pub fn snapshot(&self) -> StreamSnapshot {
        StreamSnapshot {
            rows: self.rows.clone(),
            loaded: self.loaded,
            loading: self.loading && !self.loaded,
            refreshing: self.loading && self.loaded,
            loading_more: self.loading_more,
            exhausted: self.exhausted,
            load_error: self.error.clone(),
            more_error: self.more_error.clone(),
            missing: self.missing,
            offline: self.offline,
        }
    }

    pub fn rows_mut(&mut self) -> &mut Vec<MailRow> {
        Arc::make_mut(&mut self.rows)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StreamSnapshot {
    pub rows: Arc<Vec<MailRow>>,
    pub loaded: bool,
    pub loading: bool,
    pub refreshing: bool,
    pub loading_more: bool,
    pub exhausted: bool,
    pub load_error: Option<ApiError>,
    pub more_error: Option<ApiError>,
    pub missing: bool,
    pub offline: bool,
}

pub(crate) fn insert_by_epoch(rows: &mut Vec<MailRow>, row: MailRow, sort: Sort) -> usize {
    let at = rows
        .iter()
        .position(|r| match sort {
            Sort::Oldest => r.epoch > row.epoch,
            Sort::Newest => r.epoch < row.epoch,
        })
        .unwrap_or(rows.len());
    rows.insert(at, row);
    at
}

pub(crate) fn merge_more(
    target: &[MailRow],
    incoming: Vec<MailRow>,
    threaded: bool,
) -> Vec<MailRow> {
    let mut out = target.to_vec();
    let mut at: HashMap<String, usize> = out
        .iter()
        .enumerate()
        .map(|(i, r)| (r.key(threaded).to_owned(), i))
        .collect();
    for row in incoming {
        let key = row.key(threaded).to_owned();
        match at.get(&key) {
            None => {
                at.insert(key, out.len());
                out.push(row);
            }
            Some(&i) if out[i].id == row.id => out[i] = row,
            Some(_) => {}
        }
    }
    out
}

pub(crate) fn keep_local_edits(
    current: &[MailRow],
    incoming: Vec<MailRow>,
    patched_at: &HashMap<String, u64>,
    since: u64,
) -> Vec<MailRow> {
    let local: HashMap<&str, &MailRow> = current.iter().map(|r| (r.id.as_str(), r)).collect();
    incoming
        .into_iter()
        .filter_map(|row| match patched_at.get(&row.id) {
            Some(&at) if at > since => local.get(row.id.as_str()).map(|r| (*r).clone()),
            _ => Some(row),
        })
        .collect()
}

pub(crate) fn reconcile_first_page(
    current: &[MailRow],
    page: Vec<MailRow>,
    query: &ViewQuery,
    keep_beyond: bool,
) -> Vec<MailRow> {
    let Some(cutoff) = page.last().map(|r| r.epoch) else {
        return page;
    };
    if !keep_beyond {
        return page;
    }
    let threaded = query.threaded();
    let keys: HashSet<&str> = page.iter().map(|r| r.key(threaded)).collect();
    let beyond: Vec<MailRow> = current
        .iter()
        .filter(|r| {
            !keys.contains(r.key(threaded))
                && match query.sort {
                    Sort::Oldest => r.epoch > cutoff,
                    Sort::Newest => r.epoch < cutoff,
                }
        })
        .cloned()
        .collect();
    let mut out = page;
    out.extend(beyond);
    out
}

pub(crate) fn without_listed(
    buffered: &[MailRow],
    page: &[MailRow],
    threaded: bool,
) -> Vec<MailRow> {
    let keys: HashSet<&str> = page.iter().map(|r| r.key(threaded)).collect();
    buffered
        .iter()
        .filter(|r| !keys.contains(r.key(threaded)))
        .cloned()
        .collect()
}

pub(crate) fn flushed(buffered: &[MailRow], rows: &[MailRow], threaded: bool) -> Vec<MailRow> {
    let keys: HashSet<&str> = buffered.iter().map(|r| r.key(threaded)).collect();
    let mut out = buffered.to_vec();
    out.extend(
        rows.iter()
            .filter(|r| !keys.contains(r.key(threaded)))
            .cloned(),
    );
    out
}
