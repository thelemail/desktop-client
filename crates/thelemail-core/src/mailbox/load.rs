use std::sync::Arc;

use futures_util::future::join_all;
use tokio::sync::watch;

use super::query::{MailFolder, ViewQuery};
use super::row::{self, MailRow};
use super::stream::{self, Stream};
use super::{changed, subtree_of};
use crate::Core;
use crate::api::ApiError;
use crate::api::messages::{self, MessageListItem, Sort, ThreadListItem};

const MIRROR_SEED: usize = 200;

pub async fn ensure_loaded(core: &Arc<Core>, account_id: &str, query: &ViewQuery) {
    let settled = core.mailbox().with_book(account_id, |b| {
        b.streams
            .get(&query.key())
            .is_some_and(|s| (s.loaded && !s.seeded) || s.error.is_some())
    });
    if !settled {
        load(core, account_id, query, false, false).await;
    }
}

pub async fn retry(core: &Arc<Core>, account_id: &str, query: &ViewQuery) {
    load(core, account_id, query, false, true).await;
}

pub async fn load_more(core: &Arc<Core>, account_id: &str, query: &ViewQuery) {
    load(core, account_id, query, true, false).await;
}

pub async fn refresh(core: &Arc<Core>, account_id: &str, queries: &[ViewQuery]) {
    let mut seen: Vec<String> = Vec::new();
    let mut unique: Vec<&ViewQuery> = Vec::new();
    for query in queries {
        let key = query.key();
        if !seen.contains(&key) {
            seen.push(key);
            unique.push(query);
        }
    }
    join_all(
        unique
            .into_iter()
            .map(|q| load(core, account_id, q, false, true)),
    )
    .await;
}

pub async fn refresh_loaded(core: &Arc<Core>, account_id: &str) {
    let queries = core.mailbox().loaded_queries(account_id);
    refresh(core, account_id, &queries).await;
}

struct Ticket {
    epoch: u64,
    key: String,
    token: u64,
    first_at_start: Option<u64>,
    patch_seq_at_start: u64,
    cursor: Option<String>,
    seed: bool,
    more: bool,
}

enum Begin {
    Done,
    Wait(watch::Receiver<bool>),
    Run(Ticket, watch::Sender<bool>),
}

fn begin(core: &Core, account_id: &str, query: &ViewQuery, more: bool, force: bool) -> Begin {
    if !query.is_served() {
        return Begin::Done;
    }
    let key = query.key();
    let pending_key = format!(
        "{key}{}{}",
        if more { "|+" } else { "" },
        if force { "|f" } else { "" }
    );
    core.mailbox().with_book(account_id, |b| {
        if let Some(rx) = b.pending.get(&pending_key) {
            return Begin::Wait(rx.clone());
        }
        let before = b
            .streams
            .get(&key)
            .cloned()
            .unwrap_or_else(|| Stream::new(query.clone()));
        if more && (before.exhausted || before.next_cursor.is_none()) {
            return Begin::Done;
        }
        if !more && !force && before.loaded && !before.seeded {
            return Begin::Done;
        }
        b.token_seq += 1;
        let token = b.token_seq;
        if !more {
            b.first_page_tokens.insert(key.clone(), token);
        }
        let first_at_start = b.first_page_tokens.get(&key).copied();
        let mut next = before.clone();
        next.loading = before.loading || !more;
        next.loading_more = before.loading_more || more;
        if !more {
            next.error = None;
        }
        next.more_error = None;
        let seed = !more && !before.loaded;
        b.streams.insert(key.clone(), next);
        let (tx, rx) = watch::channel(false);
        b.pending.insert(pending_key.clone(), rx);
        Begin::Run(
            Ticket {
                epoch: b.epoch,
                key,
                token,
                first_at_start,
                patch_seq_at_start: b.patch_seq,
                cursor: if more { before.next_cursor } else { None },
                seed,
                more,
            },
            tx,
        )
    })
}

impl Ticket {
    fn current(&self, book: &super::Book) -> bool {
        let first = book.first_page_tokens.get(&self.key).copied();
        if self.more {
            first == self.first_at_start
        } else {
            first == Some(self.token)
        }
    }
}

