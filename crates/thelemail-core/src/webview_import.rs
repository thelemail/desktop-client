use std::path::{Path, PathBuf};

use base64::Engine as _;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::Value;
use thelemail_i18n::Locale;
use thelemail_store::directory::{Pins, SeenRecord, seen, upsert_seen};
use thelemail_store::tlog::{LogState, put_state, state};
use thelemail_store::{StoreError, account_db_path, open_account_db};

use crate::Core;
use crate::accounts::{AccountRecord, Accounts, MAX_SLOT};
use crate::settings::{AppSettings, MIN_MAIL_LIST_WIDTH, Theme};

const MARKER: &str = "webview-import";
const OWN_PREFIX: &str = "own:";
const ROOT_HASH_BYTES: usize = 32;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dump {
    #[serde(default)]
    pub seen: Option<Vec<Value>>,
    #[serde(default)]
    pub tlog: Option<Vec<Value>>,
    #[serde(default)]
    pub prefs: Option<WebPrefs>,
    #[serde(default)]
    pub vault_count: Option<u64>,
    #[serde(default)]
    pub accounts: Option<Vec<Value>>,
    #[serde(default)]
    pub errors: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebPrefs {
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub list_width: Option<String>,
    #[serde(default)]
    pub compose_expanded: Option<String>,
    #[serde(default)]
    pub reply_pane: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebSeen {
    address: String,
    version: u64,
    key_fingerprint: String,
    #[serde(default)]
    account_id: Option<String>,
    first_seen_at: i64,
    last_seen_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebLogState {
    origin: String,
    tree_size: u64,
    root_hash_b64: String,
    updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Prefs {
    pub theme: Option<Theme>,
    pub locale: Option<Locale>,
    pub mail_list_width: Option<u32>,
    pub compose_expanded: bool,
    pub reply_pane: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebSlot {
    account_id: String,
    slot: u8,
    #[serde(default)]
    email: String,
    added_at: i64,
    last_active_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    pub slots: Vec<AccountRecord>,
    pub contacts: Vec<SeenRecord>,
    pub own: Vec<(String, SeenRecord)>,
    pub logs: Vec<LogState>,
    pub prefs: Option<Prefs>,
    pub skipped: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Written {
    pub pins: usize,
    pub logs: usize,
    pub kept: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Pending,
    Imported,
    Cleared,
}

#[derive(Debug, PartialEq, Eq)]
enum Merge<T> {
    Write(T),
    Keep,
    Conflict,
}

pub fn plan(dump: &Dump) -> Plan {
    let mut plan = Plan::default();
    for row in dump.seen.iter().flatten() {
        match seen_row(row) {
            Some(Pin::Contact(record)) => plan.contacts.push(record),
            Some(Pin::Own(account, record)) => plan.own.push((account, record)),
            None => plan.skipped += 1,
        }
    }
    for row in dump.tlog.iter().flatten() {
        match log_row(row) {
            Some(log) => plan.logs.push(log),
            None => plan.skipped += 1,
        }
    }
    for row in dump.accounts.iter().flatten() {
        match slot_row(row) {
            Some(record)
                if !plan
                    .slots
                    .iter()
                    .any(|r| r.slot == record.slot || r.account_id == record.account_id) =>
            {
                plan.slots.push(record)
            }
            _ => plan.skipped += 1,
        }
    }
    plan.prefs = dump.prefs.as_ref().map(prefs);
    plan
}

fn slot_row(row: &Value) -> Option<AccountRecord> {
    let web: WebSlot = serde_json::from_value(row.clone()).ok()?;
    crate::ids::account_id(&web.account_id).ok()?;
    if web.slot > MAX_SLOT || web.added_at < 0 || web.last_active_at < 0 {
        return None;
    }
    Some(AccountRecord {
        account_id: web.account_id,
        slot: web.slot,
        email: web.email,
        added_at: web.added_at,
        last_active_at: web.last_active_at,
        verdict: None,
    })
}

pub fn adopt_slots(accounts: &Accounts, slots: &[AccountRecord]) -> usize {
    let mut adopted = 0;
    for record in slots {
        if accounts.by_id(&record.account_id).is_some() {
            continue;
        }
        let record = match accounts.by_slot(record.slot) {
            None => record.clone(),
            Some(_) => match accounts.allocate_slot() {
                Some(slot) => AccountRecord {
                    slot,
                    ..record.clone()
                },
                None => continue,
            },
        };
        accounts.upsert(record);
        adopted += 1;
    }
    adopted
}

enum Pin {
    Contact(SeenRecord),
    Own(String, SeenRecord),
}

fn seen_row(row: &Value) -> Option<Pin> {
    let web: WebSeen = serde_json::from_value(row.clone()).ok()?;
    if web.first_seen_at < 0 || web.last_seen_at < 0 || i64::try_from(web.version).is_err() {
        return None;
    }
    let key_fingerprint = fingerprint(&web.key_fingerprint)?;
    let account_id = web.account_id.filter(|id| !id.is_empty());
    let record = |address: String| SeenRecord {
        address,
        version: web.version,
        key_fingerprint: key_fingerprint.clone(),
        account_id: account_id.clone(),
        first_seen_at: web.first_seen_at.min(web.last_seen_at),
        last_seen_at: web.last_seen_at,
        pq_key_fingerprint: None,
        identity: None,
    };
    match web.address.strip_prefix(OWN_PREFIX) {
        Some(rest) => {
            let (account, address) = rest.split_once(':')?;
            crate::ids::account_id(account).ok()?;
            Some(Pin::Own(account.to_owned(), record(address_of(address)?)))
        }
        None => Some(Pin::Contact(record(address_of(&web.address)?))),
    }
}

fn address_of(raw: &str) -> Option<String> {
    let address = raw.trim().to_lowercase();
    let (local, domain) = address.split_once('@')?;
    let plain = |part: &str| !part.is_empty() && !part.chars().any(|c| c.is_whitespace());
    (plain(local) && plain(domain) && !domain.contains('@')).then_some(address)
}

fn fingerprint(raw: &str) -> Option<String> {
    let fingerprint = raw.to_ascii_lowercase();
    let hex = fingerprint.bytes().all(|b| b.is_ascii_hexdigit());
    (hex && matches!(fingerprint.len(), 40 | 64)).then_some(fingerprint)
}

fn log_row(row: &Value) -> Option<LogState> {
    let web: WebLogState = serde_json::from_value(row.clone()).ok()?;
    if web.origin.is_empty() || web.updated_at < 0 || i64::try_from(web.tree_size).is_err() {
        return None;
    }
    let root_hash = base64::engine::general_purpose::STANDARD
        .decode(web.root_hash_b64)
        .ok()
        .filter(|root| root.len() == ROOT_HASH_BYTES)?;
    Some(LogState {
        origin: web.origin,
        tree_size: web.tree_size,
        root_hash,
        updated_at: web.updated_at,
    })
}

fn prefs(web: &WebPrefs) -> Prefs {
    Prefs {
        theme: match web.theme.as_deref() {
            Some("light") => Some(Theme::Light),
            Some("dark") => Some(Theme::Dark),
            Some("auto") => Some(Theme::System),
            _ => None,
        },
        locale: web.locale.as_deref().and_then(Locale::parse),
        mail_list_width: web
            .list_width
            .as_deref()
            .and_then(|w| w.trim().parse::<u32>().ok())
            .filter(|w| *w >= MIN_MAIL_LIST_WIDTH),
        compose_expanded: web.compose_expanded.as_deref() == Some("1"),
        reply_pane: web.reply_pane.as_deref() != Some("0"),
    }
}

fn merge_seen(existing: Option<SeenRecord>, incoming: &SeenRecord) -> Merge<SeenRecord> {
    let Some(existing) = existing else {
        return Merge::Write(incoming.clone());
    };
    let first_seen_at = existing.first_seen_at.min(incoming.first_seen_at);
    if incoming.version > existing.version {
        return Merge::Write(SeenRecord {
            first_seen_at,
            last_seen_at: existing.last_seen_at.max(incoming.last_seen_at),
            ..incoming.clone()
        });
    }
    if incoming.version == existing.version
        && incoming.key_fingerprint != existing.key_fingerprint.to_ascii_lowercase()
    {
        return Merge::Conflict;
    }
    if first_seen_at < existing.first_seen_at {
        return Merge::Write(SeenRecord {
            first_seen_at,
            ..existing
        });
    }
    Merge::Keep
}

fn merge_log(existing: Option<LogState>, incoming: &LogState) -> Merge<LogState> {
    match existing {
        None => Merge::Write(incoming.clone()),
        Some(existing) if incoming.tree_size > existing.tree_size => Merge::Write(incoming.clone()),
        Some(existing)
            if incoming.tree_size == existing.tree_size
                && incoming.root_hash != existing.root_hash =>
        {
            Merge::Conflict
        }
        Some(_) => Merge::Keep,
    }
}

pub fn write_account(
    conn: &Connection,
    account_id: &str,
    plan: &Plan,
) -> Result<Written, StoreError> {
    let tx = conn.unchecked_transaction()?;
    let mut written = Written::default();
    let own = plan
        .own
        .iter()
        .filter(|(owner, _)| owner == account_id)
        .map(|(_, record)| (Pins::Own, record));
    let contacts = plan.contacts.iter().map(|record| (Pins::Contacts, record));
    for (pins, record) in contacts.chain(own) {
        match merge_seen(seen(&tx, pins, &record.address)?, record) {
            Merge::Write(next) => {
                upsert_seen(&tx, pins, &next)?;
                written.pins += 1;
            }
            Merge::Conflict => written.kept += 1,
            Merge::Keep => {}
        }
    }
    for log in &plan.logs {
        match merge_log(state(&tx, &log.origin)?, log) {
            Merge::Write(next) => {
                put_state(&tx, &next)?;
                written.logs += 1;
            }
            Merge::Conflict => written.kept += 1,
            Merge::Keep => {}
        }
    }
    tx.commit()?;
    Ok(written)
}

pub fn apply_prefs(settings: &mut AppSettings, prefs: &Prefs) {
    if let Some(theme) = prefs.theme {
        settings.theme = theme;
    }
    if let Some(locale) = prefs.locale {
        settings.locale = Some(locale.code().to_owned());
    }
    if prefs.mail_list_width.is_some() {
        settings.mail_list_width = prefs.mail_list_width;
    }
    settings.compose_expanded = prefs.compose_expanded;
    settings.reply_pane = prefs.reply_pane;
}

pub fn import(core: &Core, dump: &Dump) -> Result<(), String> {
    for error in &dump.errors {
        tracing::warn!("webview import: unreadable store: {error}");
    }
    let leftovers = dump.vault_count.unwrap_or(0);
    if leftovers > 0 {
        tracing::warn!("webview import: {leftovers} vault rows left in the webview");
    }
    let plan = plan(dump);
    let slots = adopt_slots(core.accounts(), &plan.slots);
    let accounts = crate::keystore::local_accounts();
    let mut total = Written::default();
    let mut failed = 0;
    for account_id in &accounts {
        match write_into(account_id, &plan) {
            Ok(written) => {
                total.pins += written.pins;
                total.logs += written.logs;
                total.kept += written.kept;
            }
            Err(err) => {
                failed += 1;
                tracing::warn!("webview import: account store unavailable: {err}");
            }
        }
    }
    if let Some(prefs) = &plan.prefs
        && core.settings().edit(|s| apply_prefs(s, prefs))
    {
        core.settings()
            .save()
            .map_err(|e| format!("saving settings failed: {e}"))?;
    }
    tracing::info!(
        "webview import: {} accounts, {} slots, {} pins, {} log states, {} kept, {} skipped",
        accounts.len(),
        slots,
        total.pins,
        total.logs,
        total.kept,
        plan.skipped
    );
    if failed > 0 {
        return Err(format!("{failed} account stores could not be written"));
    }
    Ok(())
}

fn write_into(account_id: &str, plan: &Plan) -> Result<Written, String> {
    let key = crate::keychain::ensure_db_key(account_id)?;
    let path =
        account_db_path(&crate::paths::data_root(), account_id).map_err(|e| e.to_string())?;
    let conn = open_account_db(&path, &key, account_id).map_err(|e| e.to_string())?;
    write_account(&conn, account_id, plan).map_err(|e| e.to_string())
}

pub fn stage() -> Stage {
    stage_in(&crate::paths::data_root())
}

pub fn mark(stage: Stage) -> std::io::Result<()> {
    mark_in(&crate::paths::data_root(), stage)
}

fn marker_path(root: &Path) -> PathBuf {
    root.join(MARKER)
}

fn stage_in(root: &Path) -> Stage {
    match std::fs::read_to_string(marker_path(root))
        .as_deref()
        .map(str::trim)
    {
        Ok("imported") => Stage::Imported,
        Ok("cleared") => Stage::Cleared,
        _ => Stage::Pending,
    }
}

fn mark_in(root: &Path, stage: Stage) -> std::io::Result<()> {
    let text = match stage {
        Stage::Pending => return remove_marker(root),
        Stage::Imported => "imported",
        Stage::Cleared => "cleared",
    };
    std::fs::create_dir_all(root)?;
    let path = marker_path(root);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
}

fn remove_marker(root: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(marker_path(root)) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
