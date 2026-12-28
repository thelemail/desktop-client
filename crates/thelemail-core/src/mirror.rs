use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::{StreamExt, stream};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use thelemail_keystore::Keystore;
use thelemail_store::index::{IndexedParty, recipient_role};
use thelemail_store::list::{MirrorMessage, MirrorRow, get_message, get_thread, list_mailbox};
use thelemail_store::trust::{DomainAuth, StoredVerdict};
use thelemail_store::{account_db_path, open_account_db};
use tokio::sync::Notify;

use crate::api::messages::{
    BODY_BATCH_LIMIT, BatchedBody, BodyStatus, MessageListItem, MessageListResponse, fetch_bodies,
};
use crate::api::{Api, ApiError, Call};
use crate::trust::verify::{KeyLookup, SenderKeys, sender_keys, wants_keys};
use crate::{Core, CoreEvent, keychain, trust};

const SCOPES: &[&str] = &["inbox", "archive", "folder", "spam", "trash"];
const PAGE_LIMIT: u32 = 100;
const BODY_CONCURRENCY: usize = 4;

const DELTA_SCOPE: &str = "__delta__";
const DELTA_LIMIT: u32 = 200;
const SHUTTING_DOWN: &str = "the mirror is shutting down";
const RETRY_LIMIT: i64 = 2000;
const BODY_PAGE: i64 = 5000;
const PRUNE_BATCH: i64 = 500;
pub const ALL_MAIL: &str = "all";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessageChangesResponse {
    changes: Vec<MessageChange>,
    next_cursor: String,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    resync_required: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageChange {
    id: String,
    #[serde(default)]
    deleted: bool,
    #[serde(default)]
    message: Option<MessageListItem>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
struct MessagePreview {
    #[serde(default)]
    subject: String,
    #[serde(default)]
    sender: PreviewParty,
    #[serde(default)]
    snippet: String,
    #[serde(default)]
    display_date: String,
    #[serde(default)]
    recipients: Vec<PreviewParty>,
    #[serde(default)]
    delivered_to: String,
    #[serde(default)]
    reply_to: Vec<PreviewParty>,
    #[serde(default, deserialize_with = "lenient_flags")]
    flags: PreviewFlags,
}

#[derive(Debug, Default)]
struct PreviewFlags {
    bimi_domain: Option<String>,
    auth: DomainAuth,
}

fn auth_value(auth: Option<&serde_json::Value>, key: &str) -> Option<String> {
    auth?
        .get(key)?
        .as_str()
        .map(|v| v.trim().to_lowercase())
        .filter(|v| !v.is_empty())
}

fn lenient_flags<'de, D: serde::Deserializer<'de>>(de: D) -> Result<PreviewFlags, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    let domain = value
        .get("bimi_domain")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let auth = value.get("auth").filter(|a| a.is_object());
    Ok(PreviewFlags {
        bimi_domain: domain,
        auth: DomainAuth {
            spf: auth_value(auth, "spf"),
            dkim: auth_value(auth, "dkim"),
            dmarc: auth_value(auth, "dmarc"),
        },
    })
}

#[derive(Debug, Deserialize, Serialize, Default, Clone)]
struct PreviewParty {
    #[serde(default)]
    display: String,
    #[serde(default)]
    address: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    offsite: bool,
    #[serde(default, skip_serializing)]
    kind: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    pub account_id: String,
    pub scope: String,
    pub phase: String,
    pub previews_done: u64,
    pub bodies_done: u64,
    pub bodies_total: u64,
    pub complete: bool,
}

pub struct Mirror {
    connections: Mutex<HashMap<String, Connection>>,
    running: Mutex<HashMap<String, bool>>,
    wakers: Mutex<HashMap<String, Arc<Notify>>>,
    pokes: Mutex<HashSet<String>>,
    watching: Mutex<HashMap<String, bool>>,
    notify_armed: Mutex<HashMap<String, bool>>,
    retry_wanted: Mutex<HashSet<String>>,
    backfill_wanted: Mutex<HashSet<String>>,
    closed: AtomicBool,
    started_at: i64,
}

impl Default for Mirror {
    fn default() -> Self {
        Self {
            connections: Mutex::default(),
            running: Mutex::default(),
            wakers: Mutex::default(),
            pokes: Mutex::default(),
            watching: Mutex::default(),
            notify_armed: Mutex::default(),
            retry_wanted: Mutex::default(),
            backfill_wanted: Mutex::default(),
            closed: AtomicBool::new(false),
            started_at: now_unix(),
        }
    }
}

impl Mirror {
    pub fn root() -> PathBuf {
        crate::paths::data_root()
    }

    pub fn list(
        &self,
        account_id: &str,
        mailbox: &str,
        direction: Option<&str>,
        folder_id: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<MirrorRow>, String> {
        crate::ids::account_id(account_id)?;
        self.with_conn(account_id, |conn| {
            list_mailbox(conn, mailbox, direction, folder_id, limit.unwrap_or(200))
                .map_err(|e| e.to_string())
        })
    }

    pub fn message(
        &self,
        account_id: &str,
        message_id: &str,
    ) -> Result<Option<MirrorMessage>, String> {
        crate::ids::account_id(account_id)?;
        let now = now_iso();
        self.with_conn(account_id, |conn| {
            get_message(conn, message_id, &now).map_err(|e| e.to_string())
        })
    }

    pub fn thread(&self, account_id: &str, message_id: &str) -> Result<Vec<MirrorMessage>, String> {
        crate::ids::account_id(account_id)?;
        let now = now_iso();
        self.with_conn(account_id, |conn| {
            get_thread(conn, message_id, &now).map_err(|e| e.to_string())
        })
    }

    pub fn open(&self, account_id: &str) -> Result<(), String> {
        crate::ids::account_id(account_id)?;
        let mut conns = self.connections.lock().expect("mirror connections");
        if self.closed.load(Ordering::SeqCst) {
            return Err(SHUTTING_DOWN.to_owned());
        }
        if conns.contains_key(account_id) {
            return Ok(());
        }
        let key = keychain::ensure_db_key(account_id)?;
        let path = account_db_path(&Self::root(), account_id).map_err(|e| e.to_string())?;
        let conn = open_account_db(&path, &key, account_id).map_err(|e| e.to_string())?;
        conns.insert(account_id.to_owned(), conn);
        Ok(())
    }

    pub fn purge(&self, account_id: &str) -> Result<(), String> {
        crate::ids::account_id(account_id)?;
        self.close(account_id);
        self.stop_watch(account_id);
        self.running
            .lock()
            .expect("mirror running")
            .remove(account_id);
        self.notify_armed
            .lock()
            .expect("mirror notify")
            .remove(account_id);
        self.wakers
            .lock()
            .expect("mirror wakers")
            .remove(account_id);
        self.retry_wanted
            .lock()
            .expect("mirror retries")
            .remove(account_id);
        self.backfill_wanted
            .lock()
            .expect("mirror backfills")
            .remove(account_id);

        let dir = Self::root().join("accounts").join(account_id);
        if !dir.starts_with(Self::root().join("accounts")) {
            return Err("refusing to remove a path outside the account store".to_owned());
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }

    pub fn set_date_floor(&self, account_id: &str, floor: Option<&str>) -> Result<(), String> {
        self.with_conn(account_id, |conn| {
            conn.execute(
                "INSERT INTO sync_state (scope, date_floor) VALUES ('__scope__', ?1) \
                 ON CONFLICT(scope) DO UPDATE SET date_floor = excluded.date_floor",
                rusqlite::params![floor],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn prune_below(&self, account_id: &str, floor: &str) -> Result<usize, String> {
        crate::ids::account_id(account_id)?;
        self.with_conn(account_id, |conn| prune_below(conn, floor))
    }

    pub fn date_floor(&self, account_id: &str) -> Result<Option<String>, String> {
        self.with_conn(account_id, |conn| {
            Ok(conn
                .query_row(
                    "SELECT date_floor FROM sync_state WHERE scope = '__scope__'",
                    [],
                    |r| r.get::<_, Option<String>>(0),
                )
                .unwrap_or(None))
        })
    }

    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let watched: Vec<String> = {
            let mut watching = self.watching.lock().expect("mirror watching");
            watching.values_mut().for_each(|w| *w = false);
            watching.keys().cloned().collect()
        };
        for account_id in watched {
            self.waker(&account_id).notify_one();
        }
        let drained: Vec<(String, Connection)> = self
            .connections
            .lock()
            .expect("mirror connections")
            .drain()
            .collect();
        for (account_id, conn) in drained {
            if let Err((_, err)) = conn.close() {
                tracing::warn!("mirror: closing {account_id} on shutdown failed: {err}");
            }
        }
    }

    pub fn close(&self, account_id: &str) {
        self.connections
            .lock()
            .expect("mirror connections")
            .remove(account_id);
    }

    fn begin_poke(&self, account_id: &str) -> bool {
        self.pokes
            .lock()
            .expect("mirror pokes")
            .insert(account_id.to_owned())
    }

    fn finish_poke(&self, account_id: &str) {
        self.pokes.lock().expect("mirror pokes").remove(account_id);
        if self.is_watching(account_id) {
            self.waker(account_id).notify_one();
        }
    }

    pub fn waker(&self, account_id: &str) -> Arc<Notify> {
        self.wakers
            .lock()
            .expect("mirror wakers")
            .entry(account_id.to_owned())
            .or_default()
            .clone()
    }

    pub fn arm_notifications(&self, account_id: &str) {
        self.notify_armed
            .lock()
            .expect("mirror notify")
            .insert(account_id.to_owned(), true);
    }

    fn notifications_armed(&self, account_id: &str) -> bool {
        self.notify_armed
            .lock()
            .expect("mirror notify")
            .get(account_id)
            .copied()
            .unwrap_or(false)
    }

    fn claim_watch(&self, account_id: &str) -> bool {
        let mut watching = self.watching.lock().expect("mirror watching");
        if watching.get(account_id).copied().unwrap_or(false) {
            return false;
        }
        watching.insert(account_id.to_owned(), true);
        true
    }

    pub fn stop_watch(&self, account_id: &str) {
        self.watching
            .lock()
            .expect("mirror watching")
            .insert(account_id.to_owned(), false);
    }

    fn is_watching(&self, account_id: &str) -> bool {
        self.watching
            .lock()
            .expect("mirror watching")
            .get(account_id)
            .copied()
            .unwrap_or(false)
    }

    pub fn adopt_connection(&self, account_id: &str, conn: Connection) -> Result<(), String> {
        crate::ids::account_id(account_id)?;
        let mut conns = self.connections.lock().expect("mirror connections");
        if self.closed.load(Ordering::SeqCst) {
            return Err(SHUTTING_DOWN.to_owned());
        }
        conns.insert(account_id.to_owned(), conn);
        Ok(())
    }

    pub fn take_connection(&self, account_id: &str) -> Option<Connection> {
        self.connections
            .lock()
            .expect("mirror connections")
            .remove(account_id)
    }

    pub fn with_conn<T>(
        &self,
        account_id: &str,
        f: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let conns = self.connections.lock().expect("mirror connections");
        let conn = conns.get(account_id).ok_or("mirror is not open")?;
        f(conn)
    }

    fn is_running(&self, account_id: &str) -> bool {
        self.running
            .lock()
            .expect("mirror running")
            .get(account_id)
            .copied()
            .unwrap_or(false)
    }

    fn claim(&self, account_id: &str) -> bool {
        let mut running = self.running.lock().expect("mirror running");
        if running.get(account_id).copied().unwrap_or(false) {
            return false;
        }
        running.insert(account_id.to_owned(), true);
        true
    }

    fn want_retry(&self, account_id: &str) {
        self.retry_wanted
            .lock()
            .expect("mirror retries")
            .insert(account_id.to_owned());
    }

    fn retry_pending(&self, account_id: &str) -> bool {
        self.retry_wanted
            .lock()
            .expect("mirror retries")
            .contains(account_id)
    }

    fn take_retry(&self, account_id: &str) -> bool {
        self.retry_wanted
            .lock()
            .expect("mirror retries")
            .remove(account_id)
    }

    fn defer_retry(&self, account_id: &str) {
        self.want_retry(account_id);
        self.release(account_id);
    }

    fn release_wanting_retry(&self, account_id: &str) -> bool {
        self.release(account_id);
        self.retry_pending(account_id)
    }

    fn want_backfill(&self, account_id: &str) {
        self.backfill_wanted
            .lock()
            .expect("mirror backfills")
            .insert(account_id.to_owned());
    }

    fn take_backfill(&self, account_id: &str) -> bool {
        self.backfill_wanted
            .lock()
            .expect("mirror backfills")
            .remove(account_id)
    }

    fn release(&self, account_id: &str) {
        self.running
            .lock()
            .expect("mirror running")
            .insert(account_id.to_owned(), false);
    }
}

fn upsert_message(
    conn: &Connection,
    item: &MessageListItem,
    preview: &MessagePreview,
    decrypted: bool,
) -> rusqlite::Result<()> {
    let recipients = recipients_json(preview);
    let reply_to = reply_to_json(preview);
    let labels_json = serde_json::to_string(&item.label_ids).unwrap_or_else(|_| "[]".to_owned());
    let now = now_iso();

    conn.execute(
        "INSERT INTO messages (id, direction, source, mailbox_state, starred, read, stored_at, \
          body_size_bytes, attachment_count, thread_root_id, subject, sender_display, \
          sender_address, recipients_json, snippet, display_date, preview_state, synced_at, \
          delivered_to, encrypted, signature_status, signer_key_fingerprint, signer_delegation_id, \
          folder_id, labels_json, returns_to_archive, attested_sender_address, reply_to_json, \
          bimi_domain, auth_spf, auth_dkim, auth_dmarc) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23, \
          ?24,?25,?26,?27,?28,?29,?30,?31,?32) \
         ON CONFLICT(id) DO UPDATE SET \
          trust_tier=CASE WHEN messages.source IS excluded.source \
            AND messages.encrypted IS excluded.encrypted \
            AND messages.signature_status IS excluded.signature_status \
            AND messages.signer_key_fingerprint IS excluded.signer_key_fingerprint \
            AND messages.signer_delegation_id IS excluded.signer_delegation_id \
            AND messages.attested_sender_address IS excluded.attested_sender_address \
            AND (excluded.preview_state <> 'ok' OR (messages.sender_address IS excluded.sender_address \
              AND messages.auth_spf IS excluded.auth_spf AND messages.auth_dkim IS excluded.auth_dkim \
              AND messages.auth_dmarc IS excluded.auth_dmarc)) \
            THEN messages.trust_tier ELSE NULL END, \
          auth_spf=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.auth_spf ELSE excluded.auth_spf END, \
          auth_dkim=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.auth_dkim ELSE excluded.auth_dkim END, \
          auth_dmarc=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.auth_dmarc ELSE excluded.auth_dmarc END, \
          mailbox_state=excluded.mailbox_state, starred=excluded.starred, read=excluded.read, \
          attachment_count=excluded.attachment_count, thread_root_id=excluded.thread_root_id, \
          subject=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.subject ELSE excluded.subject END, \
          sender_display=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.sender_display ELSE excluded.sender_display END, \
          sender_address=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.sender_address ELSE excluded.sender_address END, \
          recipients_json=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.recipients_json ELSE excluded.recipients_json END, \
          snippet=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.snippet ELSE excluded.snippet END, \
          display_date=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.display_date ELSE excluded.display_date END, \
          preview_state=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.preview_state ELSE excluded.preview_state END, \
          delivered_to=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.delivered_to ELSE excluded.delivered_to END, \
          reply_to_json=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.reply_to_json ELSE excluded.reply_to_json END, \
          bimi_domain=CASE WHEN excluded.preview_state <> 'ok' AND messages.preview_state = 'ok' THEN messages.bimi_domain ELSE excluded.bimi_domain END, \
          deleted=0, synced_at=excluded.synced_at, encrypted=excluded.encrypted, \
          signature_status=excluded.signature_status, \
          signer_key_fingerprint=excluded.signer_key_fingerprint, \
          signer_delegation_id=excluded.signer_delegation_id, \
          folder_id=excluded.folder_id, labels_json=excluded.labels_json, \
          returns_to_archive=excluded.returns_to_archive, \
          attested_sender_address=excluded.attested_sender_address \
         WHERE messages.dirty = 0",
        params![
            item.id,
            item.direction,
            item.source,
            item.mailbox_state,
            item.starred as i64,
            item.read as i64,
            item.stored_at,
            item.body_size_bytes,
            item.attachment_count,
            item.thread_root_id,
            preview.subject,
            preview.sender.display,
            preview.sender.address,
            recipients,
            preview.snippet,
            preview.display_date,
            if decrypted { "ok" } else { "undecryptable" },
            now,
            preview.delivered_to,
            item.encrypted as i64,
            item.signature_status,
            item.signer_key_fingerprint,
            item.signer_delegation_id,
            item.folder_id,
            labels_json,
            item.returns_to_archive as i64,
            item.attested_sender.as_ref().map(|a| a.address.as_str()),
            reply_to,
            preview_bimi_domain(item, preview),
            preview.flags.auth.spf,
            preview.flags.auth.dkim,
            preview.flags.auth.dmarc,
        ],
    )?;

    if decrypted {
        set_participants(conn, &item.id, preview)?;
    }
    reindex(conn, &item.id)
}

fn set_participants(conn: &Connection, id: &str, preview: &MessagePreview) -> rusqlite::Result<()> {
    let parties: Vec<IndexedParty> = preview
        .recipients
        .iter()
        .filter(|r| !r.address.trim().is_empty())
        .map(|r| IndexedParty {
            role: recipient_role(&r.kind),
            name: r.display.clone(),
            address: r.address.trim().to_owned(),
        })
        .collect();
    thelemail_store::index::set_participants(conn, id, &parties).map_err(store_sql)
}

fn store_sql(err: thelemail_store::StoreError) -> rusqlite::Error {
    match err {
        thelemail_store::StoreError::Sqlite(e) => e,
        other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
    }
}

fn reindex(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    thelemail_store::index::refresh(conn, id)
        .map(|_| ())
        .map_err(store_sql)
}

fn recipients_json(preview: &MessagePreview) -> String {
    serde_json::to_string(
        &preview
            .recipients
            .iter()
            .map(|r| r.address.clone())
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".to_owned())
}

fn reply_to_json(preview: &MessagePreview) -> String {
    serde_json::to_string(
        &preview
            .reply_to
            .iter()
            .filter(|p| !p.address.trim().is_empty())
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".to_owned())
}

fn apply_retried_preview(
    conn: &Connection,
    message_id: &str,
    preview: &MessagePreview,
) -> rusqlite::Result<bool> {
    let recipients = recipients_json(preview);
    let updated = conn.execute(
        "UPDATE messages SET subject=?2, sender_display=?3, sender_address=?4, \
          recipients_json=?5, snippet=?6, display_date=?7, delivered_to=?8, reply_to_json=?9, \
          preview_state='ok' \
         WHERE id=?1 AND preview_state='undecryptable' AND dirty=0 AND deleted=0",
        params![
            message_id,
            preview.subject,
            preview.sender.display,
            preview.sender.address,
            recipients,
            preview.snippet,
            preview.display_date,
            preview.delivered_to,
            reply_to_json(preview),
        ],
    )?;
    if updated == 0 {
        return Ok(false);
    }
    set_participants(conn, message_id, preview)?;
    reindex(conn, message_id)?;
    Ok(true)
}

fn undecryptable_messages(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id FROM messages WHERE preview_state = 'undecryptable' AND deleted = 0 \
             AND dirty = 0 ORDER BY stored_at DESC LIMIT ?1",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([RETRY_LIMIT], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

pub async fn retry_undecryptable(core: Arc<Core>, account_id: String) {
    let mirror = core.mirror();
    mirror.want_retry(&account_id);
    if !mirror.claim(&account_id) {
        return;
    }
    while mirror.take_retry(&account_id) {
        if retry_pass(&core, &account_id).await == RetryPass::Deferred {
            mirror.defer_retry(&account_id);
            return;
        }
    }
    release_and_hand_off(&core, &account_id);
}

#[derive(PartialEq, Eq)]
enum RetryPass {
    Done,
    Deferred,
}

async fn retry_pass(core: &Arc<Core>, account_id: &str) -> RetryPass {
    let api = core.api();
    let ks = core.keystore();
    let mirror = core.mirror();
    if core.auth().is_lost(account_id) {
        return RetryPass::Deferred;
    }
    let Ok(ids) = mirror.with_conn(account_id, undecryptable_messages) else {
        return RetryPass::Deferred;
    };
    if ids.is_empty() {
        return RetryPass::Done;
    }

    let mut recovered = 0usize;
    for chunk in ids.chunks(BODY_BATCH) {
        let pending: Vec<_> = chunk
            .iter()
            .map(|id| async {
                let detail = get_detail(api, account_id, id).await;
                (id.clone(), detail)
            })
            .collect();
        let results: Vec<_> = stream::iter(pending)
            .buffer_unordered(BODY_CONCURRENCY)
            .collect()
            .await;

        let mut expired = false;
        for (id, detail) in results {
            let encrypted = match detail {
                Ok(detail) => detail.encrypted_preview,
                Err(err) => {
                    expired |= err == SESSION_EXPIRED;
                    None
                }
            };
            let Some(encrypted) = encrypted else {
                continue;
            };
            let (preview, decrypted) = decrypt_preview(ks, account_id, &encrypted);
            if !decrypted {
                continue;
            }
            match mirror.with_conn(account_id, |conn| {
                apply_retried_preview(conn, &id, &preview).map_err(|e| e.to_string())
            }) {
                Ok(true) => recovered += 1,
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!(
                        "mirror: storing a recovered preview for {account_id} failed: {err}"
                    );
                    return RetryPass::Done;
                }
            }
        }
        if expired {
            return RetryPass::Deferred;
        }
    }

    if recovered == 0 {
        return RetryPass::Done;
    }
    tracing::info!("mirror: recovered {recovered} preview(s) for {account_id} after a key change");
    core.emit(CoreEvent::MirrorChanged {
        account_id: account_id.to_string(),
        arrived: 0,
    });
    if let Err(err) = prefetch_bodies(api, ks, mirror, account_id, Some(core), |_, _| {}).await {
        tracing::warn!("mirror: fetching recovered bodies for {account_id} failed: {err}");
    }
    if let Err(err) = trust::derive_pending(core, account_id).await {
        tracing::warn!("mirror: deriving trust for {account_id} failed: {err}");
    }
    RetryPass::Done
}

pub fn start_sync(core: &Arc<Core>, account_id: &str) -> Result<(), String> {
    crate::ids::account_id(account_id)?;
    let core = core.clone();
    let account_id = account_id.to_owned();
    tokio::spawn(async move {
        if !crate::productkeys::verify_or_clear(&core, &account_id).await {
            return;
        }
        let attaching = core.clone();
        let id = account_id.clone();
        match tokio::task::spawn_blocking(move || crate::search_index::ensure(&attaching, &id))
            .await
        {
            Ok(Ok(())) => {
                let first = crate::search_share::start(&core, &account_id);
                let (core, account_id) = (core.clone(), account_id.clone());
                tokio::spawn(async move {
                    crate::search_share::hydrated(first).await;
                    crate::search_index::catch_up(core.clone(), account_id.clone()).await;
                    crate::attachment_text::kick(&core, &account_id);
                    crate::semantic::start(&core, &account_id);
                });
            }
            Ok(Err(err)) => tracing::warn!("mirror: search index not open: {err:?}"),
            Err(err) => tracing::warn!("mirror: opening the search index failed: {err}"),
        }
        tokio::spawn(crate::mailbox::block::reindex_blocked(
            core.clone(),
            account_id.clone(),
        ));
        tokio::spawn(backfill(core.clone(), account_id.clone()));
        tokio::spawn(watch_inbox(core, account_id));
    });
    Ok(())
}

pub fn now_iso() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_default()
}

pub async fn backfill(core: Arc<Core>, account_id: String) {
    let mirror = core.mirror();
    if !mirror.claim(&account_id) {
        return;
    }
    if has_delta_token(mirror, &account_id) {
        mirror.arm_notifications(&account_id);
    }

    core.search().listing(&account_id, true);
    for scope in SCOPES {
        let ks = core.keystore();
        let mirror = core.mirror();
        let result = sync_scope(core.api(), ks, mirror, &account_id, scope, |done| {
            core.emit(CoreEvent::MirrorProgress(SyncProgress {
                account_id: account_id.clone(),
                scope: scope.to_string(),
                phase: "previews".to_owned(),
                previews_done: done,
                bodies_done: 0,
                bodies_total: 0,
                complete: false,
            }));
        })
        .await;
        match result {
            Ok((_, fresh)) => announce(&core, &account_id, &fresh),
            Err(err) => {
                core.emit(CoreEvent::MirrorError {
                    account_id: account_id.to_string(),
                    scope: Some(scope.to_string()),
                    error: err.to_string(),
                });
            }
        }
    }
    core.search().listing(&account_id, false);

    core.mirror().arm_notifications(&account_id);
    crate::search_share::barrier(&core, &account_id).await;

    {
        let ks = core.keystore();
        let mirror = core.mirror();
        let result = prefetch_bodies(
            core.api(),
            ks,
            mirror,
            &account_id,
            Some(&core),
            |done, total| {
                core.emit(CoreEvent::MirrorProgress(SyncProgress {
                    account_id: account_id.clone(),
                    scope: "all".to_owned(),
                    phase: "bodies".to_owned(),
                    previews_done: 0,
                    bodies_done: done,
                    bodies_total: total,
                    complete: false,
                }));
            },
        )
        .await;
        if let Err(err) = result {
            core.emit(CoreEvent::MirrorError {
                account_id: account_id.to_string(),
                scope: None,
                error: err.to_string(),
            });
        }
    }

    if let Err(err) = trust::derive_pending(&core, &account_id).await {
        tracing::warn!("mirror: deriving trust for {account_id} failed: {err}");
    }

    core.emit(CoreEvent::MirrorProgress(SyncProgress {
        account_id: account_id.clone(),
        scope: "all".to_owned(),
        phase: "idle".to_owned(),
        previews_done: 0,
        bodies_done: 0,
        bodies_total: 0,
        complete: true,
    }));
    release_and_hand_off(&core, &account_id);
}

fn release_and_hand_off(core: &Arc<Core>, account_id: &str) {
    let mirror = core.mirror();
    if mirror.release_wanting_retry(account_id) {
        tokio::spawn(retry_undecryptable(core.clone(), account_id.to_owned()));
    }
    if mirror.take_backfill(account_id) {
        tokio::spawn(backfill(core.clone(), account_id.to_owned()));
    }
}

async fn prefetch_arrivals(core: &Arc<Core>, account_id: &str) {
    let mirror = core.mirror();
    if mirror.with_conn(account_id, pending_count).unwrap_or(0) == 0 || !mirror.claim(account_id) {
        return;
    }
    let result = prefetch_bodies(
        core.api(),
        core.keystore(),
        mirror,
        account_id,
        Some(core),
        |_, _| {},
    )
    .await;
    if let Err(err) = result {
        tracing::warn!("mirror: fetching new bodies for {account_id} failed: {err}");
    }
    release_and_hand_off(core, account_id);
}

pub fn request_backfill(core: &Arc<Core>, account_id: &str) {
    core.mirror().want_backfill(account_id);
    if !core.mirror().is_running(account_id) {
        core.mirror().take_backfill(account_id);
        tokio::spawn(backfill(core.clone(), account_id.to_owned()));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeChange {
    Same,
    Narrower,
    Wider,
}

pub fn scope_change(old: Option<&str>, new: &str) -> ScopeChange {
    let old = old.unwrap_or(ALL_MAIL);
    if old == new {
        return ScopeChange::Same;
    }
    match (old == ALL_MAIL, new == ALL_MAIL) {
        (true, false) => ScopeChange::Narrower,
        (false, true) => ScopeChange::Wider,
        _ if new > old => ScopeChange::Narrower,
        _ => ScopeChange::Wider,
    }
}

pub async fn change_scope(
    core: Arc<Core>,
    account_id: String,
    floor: String,
) -> Result<(), String> {
    crate::ids::account_id(&account_id)?;
    let worker = core.clone();
    let id = account_id.clone();
    let change = tokio::task::spawn_blocking(move || -> Result<ScopeChange, String> {
        let mirror = worker.mirror();
        let old = mirror.date_floor(&id)?;
        mirror.set_date_floor(&id, Some(&floor))?;
        let change = scope_change(old.as_deref(), &floor);
        if change == ScopeChange::Narrower {
            let pruned = mirror.prune_below(&id, &floor)?;
            tracing::info!("mirror: pruned {pruned} message(s) below {floor} for {id}");
        }
        Ok(change)
    })
    .await
    .map_err(|e| e.to_string())??;

    match change {
        ScopeChange::Same => {}
        ScopeChange::Narrower => core.emit(CoreEvent::MirrorChanged {
            account_id,
            arrived: 0,
        }),
        ScopeChange::Wider => request_backfill(&core, &account_id),
    }
    Ok(())
}

pub fn apply_page(
    conn: &Connection,
    ks: &Keystore,
    account_id: &str,
    scope: &str,
    items: &[MessageListItem],
    next_cursor: &Option<String>,
    since: i64,
) -> Result<Vec<crate::notify::NewMail>, String> {
    let mut fresh = Vec::new();
    for item in items {
        let (preview, decrypted) = match &item.encrypted_preview {
            Some(b64) => decrypt_preview(ks, account_id, b64),
            None => (MessagePreview::default(), false),
        };
        let known = message_known(conn, &item.id);
        upsert_message(conn, item, &preview, decrypted).map_err(|e| e.to_string())?;
        if !known && let Some(mail) = arrival_for(account_id, item, &preview, decrypted, since) {
            fresh.push(mail);
        }
    }
    conn.execute(
        "INSERT INTO sync_state (scope, cursor) VALUES (?1, ?2) \
         ON CONFLICT(scope) DO UPDATE SET cursor = excluded.cursor",
        params![scope, next_cursor],
    )
    .map_err(|e| e.to_string())?;
    Ok(fresh)
}

fn message_known(conn: &Connection, id: &str) -> bool {
    conn.query_row("SELECT count(*) FROM messages WHERE id = ?1", [id], |r| {
        r.get::<_, i64>(0)
    })
    .unwrap_or(0)
        > 0
}

fn arrival_for(
    account_id: &str,
    item: &MessageListItem,
    preview: &MessagePreview,
    decrypted: bool,
    since: i64,
) -> Option<crate::notify::NewMail> {
    if !decrypted || item.read || item.direction != "received" || item.mailbox_state != "inbox" {
        return None;
    }
    if chrono_parse(&item.stored_at).unwrap_or(i64::MIN) < since {
        return None;
    }
    Some(crate::notify::NewMail {
        account_id: account_id.to_owned(),
        message_id: item.id.clone(),
        sender: match forged_sender(item, preview) {
            Some(attested) => attested.to_owned(),
            None if preview.sender.display.is_empty() => preview.sender.address.clone(),
            None => preview.sender.display.clone(),
        },
        subject: preview.subject.clone(),
        snippet: preview.snippet.clone(),
    })
}

fn forged_sender<'a>(item: &'a MessageListItem, preview: &MessagePreview) -> Option<&'a str> {
    crate::sender::attested_mismatch(
        item.attested_sender.as_ref().map(|a| a.address.as_str()),
        &preview.sender.address,
    )
}

fn preview_bimi_domain(item: &MessageListItem, preview: &MessagePreview) -> String {
    if forged_sender(item, preview).is_some() {
        return String::new();
    }
    crate::sender::bimi_domain(preview.flags.bimi_domain.as_deref()).unwrap_or_default()
}

fn reset_for_resync(conn: &Connection, watermark_cursor: &str) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    thelemail_store::index::clear(&tx).map_err(|e| e.to_string())?;
    for table in ["bodies", "messages"] {
        tx.execute(&format!("DELETE FROM {table}"), [])
            .map_err(|e| e.to_string())?;
    }
    tx.execute("DELETE FROM sync_state WHERE scope <> '__scope__'", [])
        .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO sync_state (scope, delta_token) VALUES (?1, ?2)",
        params![DELTA_SCOPE, watermark_cursor],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn has_delta_token(mirror: &Mirror, account_id: &str) -> bool {
    mirror
        .with_conn(account_id, |conn| {
            Ok(conn
                .query_row(
                    "SELECT delta_token FROM sync_state WHERE scope = ?1",
                    [DELTA_SCOPE],
                    |r| r.get::<_, Option<String>>(0),
                )
                .unwrap_or(None))
        })
        .ok()
        .flatten()
        .is_some()
}

fn announce(core: &Arc<Core>, account_id: &str, fresh: &[crate::notify::NewMail]) {
    if fresh.is_empty() {
        return;
    }
    let armed = core.mirror().notifications_armed(account_id);
    tracing::info!(
        "mirror: {} fresh arrival(s) for {account_id}, notifications armed={armed}",
        fresh.len()
    );
    if armed {
        for mail in fresh {
            crate::notify::new_mail(core, mail);
        }
    }
    core.emit(CoreEvent::MirrorChanged {
        account_id: account_id.to_string(),
        arrived: fresh.len(),
    });
    crate::counts::refresh(core, account_id);
}

pub async fn sync_scope(
    api: Api<'_>,
    ks: &Keystore,
    mirror: &Mirror,
    account_id: &str,
    scope: &str,
    mut on_progress: impl FnMut(u64),
) -> Result<(u64, Vec<crate::notify::NewMail>), String> {
    let since = mirror.started_at;
    let mut fresh = Vec::new();
    let mut cursor: Option<String> = mirror.with_conn(account_id, |conn| {
        Ok(conn
            .query_row(
                "SELECT cursor FROM sync_state WHERE scope = ?1",
                [scope],
                |r| r.get::<_, Option<String>>(0),
            )
            .unwrap_or(None))
    })?;

    let mut previews_done: u64 = 0;

    loop {
        let mut path = format!("/v1/messages?mailbox={scope}&sort=oldest&limit={PAGE_LIMIT}");
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={}", urlencode(c)));
        }
        let page: MessageListResponse = api
            .json(account_id, Call::get(path))
            .await
            .map_err(|e| api_failure(&format!("list {scope}"), e))?;

        if page.items.is_empty() {
            break;
        }

        let arrived = mirror.with_conn(account_id, |conn| {
            apply_page(
                conn,
                ks,
                account_id,
                scope,
                &page.items,
                &page.next_cursor,
                since,
            )
        })?;
        fresh.extend(arrived);
        previews_done += page.items.len() as u64;
        on_progress(previews_done);

        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }

    Ok((previews_done, fresh))
}

fn decrypt_preview(ks: &Keystore, account_id: &str, encrypted_b64: &str) -> (MessagePreview, bool) {
    use base64::Engine as _;
    let Ok(ciphertext) = base64::engine::general_purpose::STANDARD.decode(encrypted_b64) else {
        return (MessagePreview::default(), false);
    };
    match ks.decrypt_bytes(account_id, &ciphertext, None) {
        Ok(plain) => match serde_json::from_slice::<MessagePreview>(&plain) {
            Ok(preview) => (preview, true),
            Err(_) => (MessagePreview::default(), false),
        },
        Err(_) => (MessagePreview::default(), false),
    }
}

fn urlencode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

const SESSION_EXPIRED: &str = "session expired";
const HINT_LAG: std::time::Duration = std::time::Duration::from_secs(6);

pub fn poke(core: &Arc<Core>, account_id: &str) {
    let mirror = core.mirror();
    if !mirror.is_watching(account_id) || !mirror.begin_poke(account_id) {
        return;
    }
    let core = core.clone();
    let account_id = account_id.to_owned();
    tokio::spawn(async move {
        tokio::time::sleep(HINT_LAG).await;
        core.mirror().finish_poke(&account_id);
    });
}
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
const MAX_BACKOFF: std::time::Duration = std::time::Duration::from_secs(15 * 60);

fn next_delay(failures: u32) -> std::time::Duration {
    if failures == 0 {
        return jitter(POLL_INTERVAL);
    }
    let scaled = POLL_INTERVAL
        .saturating_mul(2u32.saturating_pow(failures.min(6)))
        .min(MAX_BACKOFF);
    jitter(scaled)
}

fn jitter(base: std::time::Duration) -> std::time::Duration {
    use rand::Rng;
    let spread = base.as_millis() as u64 / 5;
    if spread == 0 {
        return base;
    }
    let offset = rand::thread_rng().gen_range(0..=spread);
    base + std::time::Duration::from_millis(offset)
}

pub async fn watch_inbox(core: Arc<Core>, account_id: String) {
    if !core.mirror().claim_watch(&account_id) {
        return;
    }

    let log = tokio::spawn(crate::directory::tlog::keep_synced(
        core.clone(),
        account_id.clone(),
    ));
    let mut failures: u32 = 0;

    loop {
        if !core.mirror().is_watching(&account_id) {
            break;
        }

        let lost = core.auth().is_lost(&account_id);
        if !lost {
            match poll_changes(&core, &account_id).await {
                Ok(arrivals) => {
                    failures = 0;
                    tracing::info!(
                        "mirror: poll for {account_id} saw {} arrival(s)",
                        arrivals.len()
                    );
                    announce(&core, &account_id, &arrivals);
                    prefetch_arrivals(&core, &account_id).await;
                }
                Err(err) => {
                    failures = failures.saturating_add(1);
                    tracing::warn!("mirror: poll for {account_id} failed ({failures}): {err}");
                    core.emit(CoreEvent::MirrorError {
                        account_id: account_id.to_string(),
                        scope: None,
                        error: err.to_string(),
                    });
                }
            }
        }

        let waker = core.mirror().waker(&account_id);
        if core.auth().is_lost(&account_id) {
            let revived = core.auth().revived(&account_id);
            tokio::select! {
                () = waker.notified() => {}
                () = revived.notified() => {}
            }
            failures = 0;
        } else if tokio::time::timeout(next_delay(failures), waker.notified())
            .await
            .is_ok()
        {
            failures = 0;
        }
    }
    log.abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn searchable(conn: &Connection) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("search dir");
        thelemail_store::search_db::attach(conn, &dir.path().join("search.db"), &[5; 32])
            .expect("attach search");
        dir
    }

    fn search_hits(conn: &Connection, text: &str) -> i64 {
        use thelemail_search::compile::{Grouping, QueryContext, Sort};
        use thelemail_search::engine::{Engine, QueryOptions};
        thelemail_search::functions::register(conn).expect("functions");
        let snapshot = thelemail_search::query::QuerySnapshot {
            now: 0,
            time_zone: "UTC".into(),
        };
        let query = thelemail_search::query::parse_query(text, &snapshot).expect("query");
        let mut engine = Engine::new();
        let summary = engine
            .run(
                conn,
                &query,
                &QueryContext::default(),
                QueryOptions::new(Sort::Relevance, Grouping::Message),
            )
            .expect("search");
        engine.close(conn, summary.id);
        summary.matches
    }
    use crate::api::messages::AttestedSender;

    #[test]
    fn a_plus_tagged_delivery_is_kept_for_the_reader_and_search() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let _search = searchable(&conn);
        let item: MessageListItem = serde_json::from_value(serde_json::json!({
            "id": "m1",
            "direction": "received",
            "source": "inbound_external",
            "mailboxState": "inbox",
            "storedAt": "2026-09-17T10:00:00Z"
        }))
        .expect("item");
        let preview: MessagePreview = serde_json::from_str(
            r#"{"subject":"Your order","sender":{"display":"Store","address":"orders@example.com"},
                "recipients":[{"display":"","address":"someone@example.com"}],
                "delivered_to":"vlad+receipts@thelemail.com"}"#,
        )
        .expect("preview");

        upsert_message(&conn, &item, &preview, true).expect("upsert");

        let got = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.delivered_to, "vlad+receipts@thelemail.com");
        assert_eq!(
            search_hits(&conn, "deliveredto:vlad+receipts@thelemail.com"),
            1,
            "the tag must be searchable offline"
        );

        let plain: MessagePreview =
            serde_json::from_str(r#"{"subject":"x","recipients":[]}"#).expect("preview");
        upsert_message(&conn, &item, &plain, true).expect("upsert");
        let got = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.delivered_to, "");
    }

    fn stored_bimi(conn: &Connection, id: &str) -> String {
        conn.query_row(
            "SELECT bimi_domain FROM messages WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .expect("bimi domain")
    }

    fn item_from(id: &str, attested: Option<&str>) -> MessageListItem {
        let mut raw = serde_json::json!({
            "id": id,
            "direction": "received",
            "source": "inbound_external",
            "mailboxState": "inbox",
            "storedAt": "2026-11-27T10:00:00Z"
        });
        if let Some(address) = attested {
            raw["attestedSender"] = serde_json::json!({ "address": address });
        }
        serde_json::from_value(raw).expect("item")
    }

    #[test]
    fn the_bimi_stamp_is_kept_for_offline_logos() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let preview: MessagePreview = serde_json::from_str(
            r#"{"subject":"Receipt","sender":{"display":"Acme","address":"billing@acme.test"},
                "flags":{"bimi_domain":" Acme.TEST ","auth":{"dmarc":"pass"}}}"#,
        )
        .expect("preview");
        upsert_message(&conn, &item_from("m1", None), &preview, true).expect("upsert");
        assert_eq!(stored_bimi(&conn, "m1"), "acme.test");
        let row = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(row.bimi_domain, "acme.test");
    }

    #[test]
    fn a_forged_sender_never_borrows_the_bimi_logo() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let preview: MessagePreview = serde_json::from_str(
            r#"{"sender":{"display":"Bank","address":"support@bank.test"},
                "flags":{"bimi_domain":"bank.test"}}"#,
        )
        .expect("preview");
        let forged = item_from("m1", Some("mallory@thelemail.com"));
        upsert_message(&conn, &forged, &preview, true).expect("upsert");
        assert_eq!(stored_bimi(&conn, "m1"), "");
    }

    #[test]
    fn odd_flags_never_make_a_preview_undecryptable() {
        for raw in [
            r#"{"subject":"a","flags":null}"#,
            r#"{"subject":"a","flags":{"bimi_domain":7}}"#,
            r#"{"subject":"a","flags":"x"}"#,
            r#"{"subject":"a"}"#,
        ] {
            let preview: MessagePreview = serde_json::from_str(raw).expect(raw);
            assert_eq!(preview.subject, "a");
            assert_eq!(preview.flags.bimi_domain, None);
        }
    }

    fn preview_state(conn: &Connection, id: &str) -> String {
        conn.query_row(
            "SELECT preview_state FROM messages WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .expect("preview state")
    }

    #[test]
    fn an_undecryptable_update_never_blanks_a_decrypted_preview() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let _search = searchable(&conn);
        let item = |starred: bool| -> MessageListItem {
            serde_json::from_value(serde_json::json!({
                "id": "m1",
                "direction": "received",
                "source": "inbound_external",
                "mailboxState": "inbox",
                "storedAt": "2026-10-18T09:00:00Z",
                "starred": starred
            }))
            .expect("item")
        };
        let preview: MessagePreview = serde_json::from_str(
            r#"{"subject":"Quarterly numbers","sender":{"display":"Ines","address":"ines@example.com"},
                "snippet":"Attached are the figures","recipients":[{"display":"","address":"nora@thelemail.test"}]}"#,
        )
        .expect("preview");

        upsert_message(&conn, &item(false), &preview, true).expect("decrypted upsert");
        upsert_message(&conn, &item(true), &MessagePreview::default(), false)
            .expect("undecryptable upsert");

        let got = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.subject, "Quarterly numbers");
        assert_eq!(got.sender_address, "ines@example.com");
        assert_eq!(got.snippet, "Attached are the figures");
        assert!(got.starred, "metadata still follows the server");
        assert_eq!(preview_state(&conn, "m1"), "ok");
        assert_eq!(
            search_hits(&conn, "quarterly"),
            1,
            "the search index keeps the decrypted preview"
        );
        assert!(
            undecryptable_messages(&conn).expect("list").is_empty(),
            "a kept preview is not queued for a retry"
        );
    }

    #[test]
    fn a_recovered_preview_replaces_an_undecryptable_row() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let _search = searchable(&conn);
        let item: MessageListItem = serde_json::from_value(serde_json::json!({
            "id": "m2",
            "direction": "received",
            "source": "inbound_external",
            "mailboxState": "inbox",
            "storedAt": "2026-10-18T09:05:00Z"
        }))
        .expect("item");
        upsert_message(&conn, &item, &MessagePreview::default(), false).expect("upsert");
        assert_eq!(preview_state(&conn, "m2"), "undecryptable");
        assert_eq!(undecryptable_messages(&conn).expect("list"), vec!["m2"]);

        let preview: MessagePreview = serde_json::from_str(
            r#"{"subject":"Sent before the new key","sender":{"display":"","address":"old@example.com"},
                "recipients":[],"delivered_to":"nora@thelemail.test"}"#,
        )
        .expect("preview");
        assert!(apply_retried_preview(&conn, "m2", &preview).expect("apply"));
        assert!(
            !apply_retried_preview(&conn, "m2", &preview).expect("apply again"),
            "a row that is already readable is left alone"
        );

        let got = thelemail_store::list::get_message(&conn, "m2", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.subject, "Sent before the new key");
        assert_eq!(got.delivered_to, "nora@thelemail.test");
        assert_eq!(preview_state(&conn, "m2"), "ok");
        assert!(undecryptable_messages(&conn).expect("list").is_empty());
        assert_eq!(search_hits(&conn, "before"), 1);
    }

    #[test]
    fn signature_facts_survive_for_the_offline_reader() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let item: MessageListItem = serde_json::from_value(serde_json::json!({
            "id": "m1",
            "direction": "received",
            "source": "inbound_external",
            "mailboxState": "inbox",
            "storedAt": "2026-09-18T20:50:00Z",
            "signatureStatus": "verified",
            "signerKeyFingerprint": "pwV4+KcFePinBXj4pwV4+KcFePg="
        }))
        .expect("item");
        let preview: MessagePreview =
            serde_json::from_str(r#"{"subject":"hi","recipients":[]}"#).expect("preview");

        upsert_message(&conn, &item, &preview, true).expect("upsert");

        let got = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.signature_status.as_deref(), Some("verified"));
        assert_eq!(
            got.signer_key_fingerprint.as_deref(),
            Some("pwV4+KcFePinBXj4pwV4+KcFePg=")
        );
        assert_eq!(got.signer_delegation_id, None);
        assert!(!got.encrypted);
    }

    #[test]
    fn domain_auth_is_kept_and_a_changed_fact_clears_the_tier() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let item = |status: &str| -> MessageListItem {
            serde_json::from_value(serde_json::json!({
                "id": "m1",
                "direction": "received",
                "source": "inbound_external",
                "mailboxState": "inbox",
                "storedAt": "2026-11-20T10:00:00Z",
                "signatureStatus": status
            }))
            .expect("item")
        };
        let preview: MessagePreview = serde_json::from_str(
            r#"{"subject":"hi","sender":{"address":"ana@gmail.com"},
                "flags":{"auth":{"spf":" Pass ","dkim":"","dmarc":"FAIL","arc":"pass"}}}"#,
        )
        .expect("preview");
        let tier = |conn: &Connection| {
            thelemail_store::list::get_message(conn, "m1", "now")
                .expect("query")
                .expect("message")
                .trust_tier
        };

        upsert_message(&conn, &item("unsigned"), &preview, true).expect("upsert");
        let got = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.auth.spf.as_deref(), Some("pass"));
        assert_eq!(got.auth.dkim, None);
        assert_eq!(got.auth.dmarc.as_deref(), Some("fail"));

        thelemail_store::trust::put_tier(&conn, "m1", Some("failed"), 1).expect("tier");
        upsert_message(&conn, &item("unsigned"), &preview, true).expect("same");
        assert_eq!(tier(&conn).as_deref(), Some("failed"));
        upsert_message(&conn, &item("verified"), &preview, true).expect("changed");
        assert_eq!(tier(&conn), None);
    }

    #[test]
    fn the_attested_sender_reaches_the_offline_list_and_reader() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let item: MessageListItem = serde_json::from_value(serde_json::json!({
            "id": "m1",
            "direction": "received",
            "source": "internal",
            "mailboxState": "inbox",
            "storedAt": "2026-10-21T20:00:00Z",
            "attestedSender": { "address": "mallory@acme.test" }
        }))
        .expect("item");
        let preview: MessagePreview = serde_json::from_str(
            r#"{"subject":"hi","sender":{"display":"Chief Executive","address":"ceo@acme.test"},"recipients":[]}"#,
        )
        .expect("preview");

        upsert_message(&conn, &item, &preview, true).expect("upsert");

        let got = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(
            got.attested_sender_address.as_deref(),
            Some("mallory@acme.test")
        );
        assert_eq!(got.sender_address, "ceo@acme.test");
        let rows =
            thelemail_store::list::list_mailbox(&conn, "inbox", None, None, 10).expect("list");
        assert_eq!(
            rows[0].attested_sender_address.as_deref(),
            Some("mallory@acme.test")
        );
    }

    #[test]
    fn reply_to_reaches_the_offline_list_and_reader() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let item = |id: &str| -> MessageListItem {
            serde_json::from_value(serde_json::json!({
                "id": id,
                "direction": "received",
                "source": "inbound_external",
                "mailboxState": "inbox",
                "storedAt": "2026-10-30T09:00:00Z"
            }))
            .expect("item")
        };
        let preview: MessagePreview = serde_json::from_str(
            r#"{"subject":"Digest","sender":{"display":"Bot","address":"noreply@lists.test"},
                "recipients":[],"reply_to":[{"display":"The List","address":"list@lists.test"},
                {"display":"","address":""},{"display":"","address":"pay@other.test","offsite":true}]}"#,
        )
        .expect("preview");
        upsert_message(&conn, &item("m1"), &preview, true).expect("upsert");
        upsert_message(&conn, &item("m1"), &MessagePreview::default(), false)
            .expect("undecryptable upsert");

        let want = r#"[{"display":"The List","address":"list@lists.test"},{"display":"","address":"pay@other.test","offsite":true}]"#;
        let got = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.reply_to_json, want);

        upsert_message(&conn, &item("m2"), &MessagePreview::default(), false).expect("upsert");
        assert!(apply_retried_preview(&conn, "m2", &preview).expect("apply"));
        let got = thelemail_store::list::get_message(&conn, "m2", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.reply_to_json, want);

        let plain: MessagePreview =
            serde_json::from_str(r#"{"subject":"x","recipients":[]}"#).expect("preview");
        upsert_message(&conn, &item("m3"), &plain, true).expect("upsert");
        let got = thelemail_store::list::get_message(&conn, "m3", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.reply_to_json, "[]");
    }

    #[test]
    fn mail_without_an_attestation_stores_none() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let item: MessageListItem = serde_json::from_value(serde_json::json!({
            "id": "m1",
            "direction": "received",
            "source": "inbound_external",
            "mailboxState": "inbox",
            "storedAt": "2026-10-21T20:00:00Z"
        }))
        .expect("item");
        let preview: MessagePreview =
            serde_json::from_str(r#"{"subject":"hi","recipients":[]}"#).expect("preview");

        upsert_message(&conn, &item, &preview, true).expect("upsert");

        let got = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.attested_sender_address, None);
    }

    #[test]
    fn folder_and_labels_reach_the_offline_mirror() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let preview: MessagePreview =
            serde_json::from_str(r#"{"subject":"Invoice","recipients":[]}"#).expect("preview");
        let filed: MessageListItem = serde_json::from_value(serde_json::json!({
            "id": "m1",
            "direction": "received",
            "mailboxState": "folder",
            "folderId": "7d1f4c1e-3b2a-4c55-9a51-1f0e2d3c4b5a",
            "labelIds": ["0b8a6c2d-9e1f-4a3b-8c7d-6e5f4a3b2c1d"],
            "storedAt": "2026-10-05T09:00:00Z"
        }))
        .expect("item");

        upsert_message(&conn, &filed, &preview, true).expect("upsert");

        let rows = thelemail_store::list::list_mailbox(
            &conn,
            "folder",
            None,
            Some("7d1f4c1e-3b2a-4c55-9a51-1f0e2d3c4b5a"),
            10,
        )
        .expect("list");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].labels_json,
            r#"["0b8a6c2d-9e1f-4a3b-8c7d-6e5f4a3b2c1d"]"#
        );

        let archived: MessageListItem = serde_json::from_value(serde_json::json!({
            "id": "m1",
            "direction": "received",
            "mailboxState": "archive",
            "storedAt": "2026-10-05T09:00:00Z"
        }))
        .expect("item");
        upsert_message(&conn, &archived, &preview, true).expect("upsert");
        let got = thelemail_store::list::get_message(&conn, "m1", "now")
            .expect("query")
            .expect("message");
        assert_eq!(got.mailbox_state, "archive");
        assert_eq!(
            got.folder_id, None,
            "leaving a folder must clear it in the mirror"
        );
        assert_eq!(
            got.labels_json, "[]",
            "removed labels must not linger offline"
        );
        assert!(!got.returns_to_archive);

        let trashed: MessageListItem = serde_json::from_value(serde_json::json!({
            "id": "m1",
            "direction": "received",
            "mailboxState": "trash",
            "returnsToArchive": true,
            "storedAt": "2026-10-05T09:00:00Z"
        }))
        .expect("item");
        upsert_message(&conn, &trashed, &preview, true).expect("upsert");
        let rows =
            thelemail_store::list::list_mailbox(&conn, "trash", None, None, 10).expect("list");
        assert!(
            rows[0].returns_to_archive,
            "the mirror must know trashed mail goes back to the archive"
        );
    }

    #[test]
    fn notifications_stay_silent_until_the_first_backfill_finishes() {
        let mirror = Mirror::default();
        assert!(
            !mirror.notifications_armed("acct"),
            "a fresh mirror must not notify: every message in the first sync looks new"
        );
        mirror.arm_notifications("acct");
        assert!(mirror.notifications_armed("acct"));
    }

    #[test]
    fn purging_an_account_forgets_its_sync_bookkeeping() {
        let mirror = Mirror::default();
        let account = "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f";
        assert!(mirror.claim(account));
        mirror.arm_notifications(account);
        mirror.want_retry(account);
        mirror.purge(account).expect("purge");
        assert!(
            mirror.claim(account),
            "a purged account must be claimable again"
        );
        assert!(!mirror.notifications_armed(account));
        assert!(!mirror.retry_pending(account));
    }

    #[test]
    fn a_retry_asked_for_while_a_sync_runs_waits_for_it() {
        let mirror = Mirror::default();
        let account = "0e0e0e0e-0e0e-4e0e-8e0e-0e0e0e0e0e0e";
        assert!(mirror.claim(account));
        mirror.want_retry(account);
        assert!(!mirror.claim(account), "the running sync keeps the account");
        assert!(mirror.retry_pending(account));
        assert!(mirror.take_retry(account));
        assert!(!mirror.take_retry(account), "one request runs one pass");
    }

    #[test]
    fn a_retry_with_no_session_yet_is_kept_for_the_next_sync() {
        let mirror = Mirror::default();
        let account = "0d0d0d0d-0d0d-4d0d-8d0d-0d0d0d0d0d0d";
        mirror.want_retry(account);
        assert!(mirror.claim(account));
        assert!(mirror.take_retry(account));
        mirror.defer_retry(account);

        assert!(
            mirror.retry_pending(account),
            "the request survives the pass"
        );
        assert!(
            mirror.claim(account),
            "the deferred pass releases the account"
        );
        assert!(
            mirror.release_wanting_retry(account),
            "the sync that follows hands the retry on"
        );
        assert!(mirror.claim(account));
        assert!(mirror.take_retry(account));
        assert!(!mirror.release_wanting_retry(account));
    }

    #[tokio::test]
    async fn a_hint_wakes_the_watcher_once_and_only_while_it_runs() {
        let mirror = Mirror::default();
        let account = "acct";
        assert!(mirror.claim_watch(account));
        let waker = mirror.waker(account);
        assert!(mirror.begin_poke(account));
        assert!(!mirror.begin_poke(account), "a pending poke must coalesce");
        mirror.finish_poke(account);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), waker.notified())
                .await
                .is_ok()
        );
        assert!(
            mirror.begin_poke(account),
            "a finished poke must allow the next one"
        );
    }

    fn item(
        id: &str,
        direction: &str,
        mailbox: &str,
        read: bool,
        stored_at: &str,
    ) -> MessageListItem {
        MessageListItem {
            id: id.to_owned(),
            direction: direction.to_owned(),
            source: String::new(),
            mailbox_state: mailbox.to_owned(),
            starred: false,
            read,
            stored_at: stored_at.to_owned(),
            body_size_bytes: 0,
            attachment_count: 0,
            thread_root_id: None,
            thread_count: None,
            folder_id: None,
            returns_to_archive: false,
            label_ids: Vec::new(),
            snoozed_until: None,
            encrypted_preview: None,
            encrypted: false,
            signature_status: None,
            signer_key_fingerprint: None,
            signer_delegation_id: None,
            sent_via_alias_id: None,
            sent_by_account_id: None,
            attested_sender: None,
        }
    }

    #[test]
    fn only_unread_inbox_mail_that_arrived_after_launch_is_announced() {
        let preview = MessagePreview::default();
        let since = chrono_parse("2026-09-02T12:00:00Z").expect("since");
        let fresh = item("m1", "received", "inbox", false, "2026-09-02T12:00:05Z");
        assert!(arrival_for("acct", &fresh, &preview, true, since).is_some());
        assert!(
            arrival_for("acct", &fresh, &preview, false, since).is_none(),
            "an undecryptable preview has nothing to show"
        );

        let old = item("m2", "received", "inbox", false, "2026-09-02T11:59:59Z");
        assert!(arrival_for("acct", &old, &preview, true, since).is_none());

        let read = item("m3", "received", "inbox", true, "2026-09-02T12:00:05Z");
        assert!(arrival_for("acct", &read, &preview, true, since).is_none());

        let sent = item("m4", "sent", "inbox", false, "2026-09-02T12:00:05Z");
        assert!(arrival_for("acct", &sent, &preview, true, since).is_none());

        let spam = item("m5", "received", "spam", false, "2026-09-02T12:00:05Z");
        assert!(arrival_for("acct", &spam, &preview, true, since).is_none());
    }

    #[test]
    fn a_forged_sender_is_announced_under_the_attested_address() {
        let since = chrono_parse("2026-09-02T12:00:00Z").expect("since");
        let preview: MessagePreview = serde_json::from_str(
            r#"{"subject":"hi","sender":{"display":"Chief Executive","address":"ceo@acme.test"},"recipients":[]}"#,
        )
        .expect("preview");
        let attested = |address: &str| {
            let mut it = item("m1", "received", "inbox", false, "2026-09-02T12:00:05Z");
            it.attested_sender = Some(AttestedSender {
                address: address.to_owned(),
            });
            it
        };

        let forged = arrival_for(
            "acct",
            &attested("mallory@acme.test"),
            &preview,
            true,
            since,
        )
        .expect("announced");
        assert_eq!(forged.sender, "mallory@acme.test");

        let genuine = arrival_for("acct", &attested("CEO@acme.test"), &preview, true, since)
            .expect("announced");
        assert_eq!(genuine.sender, "Chief Executive");
    }

    #[test]
    fn repeated_failures_back_off_and_stay_bounded() {
        let first = next_delay(1);
        let later = next_delay(4);
        assert!(
            later > first,
            "consecutive failures must widen the poll interval"
        );
        for failures in 0..64 {
            assert!(
                next_delay(failures) <= MAX_BACKOFF + MAX_BACKOFF / 5,
                "backoff must stay bounded at {failures} failures"
            );
        }
    }

    #[test]
    fn a_healthy_poll_returns_to_the_base_interval() {
        let delay = next_delay(0);
        assert!(delay >= POLL_INTERVAL);
        assert!(delay <= POLL_INTERVAL + POLL_INTERVAL / 5);
    }

    #[tokio::test]
    async fn shutdown_stops_watchers_closes_databases_and_refuses_new_ones() {
        let dir = tempfile::tempdir().expect("tempdir");
        let account = "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f";
        let conn = Connection::open(dir.path().join("mirror.db")).expect("db");
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE t (v INTEGER); INSERT INTO t VALUES (1);",
        )
        .expect("seed");

        let mirror = Mirror::default();
        mirror.adopt_connection(account, conn).expect("adopt");
        assert!(mirror.claim_watch(account));
        let waker = mirror.waker(account);

        mirror.shutdown();

        assert!(!mirror.is_watching(account));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), waker.notified())
                .await
                .is_ok(),
            "a sleeping watcher must be woken so it sees the stop"
        );
        assert!(mirror.with_conn(account, |_| Ok(())).is_err());
        assert!(
            !dir.path().join("mirror.db-wal").exists(),
            "closing the last connection checkpoints the write-ahead log"
        );
        let again = Connection::open(dir.path().join("mirror.db")).expect("reopen");
        assert!(
            mirror.adopt_connection(account, again).is_err(),
            "nothing may reopen a database once shutdown has begun"
        );
        assert_eq!(mirror.open(account), Err(SHUTTING_DOWN.to_owned()));
    }

    #[test]
    fn only_one_watcher_runs_per_account() {
        let mirror = Mirror::default();
        assert!(mirror.claim_watch("acct"));
        assert!(
            !mirror.claim_watch("acct"),
            "a second watcher must not start"
        );
        mirror.stop_watch("acct");
        assert!(mirror.claim_watch("acct"), "stopping must allow a restart");
    }

    #[test]
    fn a_filename_from_a_hostile_header_cannot_escape_the_save_directory() {
        assert_eq!(crate::shell::safe_filename("../../etc/passwd"), "etcpasswd");
        assert_eq!(crate::shell::safe_filename("  .hidden"), "hidden");
        assert_eq!(crate::shell::safe_filename(""), "attachment");
        assert_eq!(crate::shell::safe_filename("report.pdf"), "report.pdf");
    }

    fn stored(conn: &Connection, id: &str, stored_at: &str, body: &str) -> i64 {
        let item: MessageListItem = serde_json::from_value(serde_json::json!({
            "id": id,
            "direction": "received",
            "source": "inbound_external",
            "mailboxState": "inbox",
            "storedAt": stored_at
        }))
        .expect("item");
        let preview: MessagePreview = serde_json::from_str(
            r#"{"subject":"Quarterly note","sender":{"display":"Ada","address":"ada@example.com"}}"#,
        )
        .expect("preview");
        upsert_message(conn, &item, &preview, true).expect("upsert");
        let rowid: i64 = conn
            .query_row("SELECT rowid FROM messages WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .expect("rowid");
        if !body.is_empty() {
            conn.execute(
                "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) \
                 VALUES (?1, ?2, ?3, 1, '2026-12-01T00:00:00Z')",
                params![
                    rowid,
                    format!("Content-Type: text/plain\r\n\r\n{body}\r\n").into_bytes(),
                    body
                ],
            )
            .expect("body");
            let refs = [thelemail_store::attachments::AttachmentRef {
                id: format!("{id}-a"),
                ordinal: 0,
                pointer_path: String::new(),
                pointer_size: 3,
                pointer_sha256: None,
                key_fingerprint: None,
                is_inline: false,
            }];
            thelemail_store::attachments::put_refs(conn, rowid, &refs).expect("refs");
            thelemail_store::attachments::store_bytes(
                conn,
                &format!("{id}-a"),
                b"pdf",
                "2026-12-01T00:00:00Z",
                1 << 20,
            )
            .expect("blob");
            reindex(conn, id).expect("reindex");
        }
        rowid
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).expect("count")
    }

    #[test]
    fn narrowing_the_scope_drops_old_bodies_blobs_and_their_search_text() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let _search = searchable(&conn);
        stored(&conn, "old", "2026-01-10T09:00:00Z", "harpsichord tuning");
        stored(&conn, "new", "2026-11-20T09:00:00Z", "marimba practice");
        assert_eq!(search_hits(&conn, "harpsichord"), 1);

        let pruned = prune_below(&conn, "2026-09-04").expect("prune");

        assert_eq!(pruned, 1, "only the message below the floor is pruned");
        assert_eq!(
            count(&conn, "SELECT count(*) FROM messages"),
            2,
            "previews stay"
        );
        assert_eq!(count(&conn, "SELECT count(*) FROM bodies"), 1);
        assert_eq!(count(&conn, "SELECT count(*) FROM attachment_blobs"), 1);
        assert_eq!(
            search_hits(&conn, "harpsichord"),
            0,
            "a pruned body must not stay searchable"
        );
        assert_eq!(
            search_hits(&conn, "marimba"),
            1,
            "mail in scope keeps its body text"
        );
        assert_eq!(
            search_hits(&conn, "quarterly"),
            2,
            "previews stay searchable"
        );
        assert_eq!(prune_below(&conn, "2026-09-04").expect("again"), 0);
    }

    #[test]
    fn a_resync_keeps_the_chosen_scope() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        conn.execute(
            "INSERT INTO sync_state (scope, date_floor) VALUES ('__scope__', '2026-09-04')",
            [],
        )
        .expect("scope");

        reset_for_resync(&conn, "cursor").expect("reset");

        assert_eq!(scope_floor(&conn).as_deref(), Some("2026-09-04"));
    }

    #[test]
    fn bodies_to_fetch_follow_the_floor_and_page_past_the_first_batch() {
        let conn = Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        stored(&conn, "a", "2026-01-10T09:00:00Z", "");
        stored(&conn, "b", "2026-10-01T09:00:00Z", "");
        stored(&conn, "c", "2026-11-01T09:00:00Z", "");
        stored(&conn, "d", "2026-11-02T09:00:00Z", "kept");

        assert_eq!(
            pending_count(&conn).expect("count"),
            3,
            "no scope means all mail"
        );
        conn.execute(
            "INSERT INTO sync_state (scope, date_floor) VALUES ('__scope__', '2026-09-04')",
            [],
        )
        .expect("scope");
        assert_eq!(pending_count(&conn).expect("count"), 2);

        let first = pending_bodies(&conn, None).expect("first");
        let ids: Vec<&str> = first.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            ["c", "b"],
            "newest first, stored bodies and old mail skipped"
        );
        let cursor = (first[0].stored_at.clone(), first[0].rowid);
        let rest = pending_bodies(&conn, Some(&cursor)).expect("rest");
        assert_eq!(
            rest.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["b"],
            "the next page starts after the cursor"
        );
    }

    #[test]
    fn a_backfill_asked_for_during_a_sync_runs_after_it() {
        let mirror = Mirror::default();
        let account = "0c0c0c0c-0c0c-4c0c-8c0c-0c0c0c0c0c0c";
        assert!(mirror.claim(account));
        mirror.want_backfill(account);
        assert!(mirror.is_running(account));
        mirror.release(account);
        assert!(
            mirror.take_backfill(account),
            "the release hands the request on"
        );
        assert!(
            !mirror.take_backfill(account),
            "one request runs one backfill"
        );
    }

    #[test]
    fn scope_changes_are_ranked_by_how_much_mail_they_keep() {
        assert_eq!(scope_change(None, ALL_MAIL), ScopeChange::Same);
        assert_eq!(
            scope_change(Some(ALL_MAIL), "2026-09-04"),
            ScopeChange::Narrower
        );
        assert_eq!(scope_change(None, "2026-09-04"), ScopeChange::Narrower);
        assert_eq!(
            scope_change(Some("2026-09-04"), ALL_MAIL),
            ScopeChange::Wider
        );
        assert_eq!(
            scope_change(Some("2026-09-04"), "2026-12-01"),
            ScopeChange::Narrower
        );
        assert_eq!(
            scope_change(Some("2026-12-01"), "2026-09-04"),
            ScopeChange::Wider
        );
        assert_eq!(
            scope_change(Some("2026-09-04"), "2026-09-04"),
            ScopeChange::Same
        );
    }
}