async fn load(core: &Arc<Core>, account_id: &str, query: &ViewQuery, more: bool, force: bool) {
    if query.is_search() {
        super::searching::load(core, account_id, query, more, force).await;
        return;
    }
    if !core.auth().has_token(account_id)
        && matches!(
            core.auth().fresh(core.net(), account_id).await,
            Err(ApiError::SessionLost)
        )
    {
        return;
    }
    let (ticket, done) = match begin(core, account_id, query, more, force) {
        Begin::Done => return,
        Begin::Wait(mut rx) => {
            let _ = rx.wait_for(|v| *v).await;
            return;
        }
        Begin::Run(ticket, tx) => (ticket, tx),
    };
    changed(core, account_id);
    if ticket.seed {
        seed(core, account_id, query, &ticket).await;
    }
    let result = fetch(core, account_id, query, ticket.cursor.clone()).await;
    let rows = match result {
        Ok((items, next_cursor)) => {
            let stale = core
                .mailbox()
                .with_live(account_id, ticket.epoch, |b| !ticket.current(b))
                .unwrap_or(true);
            if stale {
                None
            } else {
                Some((decrypt(core, account_id, items).await, next_cursor))
            }
        }
        Err(err) => {
            fail(core, account_id, query, &ticket, err).await;
            None
        }
    };
    if let Some((rows, next_cursor)) = rows {
        succeed(core, account_id, query, &ticket, rows, next_cursor);
    }
    let pending_key = format!(
        "{}{}{}",
        ticket.key,
        if more { "|+" } else { "" },
        if force { "|f" } else { "" }
    );
    core.mailbox().with_live(account_id, ticket.epoch, |b| {
        b.pending.remove(&pending_key);
    });
    let _ = done.send(true);
    changed(core, account_id);
}

type Page = (
    Vec<(MessageListItem, Option<ThreadListItem>)>,
    Option<String>,
);

async fn fetch(
    core: &Arc<Core>,
    account_id: &str,
    query: &ViewQuery,
    cursor: Option<String>,
) -> Result<Page, ApiError> {
    let Some(mut params) = query.params() else {
        return Ok((Vec::new(), None));
    };
    params.cursor = cursor;
    if query.threaded() {
        let page = messages::list_threads(core.api(), account_id, &params).await?;
        Ok((
            page.items
                .into_iter()
                .map(|t| (t.latest.clone(), Some(t)))
                .collect(),
            page.next_cursor,
        ))
    } else {
        let page = messages::list_messages(core.api(), account_id, &params).await?;
        Ok((
            page.items.into_iter().map(|i| (i, None)).collect(),
            page.next_cursor,
        ))
    }
}

