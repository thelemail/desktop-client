use std::sync::Arc;
use std::time::Duration;

use thelemail_files::{FileText, State};
use thelemail_preview_host::Extraction;
use thelemail_search::attachments::{self as queue, Due};
use thelemail_search::extract::attachment_file;
use thelemail_search::types::coverage;

use crate::Core;
use crate::attachments::{self, AttError};

const BATCH: usize = 2;
const LEASE: i64 = 180_000;
const JOB: Duration = Duration::from_secs(120);
const TIMEOUT_RETRIES: i64 = 2;
const MAX_FILE_CIPHERTEXT: i64 = 25 * 1024 * 1024;
const ORPHAN_BATCH: usize = 50;
const NETWORK_BACKOFF: i64 = 60_000;
const PARSER_BACKOFF: i64 = 600_000;
const IDLE_WAKE: i64 = 60_000;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

enum Outcome {
    Settled(i64, Option<&'static str>, Vec<(String, String)>, bool),
    Strike(&'static str),
    Timeout,
    Refund(i64, &'static str),
    Stop(i64, &'static str),
}

struct File {
    bytes: Vec<u8>,
    filename: String,
    mime: String,
}

fn file_state(state: State) -> (i64, Option<&'static str>) {
    match state {
        State::Complete => (coverage::COMPLETE, None),
        State::Partial => (coverage::PARTIAL, None),
        State::PasswordRequired => (coverage::PASSWORD_REQUIRED, None),
        State::Unsupported => (coverage::UNSUPPORTED, None),
        State::Malformed => (coverage::FAILED, Some("malformed")),
    }
}

fn with_index<T>(
    core: &Core,
    account_id: &str,
    f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>,
) -> Result<T, String> {
    core.mirror().with_conn(account_id, |conn| {
        if !thelemail_store::search_db::is_attached(conn) {
            return Err("detached".to_owned());
        }
        f(conn).map_err(|e| e.to_string())
    })
}

async fn blocking<T: Send + 'static>(
    core: &Arc<Core>,
    account_id: &str,
    f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, String> {
    let (core, account) = (core.clone(), account_id.to_owned());
    tokio::task::spawn_blocking(move || with_index(&core, &account, f))
        .await
        .map_err(|e| e.to_string())?
}

pub fn kick(core: &Arc<Core>, account_id: &str) {
    if !core
        .search()
        .extracting
        .lock()
        .expect("extracting")
        .insert(account_id.to_owned())
    {
        return;
    }
    let (core, account) = (core.clone(), account_id.to_owned());
    tokio::spawn(async move {
        run(&core, &account).await;
        core.search()
            .extracting
            .lock()
            .expect("extracting")
            .remove(&account);
        crate::ocr_text::kick(&core, &account);
        crate::semantic::kick(&core, &account);
    });
}

pub fn retry(core: &Core, account_id: &str) -> Result<(), String> {
    with_index(core, account_id, |conn| {
        thelemail_store::body_failures::retry_all(conn)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        queue::retry(conn).map(|_| ())
    })
}

async fn run(core: &Arc<Core>, account_id: &str) {
    if let Err(err) = blocking(core, account_id, queue::retry_epoch).await {
        tracing::debug!("search: attachment text not running: {err}");
        return;
    }
    loop {
        let at = now();
        let rows = blocking(core, account_id, move |conn| {
            queue::reclaim(conn, at)?;
            queue::due(conn, at, BATCH)
        })
        .await;
        let rows = match rows {
            Ok(rows) => rows,
            Err(err) => {
                tracing::debug!("search: attachment text stopped: {err}");
                return;
            }
        };
        if rows.is_empty() {
            if repair(core, account_id).await > 0 {
                continue;
            }
            let wake = blocking(core, account_id, move |conn| queue::next_wake(conn, at)).await;
            match wake {
                Ok(Some(next)) => {
                    let wait = (next - now()).clamp(1_000, IDLE_WAKE);
                    tokio::time::sleep(Duration::from_millis(wait as u64)).await;
                    continue;
                }
                _ => return,
            }
        }
        for due in rows {
            let lease = now() + LEASE;
            let claimed = {
                let due = due.clone();
                blocking(core, account_id, move |conn| {
                    queue::begin(conn, &due, lease)
                })
                .await
            };
            if !matches!(claimed, Ok(true)) {
                continue;
            }
            let outcome = work(core, account_id, &due).await;
            let stop = matches!(outcome, Outcome::Stop(..));
            let settled = {
                let due = due.clone();
                blocking(core, account_id, move |conn| settle(conn, &due, outcome)).await
            };
            if let Err(err) = settled {
                tracing::warn!("search: settling attachment text failed: {err}");
                return;
            }
            if stop {
                break;
            }
        }
    }
}

fn settle(conn: &rusqlite::Connection, due: &Due, outcome: Outcome) -> rusqlite::Result<()> {
    match outcome {
        Outcome::Settled(state, reason, parts, ocr) => {
            queue::settle(conn, due, state, reason, &parts)?;
            if ocr {
                queue::ocr_candidate(conn, &due.source_id, &due.attachment_id, due.content_rev)?;
            }
            Ok(())
        }
        Outcome::Strike(reason) => {
            queue::strike(conn, due, 0, reason, coverage::FAILED).map(|_| ())
        }
        Outcome::Timeout if due.attempts + 1 >= TIMEOUT_RETRIES => {
            queue::settle(conn, due, coverage::TIMEOUT, Some("timeout"), &[])
        }
        Outcome::Timeout => queue::strike(conn, due, 0, "timeout", coverage::TIMEOUT).map(|_| ()),
        Outcome::Refund(wait, reason) | Outcome::Stop(wait, reason) => {
            queue::refund(conn, due, now() + wait, reason)
        }
    }
}

async fn work(core: &Arc<Core>, account_id: &str, due: &Due) -> Outcome {
    let file = match bytes(core, account_id, due).await {
        Ok(file) => file,
        Err(outcome) => return outcome,
    };
    let helper = thelemail_preview_host::helper_path();
    let extraction = tokio::task::spawn_blocking(move || {
        thelemail_preview_host::extract(&helper, &file.bytes, &file.filename, &file.mime, JOB)
    })
    .await;
    match extraction {
        Ok(Extraction::Done(raw)) => match serde_json::from_slice::<FileText>(&raw) {
            Ok(text) => {
                let (state, reason) = file_state(text.state);
                Outcome::Settled(
                    state,
                    reason,
                    text.parts.into_iter().map(|p| (p.place, p.text)).collect(),
                    text.ocr,
                )
            }
            Err(_) => Outcome::Strike("reply"),
        },
        Ok(Extraction::TimedOut) => Outcome::Timeout,
        Ok(Extraction::Crashed) => Outcome::Strike("crash"),
        Ok(Extraction::Unavailable) | Err(_) => Outcome::Stop(PARSER_BACKOFF, "parser"),
    }
}

async fn missing(core: &Arc<Core>, account_id: &str, due: &Due) -> Outcome {
    let id = due.source_id.clone();
    let awaited = blocking(core, account_id, move |conn| absent(conn, &id)).await;
    match awaited {
        Ok(outcome) => outcome,
        Err(_) => Outcome::Stop(NETWORK_BACKOFF, "index"),
    }
}

fn absent(conn: &rusqlite::Connection, source_id: &str) -> rusqlite::Result<Outcome> {
    let awaited = thelemail_store::body_failures::awaited(conn, source_id)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    Ok(if awaited {
        Outcome::Refund(NETWORK_BACKOFF, "body")
    } else {
        Outcome::Strike("gone")
    })
}

async fn bytes(core: &Arc<Core>, account_id: &str, due: &Due) -> Result<File, Outcome> {
    if due.attachment_id.starts_with("mime:") {
        let (id, attachment) = (due.source_id.clone(), due.attachment_id.clone());
        let found = blocking(core, account_id, move |conn| {
            let mime: Option<Vec<u8>> = conn
                .query_row(
                    "SELECT b.mime FROM bodies b JOIN messages m ON m.rowid = b.rowid WHERE m.id = ?1",
                    [&id],
                    |r| r.get(0),
                )
                .ok()
                .flatten();
            Ok(mime.and_then(|m| attachment_file(&m, &attachment)))
        })
        .await;
        return match found {
            Ok(Some(file)) => Ok(File {
                bytes: file.bytes,
                filename: file.filename,
                mime: file.mime,
            }),
            Ok(None) => Err(missing(core, account_id, due).await),
            Err(_) => Err(Outcome::Stop(NETWORK_BACKOFF, "index")),
        };
    }
    let item = {
        let (core, account, message, attachment) = (
            core.clone(),
            account_id.to_owned(),
            due.source_id.clone(),
            due.attachment_id.clone(),
        );
        tokio::task::spawn_blocking(move || {
            attachments::mirrored_item(&core, &account, &message, &attachment)
        })
        .await
        .ok()
        .flatten()
    };
    let Some(item) = item else {
        return Err(missing(core, account_id, due).await);
    };
    if item.pointer.size_bytes > MAX_FILE_CIPHERTEXT {
        return Err(Outcome::Settled(
            coverage::RESOURCE_LIMITED,
            Some("size"),
            Vec::new(),
            false,
        ));
    }
    match attachments::frame(core, account_id, &due.source_id, &item).await {
        Ok(frame) => Ok(File {
            bytes: frame.payload.clone(),
            filename: frame.header.filename.clone(),
            mime: frame
                .header
                .content_type
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase(),
        }),
        Err(AttError::Locked) => Err(Outcome::Stop(NETWORK_BACKOFF, "locked")),
        Err(AttError::Network) => Err(Outcome::Refund(NETWORK_BACKOFF, "network")),
        Err(AttError::NoKey) => Err(Outcome::Strike("key")),
        Err(AttError::Damaged) => Err(Outcome::Strike("copy")),
        Err(AttError::Decrypt) => Err(Outcome::Strike("decrypt")),
    }
}

async fn repair(core: &Arc<Core>, account_id: &str) -> usize {
    let found = blocking(core, account_id, |conn| queue::orphans(conn, ORPHAN_BATCH)).await;
    let Ok(found) = found else {
        return 0;
    };
    let mut requeued = 0;
    for orphan in found {
        let seen = !core
            .search()
            .orphaned
            .lock()
            .expect("orphaned")
            .insert((account_id.to_owned(), orphan.source_id.clone()));
        let repaired = blocking(core, account_id, move |conn| {
            queue::repaired(conn, orphan.cause)?;
            if seen {
                queue::fail_text(conn, &orphan.source_id)?;
                return Ok(false);
            }
            thelemail_store::index::rebuild(conn, &orphan.source_id)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            Ok(true)
        })
        .await;
        if matches!(repaired, Ok(true)) {
            requeued += 1;
        }
    }
    requeued
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, params};

    const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";
    const GENERATION: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    const MIME: &str = "Subject: Harbour survey\r\n\
Content-Type: multipart/mixed; boundary=\"b\"\r\n\
\r\n\
--b\r\n\
Content-Type: text/plain\r\n\
\r\n\
Notes attached.\r\n\
--b\r\n\
Content-Type: text/plain; name=\"tides.txt\"\r\n\
Content-Disposition: attachment; filename=\"tides.txt\"\r\n\
\r\n\
High tide at six\r\n\
--b--\r\n";

    fn setup() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = thelemail_store::db::open_account_db(
            &dir.path().join("offline.db"),
            &thelemail_store::db::generate_db_key(),
            ACCOUNT,
        )
        .unwrap();
        let path =
            thelemail_store::search_db::search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap();
        thelemail_store::search_db::attach(&conn, &path, &[3; 32]).unwrap();
        conn.execute(
            "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, sender_display, \
             sender_address, snippet, synced_at, preview_state) VALUES ('m1','received','inbox','2026-08-31T10:00:00Z','Harbour survey','Mara Calloway','mara@thelemail.test','','t','ok')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) \
             SELECT rowid, ?1, '', 10, 't' FROM messages WHERE id = 'm1'",
            params![MIME.as_bytes()],
        )
        .unwrap();
        thelemail_store::index::refresh(&conn, "m1").unwrap();
        (dir, conn)
    }

    fn claim(conn: &Connection) -> Due {
        let due = queue::due(conn, now(), 1).unwrap().remove(0);
        assert!(queue::begin(conn, &due, now() + LEASE).unwrap());
        due
    }

    fn row(conn: &Connection) -> (i64, i64, Option<String>) {
        conn.query_row(
            "SELECT state, failures, reason FROM search_attachment_queue",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    }

    #[test]
    fn a_timeout_is_retried_once_then_settles_as_timeout() {
        let (_dir, conn) = setup();
        let due = claim(&conn);
        settle(&conn, &due, Outcome::Timeout).unwrap();
        assert_eq!(row(&conn).0, coverage::PENDING);
        let due = claim(&conn);
        settle(&conn, &due, Outcome::Timeout).unwrap();
        assert_eq!(
            row(&conn),
            (coverage::TIMEOUT, 0, Some("timeout".to_owned()))
        );
    }

    #[test]
    fn an_attachment_waits_for_a_body_that_is_not_here_yet() {
        let (_dir, conn) = setup();
        conn.execute("DELETE FROM bodies", []).unwrap();
        for _ in 0..5 {
            conn.execute("UPDATE search_attachment_queue SET next_at = 0", [])
                .unwrap();
            let due = claim(&conn);
            let outcome = absent(&conn, "m1").unwrap();
            settle(&conn, &due, outcome).unwrap();
        }
        assert_eq!(row(&conn), (coverage::PENDING, 0, Some("body".to_owned())));
    }

    #[test]
    fn an_attachment_missing_from_its_body_is_given_up() {
        let (_dir, conn) = setup();
        for _ in 0..3 {
            let due = claim(&conn);
            let outcome = absent(&conn, "m1").unwrap();
            settle(&conn, &due, outcome).unwrap();
        }
        assert_eq!(row(&conn).0, coverage::FAILED);
    }

    #[test]
    fn a_malformed_file_settles_failed_at_once() {
        let (_dir, conn) = setup();
        let due = claim(&conn);
        let (state, reason) = file_state(State::Malformed);
        settle(
            &conn,
            &due,
            Outcome::Settled(state, reason, Vec::new(), false),
        )
        .unwrap();
        assert_eq!(
            row(&conn),
            (coverage::FAILED, 0, Some("malformed".to_owned()))
        );
    }

    #[test]
    fn a_missing_parser_waits_without_counting() {
        let (_dir, conn) = setup();
        for _ in 0..5 {
            conn.execute("UPDATE search_attachment_queue SET next_at = 0", [])
                .unwrap();
            let due = claim(&conn);
            settle(&conn, &due, Outcome::Stop(PARSER_BACKOFF, "parser")).unwrap();
        }
        assert_eq!(
            row(&conn),
            (coverage::PENDING, 0, Some("parser".to_owned()))
        );
    }

    #[test]
    fn the_in_body_file_is_found_by_its_mime_index() {
        let file = attachment_file(MIME.as_bytes(), "mime:0").unwrap();
        assert_eq!(file.filename, "tides.txt");
        assert!(file.bytes.starts_with(b"High tide at six"));
        assert!(attachment_file(MIME.as_bytes(), "mime:1").is_none());
    }

    #[test]
    fn extracted_text_is_searchable_once_settled() {
        let (_dir, conn) = setup();
        let due = claim(&conn);
        let text = thelemail_files::extract_file(
            b"High tide at six",
            "tides.txt",
            "text/plain",
            thelemail_files::LIMITS,
        );
        let (state, reason) = file_state(text.state);
        let parts = text.parts.into_iter().map(|p| (p.place, p.text)).collect();
        settle(&conn, &due, Outcome::Settled(state, reason, parts, false)).unwrap();
        let hits: i64 = conn
            .query_row(
                "SELECT count(*) FROM search_parts p JOIN search_parts_fts f ON f.rowid = p.id
                 WHERE search_parts_fts MATCH 'tide' AND p.field = 6",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
    }
}