const BODY_BATCH: usize = 16;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessageDetailResponse {
    body: BlobPointer,
    #[serde(default)]
    encrypted_preview: Option<String>,
    #[serde(default)]
    attachments: Vec<crate::api::messages::AttachmentDetail>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlobPointer {
    path: String,
}

struct FetchedBody {
    rowid: i64,
    verdict: Option<StoredVerdict>,
    mime: Vec<u8>,
    extracted: thelemail_mime::Extracted,
    attachments: Vec<thelemail_store::attachments::AttachmentRef>,
}

pub(crate) fn attachment_refs(
    details: &[crate::api::messages::AttachmentDetail],
) -> Vec<thelemail_store::attachments::AttachmentRef> {
    details
        .iter()
        .map(|a| thelemail_store::attachments::AttachmentRef {
            id: a.id.clone(),
            ordinal: a.ordinal,
            pointer_path: a.pointer.path.clone(),
            pointer_size: a.pointer.size_bytes,
            pointer_sha256: a.pointer.sha256.clone(),
            key_fingerprint: a.pointer.key_fingerprint.clone(),
            is_inline: a.is_inline,
        })
        .collect()
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn chrono_parse(raw: &str) -> Result<i64, ()> {
    let bytes = raw.as_bytes();
    if bytes.len() < 19 {
        return Err(());
    }
    let num = |a: usize, b: usize| -> Result<i64, ()> {
        raw.get(a..b).ok_or(())?.parse::<i64>().map_err(|_| ())
    };
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let days = days_from_civil(y, mo, d);
    Ok(days * 86_400 + h * 3600 + mi * 60 + sec)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub async fn prefetch_bodies(
    api: Api<'_>,
    ks: &Keystore,
    mirror: &Mirror,
    account_id: &str,
    verifier: Option<&Arc<Core>>,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<u64, String> {
    let total = mirror.with_conn(account_id, pending_count)?;
    if total == 0 {
        return Ok(0);
    }
    on_progress(0, total);

    let mut done: u64 = 0;
    let mut keys: HashMap<String, KeyLookup> = HashMap::new();
    let mut after: Option<(String, i64)> = None;
    loop {
        let work = mirror.with_conn(account_id, |conn| pending_bodies(conn, after.as_ref()))?;
        let Some(last) = work.last() else {
            break;
        };
        after = Some((last.stored_at.clone(), last.rowid));

        for chunk in work.chunks(BODY_BATCH_LIMIT) {
            if let Some(core) = verifier {
                for body in chunk {
                    let sender = body.sender.trim().to_lowercase();
                    if keys.contains_key(&sender)
                        || !wants_keys(&body.direction, &body.source, &sender)
                    {
                        continue;
                    }
                    let found =
                        sender_keys(core, account_id, &body.direction, &body.source, &sender).await;
                    keys.insert(sender, found);
                }
            }
            let (fetched, gone) =
                fetch_chunk(api, ks, account_id, chunk, verifier, &keys, next_delay).await?;

            if !fetched.is_empty() {
                mirror.with_conn(account_id, |conn| store_bodies(conn, &fetched))?;
            }
            if !gone.is_empty() {
                mirror.with_conn(account_id, |conn| {
                    for id in &gone {
                        thelemail_store::body_failures::strike(conn, id, "gone")
                            .map_err(|e| e.to_string())?;
                    }
                    Ok(())
                })?;
            }
            done += chunk.len() as u64;
            on_progress(done, total.max(done));
        }

        if (work.len() as i64) < BODY_PAGE {
            break;
        }
    }

    if let Some(core) = verifier
        && done > 0
    {
        crate::attachment_text::kick(core, account_id);
        crate::semantic::kick(core, account_id);
    }
    Ok(done)
}

const BATCH_ATTEMPTS: u32 = 5;

enum BodyJob<'p> {
    Open(&'p PendingBody, BatchedBody),
    Single(&'p PendingBody, BatchedBody),
}

async fn fetch_chunk(
    api: Api<'_>,
    ks: &Keystore,
    account_id: &str,
    chunk: &[PendingBody],
    verifier: Option<&Arc<Core>>,
    keys: &HashMap<String, KeyLookup>,
    backoff: fn(u32) -> std::time::Duration,
) -> Result<(Vec<FetchedBody>, Vec<String>), String> {
    let by_id: HashMap<&str, &PendingBody> = chunk.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut queue: Vec<String> = chunk.iter().map(|p| p.id.clone()).collect();
    let mut fetched = Vec::with_capacity(chunk.len());
    let mut gone = Vec::new();
    let mut failures: u32 = 0;
    while !queue.is_empty() {
        let items = match fetch_bodies(api, account_id, &queue).await {
            Ok(items) => items,
            Err(ApiError::SessionLost) => return Err(SESSION_EXPIRED.to_owned()),
            Err(err) if !err.is_refusal() && failures + 1 < BATCH_ATTEMPTS => {
                failures += 1;
                tracing::warn!("mirror: body batch for {account_id} failed ({failures}): {err}");
                tokio::time::sleep(backoff(failures)).await;
                continue;
            }
            Err(err) => return Err(format!("message bodies: {err}")),
        };
        failures = 0;
        let mut deferred = Vec::new();
        let mut jobs = Vec::new();
        for item in items {
            let Some(pending) = by_id.get(item.id.as_str()).copied() else {
                continue;
            };
            match item.status {
                BodyStatus::Ready => jobs.push(BodyJob::Open(pending, item)),
                BodyStatus::Single => jobs.push(BodyJob::Single(pending, item)),
                BodyStatus::Deferred => deferred.push(item.id),
                BodyStatus::Gone => gone.push(item.id),
            }
        }
        if deferred.len() == queue.len() {
            return Err("message bodies: the server deferred every body".to_owned());
        }
        let pending: Vec<_> = jobs
            .into_iter()
            .map(|job| run_job(api, ks, account_id, verifier, keys, job))
            .collect();
        let results: Vec<Result<FetchedBody, String>> = stream::iter(pending)
            .buffer_unordered(BODY_CONCURRENCY)
            .collect()
            .await;
        for result in results {
            match result {
                Ok(body) => fetched.push(body),
                Err(err) if err == SESSION_EXPIRED => return Err(err),
                Err(_) => {}
            }
        }
        queue = deferred;
    }
    Ok((fetched, gone))
}

async fn run_job(
    api: Api<'_>,
    ks: &Keystore,
    account_id: &str,
    verifier: Option<&Arc<Core>>,
    keys: &HashMap<String, KeyLookup>,
    job: BodyJob<'_>,
) -> Result<FetchedBody, String> {
    let (pending, item, single) = match job {
        BodyJob::Open(p, i) => (p, i, false),
        BodyJob::Single(p, i) => (p, i, true),
    };
    let verify = verifier.zip(match keys.get(&pending.sender.trim().to_lowercase()) {
        Some(KeyLookup::Keys(k)) => Some(k),
        _ => None,
    });
    if !single {
        return open_body(
            ks,
            account_id,
            pending,
            verify,
            &item.ciphertext,
            &item.attachments,
        )
        .await;
    }
    let path = item
        .body
        .as_ref()
        .map(|b| b.path.as_str())
        .unwrap_or_default();
    let url = api
        .net()
        .config()
        .api_base
        .join(path)
        .map_err(|e| e.to_string())?;
    let resp = api
        .send(account_id, Call::blob(url.to_string()))
        .await
        .map_err(|e| api_failure("message body", e))?;
    open_body(
        ks,
        account_id,
        pending,
        verify,
        &resp.body,
        &item.attachments,
    )
    .await
}

struct PendingBody {
    rowid: i64,
    id: String,
    direction: String,
    source: String,
    sender: String,
    stored_at: String,
}

fn scope_floor(conn: &Connection) -> Option<String> {
    conn.query_row(
        "SELECT date_floor FROM sync_state WHERE scope = '__scope__'",
        [],
        |r| r.get::<_, Option<String>>(0),
    )
    .unwrap_or(None)
    .filter(|value| value != ALL_MAIL)
}

fn pending_count(conn: &Connection) -> Result<u64, String> {
    let floor = scope_floor(conn);
    conn.query_row(
        "SELECT count(*) FROM messages m \
         LEFT JOIN bodies b ON b.rowid = m.rowid \
         WHERE m.deleted = 0 AND b.rowid IS NULL \
           AND NOT EXISTS (SELECT 1 FROM body_failures f WHERE f.rowid = m.rowid AND f.failures >= ?2) \
           AND (?1 IS NULL OR m.stored_at >= ?1)",
        rusqlite::params![floor, thelemail_store::body_failures::MAX_FAILURES],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n.max(0) as u64)
    .map_err(|e| e.to_string())
}

fn pending_bodies(
    conn: &Connection,
    after: Option<&(String, i64)>,
) -> Result<Vec<PendingBody>, String> {
    let floor = scope_floor(conn);
    let mut stmt = conn
        .prepare(
            "SELECT m.rowid, m.id, m.direction, m.source, m.sender_address, m.stored_at \
             FROM messages m \
             LEFT JOIN bodies b ON b.rowid = m.rowid \
             WHERE m.deleted = 0 AND b.rowid IS NULL \
               AND NOT EXISTS (SELECT 1 FROM body_failures f WHERE f.rowid = m.rowid AND f.failures >= ?5) \
               AND (?1 IS NULL OR m.stored_at >= ?1) \
               AND (?2 IS NULL OR m.stored_at < ?2 OR (m.stored_at = ?2 AND m.rowid < ?3)) \
             ORDER BY m.stored_at DESC, m.rowid DESC LIMIT ?4",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            rusqlite::params![
                floor,
                after.map(|(at, _)| at.as_str()),
                after.map(|(_, rowid)| *rowid),
                BODY_PAGE,
                thelemail_store::body_failures::MAX_FAILURES
            ],
            read_pending,
        )
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn prune_below(conn: &Connection, floor: &str) -> Result<usize, String> {
    let mut pruned = 0;
    loop {
        let batch: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT m.rowid, m.id FROM messages m \
                     WHERE m.stored_at < ?1 \
                       AND (EXISTS (SELECT 1 FROM bodies b WHERE b.rowid = m.rowid) \
                         OR EXISTS (SELECT 1 FROM attachments a \
                                    JOIN attachment_blobs ab ON ab.id = a.id \
                                    WHERE a.message_rowid = m.rowid)) \
                     LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![floor, PRUNE_BATCH], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<rusqlite::Result<_>>()
                .map_err(|e| e.to_string())?
        };
        if batch.is_empty() {
            return Ok(pruned);
        }

        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        for (rowid, id) in &batch {
            tx.execute("DELETE FROM bodies WHERE rowid = ?1", [rowid])
                .map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM attachment_blobs WHERE id IN \
                 (SELECT id FROM attachments WHERE message_rowid = ?1)",
                [rowid],
            )
            .map_err(|e| e.to_string())?;
            thelemail_store::index::forget(&tx, id).map_err(|e| e.to_string())?;
            reindex(&tx, id).map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        pruned += batch.len();
    }
}

pub async fn fetch_body(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    keys: Option<&SenderKeys>,
) -> Result<(), String> {
    let pending = core.mirror().with_conn(account_id, |conn| {
        conn.query_row(
            "SELECT rowid, id, direction, source, sender_address, stored_at \
             FROM messages WHERE id = ?1 AND deleted = 0",
            [message_id],
            read_pending,
        )
        .map_err(|e| e.to_string())
    })?;
    let ks = core.keystore();
    let body = fetch_one_body(
        core.api(),
        ks,
        account_id,
        &pending,
        keys.map(|k| (core, k)),
    )
    .await?;
    core.mirror().with_conn(account_id, |conn| {
        store_bodies(conn, std::slice::from_ref(&body))
    })
}

fn read_pending(row: &rusqlite::Row<'_>) -> rusqlite::Result<PendingBody> {
    Ok(PendingBody {
        rowid: row.get(0)?,
        id: row.get(1)?,
        direction: row.get(2)?,
        source: row.get(3)?,
        sender: row.get(4)?,
        stored_at: row.get(5)?,
    })
}

async fn fetch_one_body(
    api: Api<'_>,
    ks: &Keystore,
    account_id: &str,
    pending: &PendingBody,
    verify: Option<(&Arc<Core>, &SenderKeys)>,
) -> Result<FetchedBody, String> {
    let detail = get_detail(api, account_id, &pending.id).await?;
    let url = api
        .net()
        .config()
        .api_base
        .join(&detail.body.path)
        .map_err(|e| e.to_string())?;
    let resp = api
        .send(account_id, Call::blob(url.to_string()))
        .await
        .map_err(|e| api_failure("message body", e))?;
    open_body(
        ks,
        account_id,
        pending,
        verify,
        &resp.body,
        &detail.attachments,
    )
    .await
}

async fn open_body(
    ks: &Keystore,
    account_id: &str,
    pending: &PendingBody,
    verify: Option<(&Arc<Core>, &SenderKeys)>,
    ciphertext: &[u8],
    attachments: &[crate::api::messages::AttachmentDetail],
) -> Result<FetchedBody, String> {
    let (mime, verdict) = match verify {
        Some((core, keys)) => {
            let stored_at = chrono_parse(&pending.stored_at).ok().map(|s| s * 1000);
            let verified = trust::verify(
                core,
                account_id,
                &pending.sender,
                keys,
                ciphertext,
                stored_at,
            )
            .await?;
            (verified.mime, verified.verdict)
        }
        None => {
            let plain = ks
                .decrypt_bytes(account_id, ciphertext, None)
                .map_err(|code| code.to_owned())?;
            (unwrap_pgp_layers(ks, account_id, plain)?, None)
        }
    };
    let extracted = thelemail_mime::extract(&mime, thelemail_mime::DEFAULT_MAX_TEXT_BYTES);

    Ok(FetchedBody {
        rowid: pending.rowid,
        verdict,
        mime,
        extracted,
        attachments: attachment_refs(attachments),
    })
}

fn api_failure(context: &str, err: ApiError) -> String {
    match err {
        ApiError::SessionLost => SESSION_EXPIRED.to_owned(),
        err => format!("{context}: {err}"),
    }
}

async fn get_detail(
    api: Api<'_>,
    account_id: &str,
    message_id: &str,
) -> Result<MessageDetailResponse, String> {
    api.json(
        account_id,
        Call::get(format!("/v1/messages/{}", urlencode(message_id))),
    )
    .await
    .map_err(|e| api_failure("message detail", e))
}

fn unwrap_pgp_layers(ks: &Keystore, account_id: &str, outer: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut current = outer;
    for _ in 0..thelemail_mime::MAX_PGP_LAYERS {
        let Ok(text) = std::str::from_utf8(&current) else {
            return Ok(current);
        };
        if !thelemail_mime::is_pgp_encrypted_mime(text) {
            return Ok(current);
        }
        let Some(armor) = thelemail_mime::extract_pgp_armor(text) else {
            return Err("missing PGP payload".to_owned());
        };
        current = ks
            .decrypt_external_bytes(account_id, armor.as_bytes())
            .map_err(|code| code.to_owned())?;
    }
    Ok(current)
}

fn store_bodies(conn: &Connection, bodies: &[FetchedBody]) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let now = now_iso();

    for body in bodies {
        thelemail_store::body_failures::settled(&tx, body.rowid).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) \
             VALUES (?1,?2,?3,?4,?5) \
             ON CONFLICT(rowid) DO UPDATE SET mime=excluded.mime, \
               plain_text=excluded.plain_text, size_bytes=excluded.size_bytes, \
               last_access=excluded.last_access",
            params![
                body.rowid,
                body.mime,
                body.extracted.plain_text,
                body.mime.len() as i64,
                now,
            ],
        )
        .map_err(|e| e.to_string())?;

        let verdict = body.verdict.as_ref();
        tx.execute(
            "UPDATE messages SET signature_verdict = ?2, signature_key_fp = ?3, \
             signature_signed_at = ?4, signature_retired_at = ?5, trust_tier = NULL, \
             trust_at = NULL WHERE rowid = ?1",
            params![
                body.rowid,
                verdict.map(|v| v.state.as_str()),
                verdict.and_then(|v| v.key_fingerprint_hex.as_deref()),
                verdict.and_then(|v| v.signed_at_millis),
                verdict.and_then(|v| v.previous_key_retired_at_millis),
            ],
        )
        .map_err(|e| e.to_string())?;

        thelemail_store::attachments::put_refs(&tx, body.rowid, &body.attachments)
            .map_err(|e| e.to_string())?;

        let id: String = tx
            .query_row(
                "SELECT id FROM messages WHERE rowid = ?1",
                [body.rowid],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        reindex(&tx, &id).map_err(|e| e.to_string())?;
    }

    tx.commit().map_err(|e| e.to_string())
}

pub fn apply_changes(
    conn: &Connection,
    ks: &Keystore,
    account_id: &str,
    changes: &[MessageChange],
    next_cursor: &str,
    since: i64,
) -> Result<Vec<crate::notify::NewMail>, String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let mut fresh = Vec::new();

    for change in changes {
        if change.deleted {
            thelemail_store::view::forget(&tx, &change.id).map_err(|e| e.to_string())?;
            continue;
        }

        if let Some(item) = &change.message {
            let (preview, decrypted) = match &item.encrypted_preview {
                Some(b64) => decrypt_preview(ks, account_id, b64),
                None => (MessagePreview::default(), false),
            };
            let known = message_known(&tx, &item.id);
            upsert_message(&tx, item, &preview, decrypted).map_err(|e| e.to_string())?;
            if !known && let Some(mail) = arrival_for(account_id, item, &preview, decrypted, since)
            {
                fresh.push(mail);
            }
        }
    }

    tx.execute(
        "INSERT INTO sync_state (scope, delta_token) VALUES (?1, ?2) \
         ON CONFLICT(scope) DO UPDATE SET delta_token = excluded.delta_token",
        params![DELTA_SCOPE, next_cursor],
    )
    .map_err(|e| e.to_string())?;

    tx.commit().map_err(|e| e.to_string())?;
    Ok(fresh)
}

async fn poll_changes(
    core: &Arc<Core>,
    account_id: &str,
) -> Result<Vec<crate::notify::NewMail>, String> {
    let api = core.api();
    let ks = core.keystore();
    let mirror = core.mirror();

    let mut arrivals = Vec::new();
    loop {
        let cursor: Option<String> = mirror.with_conn(account_id, |conn| {
            Ok(conn
                .query_row(
                    "SELECT delta_token FROM sync_state WHERE scope = ?1",
                    [DELTA_SCOPE],
                    |r| r.get::<_, Option<String>>(0),
                )
                .unwrap_or(None))
        })?;

        let mut path = format!("/v1/messages/changes?limit={DELTA_LIMIT}");
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={}", urlencode(c)));
        }
        let page: MessageChangesResponse = api
            .json(account_id, Call::get(path))
            .await
            .map_err(|e| api_failure("changes", e))?;

        if page.resync_required {
            mirror.with_conn(account_id, |conn| reset_for_resync(conn, &page.next_cursor))?;
            tracing::info!(
                "mirror: {account_id} is past the change horizon, rebuilding from the watermark"
            );
            tokio::spawn(backfill(core.clone(), account_id.to_owned()));
            return Ok(arrivals);
        }

        let empty = page.changes.is_empty();
        let arrived = mirror.with_conn(account_id, |conn| {
            apply_changes(
                conn,
                ks,
                account_id,
                &page.changes,
                &page.next_cursor,
                mirror.started_at,
            )
        })?;
        arrivals.extend(arrived);

        if empty || !page.has_more {
            break;
        }
    }

    Ok(arrivals)
}

#[derive(Debug)]
pub(crate) enum ReaderFault {
    Api(ApiError),
    Decrypt(String),
}

pub(crate) async fn reader_body(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    store: bool,
    fetched: impl FnOnce(),
) -> Result<Vec<u8>, ReaderFault> {
    let api = core.api();
    let detail: MessageDetailResponse = api
        .json(
            account_id,
            Call::get(format!("/v1/messages/{}", urlencode(message_id))),
        )
        .await
        .map_err(ReaderFault::Api)?;
    let url = api
        .net()
        .config()
        .api_base
        .join(&detail.body.path)
        .map_err(|_| ReaderFault::Api(ApiError::Request))?;
    let resp = api
        .send(account_id, Call::blob(url.to_string()))
        .await
        .map_err(ReaderFault::Api)?;
    fetched();
    let ks = core.keystore();
    let plain = ks
        .decrypt_bytes(account_id, &resp.body, None)
        .map_err(|code| ReaderFault::Decrypt(code.to_owned()))?;
    let mime = unwrap_pgp_layers(ks, account_id, plain).map_err(ReaderFault::Decrypt)?;
    if store {
        let attachments = attachment_refs(&detail.attachments);
        let stored = core.mirror().with_conn(account_id, |conn| {
            let rowid: i64 = conn
                .query_row(
                    "SELECT rowid FROM messages WHERE id = ?1 AND deleted = 0 \
                     AND signature_verdict IS NULL",
                    [message_id],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            let body = FetchedBody {
                rowid,
                verdict: None,
                extracted: thelemail_mime::extract(&mime, thelemail_mime::DEFAULT_MAX_TEXT_BYTES),
                mime: mime.clone(),
                attachments,
            };
            store_bodies(conn, std::slice::from_ref(&body))
        });
        if let Err(err) = stored {
            tracing::debug!("reader: body for {message_id} not stored: {err}");
        }
    }
    Ok(mime)
}

#[cfg(test)]
mod body_batch_tests {
    use std::time::Duration;

    use thelemail_api::Net;
    use tokio::sync::broadcast;

    use super::*;
    use crate::api::Auth;
    use crate::stub::{ACCOUNT, Seen, Stub, error};

    fn frame(manifest: &str, bodies: &str) -> String {
        let mut manifest = manifest.to_owned();
        while (manifest.len() as u32)
            .to_be_bytes()
            .iter()
            .any(|b| *b >= 0x80)
        {
            manifest.push(' ');
        }
        let prefix: String = (manifest.len() as u32)
            .to_be_bytes()
            .iter()
            .map(|b| char::from(*b))
            .collect();
        let payload = format!("{prefix}{manifest}{bodies}");
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    }

    fn item(id: &str, status: &str, size: usize) -> String {
        if status == "gone" || status == "deferred" {
            return format!(r#"{{"id":"{id}","status":"{status}"}}"#);
        }
        format!(
            r#"{{"id":"{id}","status":"{status}","body":{{"path":"/v1/messages/{id}/body","sizeBytes":{size}}},"attachments":[]}}"#
        )
    }

    fn pending(id: &str) -> PendingBody {
        PendingBody {
            rowid: 1,
            id: id.to_owned(),
            direction: "received".to_owned(),
            source: "inbound_external".to_owned(),
            sender: "someone@example.com".to_owned(),
            stored_at: "2026-12-05T22:54:41Z".to_owned(),
        }
    }

    fn quick(_: u32) -> Duration {
        Duration::from_millis(1)
    }

    async fn run(
        route: impl Fn(&Seen, usize) -> String + Send + Sync + 'static,
        ids: &[&str],
    ) -> (Stub, Auth, Result<(Vec<FetchedBody>, Vec<String>), String>) {
        let stub = Stub::start(route).await;
        let net = Net::new(stub.config()).expect("net");
        let (tx, _events) = broadcast::channel(16);
        let auth = Auth::new(tx);
        auth.adopt(ACCOUNT, "t1", Duration::from_secs(900), None);
        let chunk: Vec<PendingBody> = ids.iter().map(|id| pending(id)).collect();
        let ks = Keystore::new();
        let result = fetch_chunk(
            Api::new(&net, &auth),
            &ks,
            ACCOUNT,
            &chunk,
            None,
            &HashMap::new(),
            quick,
        )
        .await;
        (stub, auth, result)
    }

    fn per_message_reads(stub: &Stub) -> usize {
        stub.requests()
            .iter()
            .filter(|s| {
                s.path.starts_with("/v1/messages/")
                    && s.path != "/v1/messages/bodies"
                    && !s.path.ends_with("/body")
            })
            .count()
    }

    #[tokio::test]
    async fn a_chunk_is_fetched_in_batches_without_per_message_reads() {
        let (stub, _auth, result) = run(
            |s, hits| match (s.path.as_str(), hits) {
                ("/v1/messages/bodies", 1) => frame(
                    &format!(
                        r#"{{"items":[{},{},{},{}]}}"#,
                        item("a", "ready", 4),
                        item("b", "deferred", 0),
                        item("c", "single", 3),
                        item("d", "gone", 0)
                    ),
                    "AAAA",
                ),
                ("/v1/messages/bodies", _) => {
                    frame(&format!(r#"{{"items":[{}]}}"#, item("b", "ready", 2)), "BB")
                }
                ("/v1/messages/c/body", _) => {
                    "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nCCC"
                        .to_owned()
                }
                _ => error("404 Not Found", "not_found"),
            },
            &["a", "b", "c", "d"],
        )
        .await;
        let (_, gone) = result.expect("chunk");
        assert_eq!(gone, ["d"]);
        let batches: Vec<_> = stub
            .requests()
            .into_iter()
            .filter(|s| s.path == "/v1/messages/bodies")
            .collect();
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].method, "POST");
        assert_eq!(batches[0].body, r#"{"ids":["a","b","c","d"]}"#);
        assert_eq!(batches[1].body, r#"{"ids":["b"]}"#);
        assert_eq!(stub.hits("/v1/messages/c/body"), 1);
        assert_eq!(per_message_reads(&stub), 0);
    }

    #[tokio::test]
    async fn a_block_at_the_edge_backs_off_and_keeps_the_session() {
        let (stub, auth, result) = run(
            |s, hits| match (s.path.as_str(), hits) {
                ("/v1/messages/bodies", 1 | 2) => {
                    "HTTP/1.1 403 Forbidden\r\nServer: Caddy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
                }
                ("/v1/messages/bodies", _) => {
                    frame(&format!(r#"{{"items":[{}]}}"#, item("a", "gone", 0)), "")
                }
                _ => error("404 Not Found", "not_found"),
            },
            &["a"],
        )
        .await;
        assert!(result.is_ok(), "{:?}", result.err());
        assert_eq!(stub.hits("/v1/messages/bodies"), 3);
        assert_eq!(stub.hits("/v1/auth/refresh"), 0);
        assert!(!auth.is_lost(ACCOUNT));
    }

    #[tokio::test]
    async fn a_persistent_block_stops_the_pass() {
        let (stub, _auth, result) = run(
            |_, _| {
                "HTTP/1.1 403 Forbidden\r\nServer: Caddy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
            },
            &["a"],
        )
        .await;
        assert!(result.is_err());
        assert_eq!(stub.hits("/v1/messages/bodies"), BATCH_ATTEMPTS as usize);
    }

    #[tokio::test]
    async fn a_refused_batch_is_not_retried() {
        let (stub, _auth, result) =
            run(|_, _| error("400 Bad Request", "invalid_request"), &["a"]).await;
        assert!(result.is_err());
        assert_eq!(stub.hits("/v1/messages/bodies"), 1);
    }

    #[test]
    fn a_truncated_batch_is_unreadable() {
        let manifest = format!(r#"{{"items":[{}]}}"#, item("a", "ready", 4));
        let mut raw = (manifest.len() as u32).to_be_bytes().to_vec();
        raw.extend_from_slice(manifest.as_bytes());
        raw.extend_from_slice(b"AAA");
        assert!(matches!(
            crate::api::messages::parse_bodies(&raw),
            Err(ApiError::Decode(_))
        ));
        raw.extend_from_slice(b"AX");
        assert!(matches!(
            crate::api::messages::parse_bodies(&raw),
            Err(ApiError::Decode(_))
        ));
        raw.pop();
        let parsed = crate::api::messages::parse_bodies(&raw).expect("parse");
        assert_eq!(parsed[0].ciphertext, b"AAAA");
    }
}