async fn decrypt(
    core: &Arc<Core>,
    account_id: &str,
    items: Vec<(MessageListItem, Option<ThreadListItem>)>,
) -> Vec<MailRow> {
    let worker = core.clone();
    let account = account_id.to_owned();
    tokio::task::spawn_blocking(move || {
        items
            .iter()
            .map(|(item, thread)| {
                let row = row::decrypt_item(worker.keystore(), &account, item);
                match thread {
                    Some(t) => row.with_thread(t),
                    None => row,
                }
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

async fn mirror_rows(core: &Arc<Core>, account_id: &str, query: &ViewQuery) -> Vec<MailRow> {
    if !query.direct
        && matches!(query.folder, MailFolder::Folder(_) | MailFolder::Label(_))
        && !core.collections().is_loaded(account_id)
    {
        let core = core.clone();
        let account = account_id.to_owned();
        tokio::spawn(async move { crate::collections::load(&core, &account).await });
    }
    let subtree = subtree_of(core, account_id);
    let Some(view) = query.mirror_view(&subtree) else {
        return Vec::new();
    };
    let worker = core.clone();
    let account = account_id.to_owned();
    tokio::task::spawn_blocking(move || {
        worker
            .mirror()
            .with_conn(&account, |conn| {
                thelemail_store::view::list_view(conn, &view, MIRROR_SEED)
                    .map_err(|e| e.to_string())
            })
            .unwrap_or_default()
            .into_iter()
            .map(MailRow::from_mirror)
            .collect()
    })
    .await
    .unwrap_or_default()
}

async fn seed(core: &Arc<Core>, account_id: &str, query: &ViewQuery, ticket: &Ticket) {
    let rows = mirror_rows(core, account_id, query).await;
    if rows.is_empty() {
        return;
    }
    let seeded = core.mailbox().with_live(account_id, ticket.epoch, |b| {
        if !ticket.current(b) {
            return false;
        }
        let patched_at = b.patched_at.clone();
        let Some(stream) = b.streams.get_mut(&ticket.key) else {
            return false;
        };
        if stream.loaded {
            return false;
        }
        let rows =
            stream::keep_local_edits(&stream.rows, rows, &patched_at, ticket.patch_seq_at_start);
        stream.rows = Arc::new(rows);
        stream.loaded = true;
        stream.seeded = true;
        true
    });
    if seeded == Some(true) {
        changed(core, account_id);
    }
}

fn succeed(
    core: &Arc<Core>,
    account_id: &str,
    query: &ViewQuery,
    ticket: &Ticket,
    rows: Vec<MailRow>,
    next_cursor: Option<String>,
) {
    core.mailbox().with_live(account_id, ticket.epoch, |b| {
        if !ticket.current(b) {
            return;
        }
        let threaded = query.threaded();
        let current = b
            .streams
            .get(&ticket.key)
            .cloned()
            .unwrap_or_else(|| Stream::new(query.clone()));
        let fresh = stream::keep_local_edits(
            &current.rows,
            rows,
            &b.patched_at,
            ticket.patch_seq_at_start,
        );
        let merged = if ticket.more {
            stream::merge_more(&current.rows, fresh.clone(), threaded)
        } else {
            stream::reconcile_first_page(&current.rows, fresh.clone(), query, !current.seeded)
        };
        if !ticket.more
            && let Some(buffered) = b.pending_new.get(&ticket.key)
        {
            let newest = (query.sort == Sort::Newest)
                .then(|| fresh.first().map(|r| r.epoch))
                .flatten();
            let kept: Vec<MailRow> = stream::without_listed(buffered, &fresh, threaded)
                .into_iter()
                .filter(|r| newest.is_none_or(|top| r.epoch > top))
                .collect();
            if kept.is_empty() {
                b.pending_new.remove(&ticket.key);
            } else {
                b.pending_new.insert(ticket.key.clone(), kept);
            }
        }
        let next = Stream {
            rows: Arc::new(merged),
            exhausted: next_cursor.is_none(),
            next_cursor,
            loaded: true,
            loading: if ticket.more { current.loading } else { false },
            loading_more: false,
            error: if ticket.more { current.error } else { None },
            more_error: None,
            missing: false,
            offline: false,
            seeded: if ticket.more { current.seeded } else { false },
            query: current.query,
        };
        b.streams.insert(ticket.key.clone(), next);
    });
}

async fn fail(
    core: &Arc<Core>,
    account_id: &str,
    query: &ViewQuery,
    ticket: &Ticket,
    err: ApiError,
) {
    let stale = core
        .mailbox()
        .with_live(account_id, ticket.epoch, |b| !ticket.current(b))
        .unwrap_or(true);
    if stale {
        return;
    }
    let fallback = if !ticket.more && !matches!(err, ApiError::NotFound(_)) {
        let current = core.mailbox().with_live(account_id, ticket.epoch, |b| {
            b.streams.get(&ticket.key).map(|s| (s.loaded, s.seeded))
        });
        match current.flatten() {
            Some((false, _)) => Some(mirror_rows(core, account_id, query).await),
            Some((true, true)) => Some(Vec::new()),
            _ => None,
        }
    } else {
        None
    };
    core.mailbox().with_live(account_id, ticket.epoch, |b| {
        if !ticket.current(b) {
            return;
        }
        let Some(stream) = b.streams.get_mut(&ticket.key) else {
            return;
        };
        if ticket.more {
            stream.loading_more = false;
            stream.more_error = Some(err);
            return;
        }
        if matches!(err, ApiError::NotFound(_)) {
            stream.rows = Arc::default();
            stream.exhausted = true;
            stream.loaded = true;
            stream.loading = false;
            stream.loading_more = false;
            stream.error = None;
            stream.missing = true;
            stream.seeded = false;
            return;
        }
        let offline_rows = match fallback {
            Some(rows) if !rows.is_empty() && !stream.loaded => Some(rows),
            Some(_) if stream.seeded => Some(stream.rows.to_vec()),
            _ => None,
        };
        if let Some(rows) = offline_rows {
            stream.rows = Arc::new(rows);
            stream.exhausted = true;
            stream.loaded = true;
            stream.loading = false;
            stream.loading_more = false;
            stream.error = None;
            stream.offline = true;
            stream.seeded = false;
            return;
        }
        stream.loading = false;
        stream.loading_more = false;
        stream.error = Some(err);
    });
}
