use std::sync::Arc;

use super::query::ViewQuery;
use super::stream::Stream;
use super::{Book, changed};
use crate::Core;
use crate::search::{Outcome, SearchState, first_page, next_page};

pub(crate) async fn load(
    core: &Arc<Core>,
    account_id: &str,
    query: &ViewQuery,
    more: bool,
    force: bool,
) {
    let key = query.key();
    let proceed = core.mailbox().with_book(account_id, |b| {
        let stream = b
            .streams
            .entry(key.clone())
            .or_insert_with(|| Stream::new(query.clone()));
        if more && (stream.exhausted || stream.loading_more || stream.loading) {
            return false;
        }
        if !more && !force && (stream.loaded || stream.loading) {
            return false;
        }
        if more {
            stream.loading_more = true;
            stream.more_error = None;
        } else {
            stream.loading = true;
        }
        true
    });
    if !proceed {
        return;
    }
    changed(core, account_id);
    let worker = core.clone();
    let account = account_id.to_owned();
    let run_key = key.clone();
    let run_query = query.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        let outcome = if more {
            next_page(&worker, &account, &run_key)?
        } else {
            first_page(&worker, &account, &run_key, &run_query)?
        };
        match outcome {
            Outcome::Restart => {
                first_page(&worker, &account, &run_key, &run_query).map(|o| (o, true))
            }
            other => Ok((other, false)),
        }
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    core.mailbox()
        .with_book(account_id, |b| settle(b, &key, query, more, outcome));
    changed(core, account_id);
}

fn settle(
    book: &mut Book,
    key: &str,
    query: &ViewQuery,
    more: bool,
    outcome: Result<(Outcome, bool), String>,
) {
    let threaded = query.threaded();
    let stream = book
        .streams
        .entry(key.to_owned())
        .or_insert_with(|| Stream::new(query.clone()));
    stream.loading = false;
    stream.loading_more = false;
    stream.loaded = true;
    let (rows, has_more, append, state) = match outcome {
        Err(_) if more => {
            stream.more_error = Some(crate::api::ApiError::Request);
            return;
        }
        Err(_) => (
            Vec::new(),
            false,
            false,
            Some(SearchState {
                failed: true,
                ..SearchState::default()
            }),
        ),
        Ok((Outcome::Rejected(error), _)) => (
            Vec::new(),
            false,
            false,
            Some(SearchState {
                error: Some(error),
                ..SearchState::default()
            }),
        ),
        Ok((Outcome::Invalid(error, parsed), _)) => (
            Vec::new(),
            false,
            false,
            Some(SearchState {
                error: Some(error),
                parsed: Some(parsed),
                ..SearchState::default()
            }),
        ),
        Ok((Outcome::Restart, _)) => (Vec::new(), false, false, None),
        Ok((
            Outcome::Rows {
                rows,
                more: has_more,
                state,
            },
            restarted,
        )) => (rows, has_more, more && !restarted, state.map(|s| *s)),
    };
    let entry = book.searches.entry(key.to_owned()).or_default();
    if let Some(state) = state {
        *entry = state;
    } else if !append {
        entry.hits.clear();
    }
    let mut list: Vec<_> = if append {
        stream.rows.to_vec()
    } else {
        Vec::new()
    };
    for (row, hit) in rows {
        let row = book_row(&book.streams, key, row);
        let row_key = row.key(threaded).to_owned();
        if list
            .iter()
            .any(|r: &super::MailRow| r.key(threaded) == row_key)
        {
            continue;
        }
        entry.hits.insert(row.id.clone(), hit);
        list.push(row);
    }
    let stream = book.streams.get_mut(key).expect("search stream");
    stream.rows = Arc::new(list);
    stream.exhausted = !has_more;
    stream.next_cursor = has_more.then(String::new);
    stream.error = None;
}

fn book_row(
    streams: &std::collections::HashMap<String, Stream>,
    key: &str,
    row: super::MailRow,
) -> super::MailRow {
    streams
        .iter()
        .filter(|(k, _)| k.as_str() != key)
        .find_map(|(_, s)| s.rows.iter().find(|r| r.id == row.id))
        .map(|loaded| {
            let mut merged = loaded.clone();
            merged.thread_count = row.thread_count.or(merged.thread_count);
            merged.thread_root_id = row.thread_root_id.clone().or(merged.thread_root_id);
            merged
        })
        .unwrap_or(row)
}
