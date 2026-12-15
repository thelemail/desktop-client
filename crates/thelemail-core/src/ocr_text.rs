use std::sync::Arc;
use std::time::{Duration, Instant};

use thelemail_files::scan;
use thelemail_preview_proto::OcrPage;
use thelemail_search::attachments::{self as queue, OCR_LANGS, OcrDue};
use thelemail_search::types::{SourceKey, coverage};
use thelemail_search::writer;

use crate::Core;
use crate::attachments::{self, AttError};

const LOCATOR: i64 = 1_000_000;
const RETRIES: i64 = 2;
const PAGE_WAIT: Duration = Duration::from_millis(scan::PAGE_MS);
const OPEN_WAIT: Duration = Duration::from_secs(30);
const MODEL_WAIT: Duration = Duration::from_secs(30);
const IDLE_WAKE: i64 = 60_000;
const NETWORK_BACKOFF: i64 = 60_000;
const MAX_BACKOFF: i64 = 3_600_000;
const MAX_FILE_CIPHERTEXT: i64 = 25 * 1024 * 1024;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn backoff(attempt: i64) -> i64 {
    (NETWORK_BACKOFF << attempt.clamp(0, 6)).min(MAX_BACKOFF)
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    Page {
        page: i64,
        text: String,
        confidence: i64,
        last: bool,
        image: bool,
    },
    Settle {
        state: i64,
        through: Option<i64>,
    },
    Defer(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fail {
    Unavailable,
    Crashed,
    TimedOut,
}

pub(crate) fn step_of(page: OcrPage) -> Step {
    match page {
        OcrPage::Page {
            page,
            pages,
            text,
            confidence,
            image,
            ..
        } => Step::Page {
            page: i64::from(page),
            text,
            confidence: i64::from(confidence.min(100)),
            last: page >= pages,
            image,
        },
        OcrPage::Done { pages } => {
            let pages = i64::from(pages);
            Step::Settle {
                state: if pages > scan::FILE_PAGES as i64 {
                    coverage::PARTIAL
                } else {
                    coverage::COMPLETE
                },
                through: Some(pages.min(scan::FILE_PAGES as i64)),
            }
        }
        OcrPage::Limit => Step::Settle {
            state: coverage::PARTIAL,
            through: None,
        },
        OcrPage::Malformed | OcrPage::PasswordRequired | OcrPage::Unsupported => Step::Settle {
            state: coverage::FAILED,
            through: None,
        },
    }
}

pub(crate) fn step_of_fail(fail: Fail, due: &OcrDue, at: i64) -> Step {
    match fail {
        Fail::Unavailable => Step::Defer(at + backoff(due.attempts)),
        Fail::Crashed | Fail::TimedOut if due.attempts < RETRIES => {
            Step::Defer(at + backoff(due.attempts))
        }
        Fail::Crashed | Fail::TimedOut => Step::Settle {
            state: coverage::FAILED,
            through: None,
        },
    }
}

pub(crate) fn spent(due: &OcrDue) -> bool {
    due.slice >= scan::PAGES as i64 || due.ms >= scan::DOCUMENT_MS as i64
}

pub(crate) fn apply(
    conn: &rusqlite::Connection,
    due: &OcrDue,
    step: &Step,
    ms: i64,
) -> rusqlite::Result<bool> {
    match step {
        Step::Defer(until) => {
            queue::defer_ocr(conn, due, *until)?;
            Ok(false)
        }
        Step::Page {
            page,
            text,
            confidence,
            last,
            image,
        } => {
            let place = if *image {
                "ocr:image".to_owned()
            } else {
                format!("ocr:page:{page}")
            };
            writer::put_ocr_text(
                conn,
                &SourceKey::message(&due.source_id),
                &due.attachment_id,
                &place,
                LOCATOR + page,
                text.trim(),
            )?;
            queue::ocr_page(conn, due, *page, Some(*confidence), ms)?;
            if *last {
                queue::ocred(conn, due, coverage::COMPLETE, scan::LOW_CONFIDENCE as i64)?;
            } else {
                queue::refresh_coverage(conn, &due.source_id)?;
            }
            Ok(*last)
        }
        Step::Settle { state, through } => {
            let through = through.unwrap_or(due.from - 1);
            if through > 0 {
                queue::ocr_page(conn, due, through, None, ms)?;
            }
            queue::ocred(conn, due, *state, scan::LOW_CONFIDENCE as i64)?;
            Ok(true)
        }
    }
}

pub fn enabled(core: &Core) -> bool {
    core.settings().current().scan_text
}

pub fn kick(core: &Arc<Core>, account_id: &str) {
    if !enabled(core)
        || !core
            .search()
            .reading
            .lock()
            .expect("reading")
            .insert(account_id.to_owned())
    {
        return;
    }
    let (core, account) = (core.clone(), account_id.to_owned());
    tokio::spawn(async move {
        run(&core, &account).await;
        core.search()
            .reading
            .lock()
            .expect("reading")
            .remove(&account);
    });
}

pub fn set_enabled(core: &Arc<Core>, on: bool) {
    if core.settings().edit(|s| s.scan_text = on)
        && let Err(err) = core.settings().save()
    {
        tracing::warn!("settings: saving failed: {err}");
    }
    if on {
        for account in core.accounts().list() {
            if crate::search_index::attached(core, &account.account_id) {
                kick(core, &account.account_id);
                crate::search_share::nudge(core, &account.account_id);
            }
        }
    }
}

pub fn continue_partial(core: &Arc<Core>, account_id: &str) -> Result<usize, String> {
    let n = with_index(core, account_id, queue::continue_ocr)?;
    kick(core, account_id);
    Ok(n)
}

pub fn partial(core: &Core, account_id: &str) -> i64 {
    with_index(core, account_id, queue::ocr_partial).unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanTarget {
    pub message_id: String,
    pub attachment_id: String,
    pub filename: Option<String>,
    pub nth: i64,
}

impl ScanTarget {
    fn resolve(&self, conn: &rusqlite::Connection) -> rusqlite::Result<Option<String>> {
        queue::ocr_target(
            conn,
            &self.message_id,
            &self.attachment_id,
            self.filename.as_deref(),
            self.nth,
        )
    }
}

pub fn scan_languages(
    core: &Core,
    account_id: &str,
    target: &ScanTarget,
) -> Option<queue::OcrScan> {
    if !enabled(core) {
        return None;
    }
    let target = target.clone();
    with_index(core, account_id, move |c| match target.resolve(c)? {
        Some(id) => queue::ocr_scan(c, &target.message_id, &id),
        None => Ok(None),
    })
    .ok()
    .flatten()
}

pub fn narrow(
    core: &Arc<Core>,
    account_id: &str,
    target: &ScanTarget,
    langs: &[&str],
) -> Result<bool, String> {
    let picked: Vec<&str> = OCR_LANGS
        .iter()
        .copied()
        .filter(|l| langs.contains(l))
        .collect();
    if picked.is_empty() {
        return Err("langs".to_owned());
    }
    let joined = (picked.len() < OCR_LANGS.len()).then(|| picked.join("+"));
    let target = target.clone();
    let changed = with_index(core, account_id, move |c| match target.resolve(c)? {
        Some(id) => queue::narrow_ocr(c, &target.message_id, &id, joined.as_deref()),
        None => Ok(false),
    })?;
    if changed {
        kick(core, account_id);
    }
    Ok(changed)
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

async fn model_idle(core: &Core) {
    while core.search().semantic().loaded() {
        tokio::time::sleep(MODEL_WAIT).await;
    }
}

async fn run(core: &Arc<Core>, account_id: &str) {
    if let Err(err) = blocking(core, account_id, queue::ocr_backfill).await {
        tracing::debug!("search: reading scans not running: {err}");
        return;
    }
    loop {
        if !enabled(core) {
            return;
        }
        model_idle(core).await;
        let gated = crate::search_share::sharing(core, account_id);
        let at = now();
        let rows = blocking(core, account_id, move |c| queue::ocr_due(c, at, 1, gated)).await;
        let due = match rows {
            Ok(mut rows) if !rows.is_empty() => rows.remove(0),
            Ok(_) => match blocking(core, account_id, move |c| queue::ocr_next_wake(c, at)).await {
                Ok(Some(next)) => {
                    let wait = (next - now()).clamp(1_000, IDLE_WAKE);
                    tokio::time::sleep(Duration::from_millis(wait as u64)).await;
                    continue;
                }
                _ => return,
            },
            Err(err) => {
                tracing::debug!("search: reading scans stopped: {err}");
                return;
            }
        };
        let heavy = core.search().heavy.lock().await;
        let settled = read(core, account_id, due).await;
        drop(heavy);
        match settled {
            Ok(true) => crate::search_share::nudge(core, account_id),
            Ok(false) => {}
            Err(err) => {
                tracing::warn!("search: reading a scan failed: {err}");
                return;
            }
        }
    }
}

struct File {
    bytes: Vec<u8>,
    filename: String,
    mime: String,
}

async fn read(core: &Arc<Core>, account_id: &str, mut due: OcrDue) -> Result<bool, String> {
    if spent(&due) {
        return settle(core, account_id, due, partial_step(), 0).await;
    }
    let file = match file(core, account_id, &due).await {
        Ok(file) => file,
        Err(step) => return settle(core, account_id, due, step, 0).await,
    };
    let langs = due.langs.clone().unwrap_or_else(|| OCR_LANGS.join("+"));
    let helper = thelemail_preview_host::helper_path();
    let opened = tokio::task::spawn_blocking(move || {
        let data = thelemail_preview_host::tessdata(&langs).map_err(|_| Fail::Unavailable)?;
        thelemail_preview_host::Scan::start(
            &helper,
            &data,
            &file.bytes,
            &file.filename,
            &file.mime,
            &langs,
            OPEN_WAIT,
        )
        .map_err(fail_of)
    })
    .await
    .map_err(|e| e.to_string())?;
    let mut session = match opened {
        Ok(session) => session,
        Err(fail) => {
            let step = step_of_fail(fail, &due, now());
            return settle(core, account_id, due, step, 0).await;
        }
    };
    loop {
        if spent(&due) {
            return settle(core, account_id, due, partial_step(), 0).await;
        }
        let from = due.from.clamp(1, i64::from(u32::MAX)) as u32;
        let started = Instant::now();
        let (back, page) = tokio::task::spawn_blocking(move || {
            let page = session.next(from, PAGE_WAIT).map_err(fail_of);
            (session, page)
        })
        .await
        .map_err(|e| e.to_string())?;
        session = back;
        let ms = started.elapsed().as_millis() as i64;
        let step = match page {
            Ok(page) => step_of(page),
            Err(fail) => step_of_fail(fail, &due, now()),
        };
        let more = matches!(step, Step::Page { last: false, .. });
        let next = match &step {
            Step::Page { page, .. } => Some(*page),
            _ => None,
        };
        let done = settle(core, account_id, due.clone(), step, ms).await?;
        if !more {
            return Ok(done);
        }
        if !enabled(core) {
            return Ok(false);
        }
        let Some(page) = next else {
            return Ok(done);
        };
        due.from = page + 1;
        due.slice += 1;
        due.ms += ms;
        due.attempts = 0;
    }
}

fn partial_step() -> Step {
    Step::Settle {
        state: coverage::PARTIAL,
        through: None,
    }
}

fn fail_of(err: thelemail_preview_host::ScanError) -> Fail {
    match err {
        thelemail_preview_host::ScanError::Unavailable => Fail::Unavailable,
        thelemail_preview_host::ScanError::Crashed => Fail::Crashed,
        thelemail_preview_host::ScanError::TimedOut => Fail::TimedOut,
    }
}

async fn settle(
    core: &Arc<Core>,
    account_id: &str,
    due: OcrDue,
    step: Step,
    ms: i64,
) -> Result<bool, String> {
    blocking(core, account_id, move |c| apply(c, &due, &step, ms)).await
}

async fn file(core: &Arc<Core>, account_id: &str, due: &OcrDue) -> Result<File, Step> {
    let failed = Step::Settle {
        state: coverage::FAILED,
        through: None,
    };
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
            Ok(mime.and_then(|m| thelemail_search::extract::attachment_file(&m, &attachment)))
        })
        .await;
        return match found {
            Ok(Some(f)) => Ok(File {
                bytes: f.bytes,
                filename: f.filename,
                mime: f.mime,
            }),
            Ok(None) => Err(failed),
            Err(_) => Err(Step::Defer(now() + NETWORK_BACKOFF)),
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
        return Err(failed);
    };
    if item.pointer.size_bytes > MAX_FILE_CIPHERTEXT {
        return Err(partial_step());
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
        Err(AttError::Locked) => Err(Step::Defer(now() + NETWORK_BACKOFF)),
        Err(AttError::Network) => Err(Step::Defer(now() + backoff(due.attempts))),
        Err(AttError::NoKey | AttError::Damaged | AttError::Decrypt) => Err(failed),
    }
}

#[cfg(test)]
mod tests;
