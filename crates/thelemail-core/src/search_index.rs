use base64::Engine as _;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thelemail_keystore::{SearchError, SearchRefusal, SearchSession};
use thelemail_store::search_db;

use crate::Core;
use crate::keychain::{self, Read};

pub const DRAIN_BATCH: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    Locked,
    Failed,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    generation_id: String,
    bundle: String,
    installation_salt: String,
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn load(account_id: &str) -> Result<Option<Record>, Unavailable> {
    match keychain::search_record(account_id) {
        Read::Found(raw) => Ok(serde_json::from_str(&raw).ok()),
        Read::NotPresent => Ok(None),
        Read::Failed(err) => {
            tracing::warn!("search: keychain read failed: {err}");
            Err(Unavailable::Failed)
        }
    }
}

fn salt_of(record: &Record) -> Option<[u8; 32]> {
    b64()
        .decode(&record.installation_salt)
        .ok()
        .and_then(|raw| raw.try_into().ok())
}

fn refused(err: &SearchError) -> Unavailable {
    match err.refusal() {
        Some(SearchRefusal::Locked | SearchRefusal::NoSession) => Unavailable::Locked,
        _ => {
            tracing::warn!("search: opening the search root failed: {err}");
            Unavailable::Failed
        }
    }
}

fn open_root(core: &Core, account_id: &str) -> Result<(SearchSession, Record), Unavailable> {
    if let Some(record) = load(account_id)? {
        let bundle = b64().decode(&record.bundle).ok();
        if let (Some(bundle), Some(_)) = (bundle, salt_of(&record)) {
            match core.keystore().open_search_root(account_id, Some(&bundle)) {
                Ok(opened) if opened.session.generation_id() == record.generation_id => {
                    return Ok((opened.session, record));
                }
                Ok(_) => {}
                Err(err)
                    if matches!(
                        err.refusal(),
                        Some(SearchRefusal::StaleEpoch | SearchRefusal::Invalid)
                    ) => {}
                Err(err) => return Err(refused(&err)),
            }
        }
        if let Err(err) = keychain::forget_search_record(account_id) {
            tracing::warn!("search: dropping a refused search record failed: {err}");
        }
    }
    let opened = core
        .keystore()
        .open_search_root(account_id, None)
        .map_err(|err| refused(&err))?;
    let bundle = opened.minted_bundle.ok_or(Unavailable::Failed)?;
    let record = save(account_id, opened.session.generation_id(), &bundle)?;
    Ok((opened.session, record))
}

pub fn record(account_id: &str) -> Option<(String, Vec<u8>)> {
    let record = load(account_id).ok()??;
    let bundle = b64().decode(&record.bundle).ok()?;
    Some((record.generation_id, bundle))
}

fn save(account_id: &str, generation_id: &str, bundle: &[u8]) -> Result<Record, Unavailable> {
    let kept = load(account_id)
        .ok()
        .flatten()
        .filter(|r| r.generation_id == generation_id && salt_of(r).is_some())
        .map(|r| r.installation_salt);
    let installation_salt = kept.unwrap_or_else(|| {
        let mut salt = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut salt);
        b64().encode(salt)
    });
    let record = Record {
        generation_id: generation_id.to_owned(),
        bundle: b64().encode(bundle),
        installation_salt,
    };
    let raw = serde_json::to_string(&record).map_err(|_| Unavailable::Failed)?;
    keychain::put_search_record(account_id, &raw).map_err(|err| {
        tracing::warn!("search: saving the search record failed: {err}");
        Unavailable::Failed
    })?;
    Ok(record)
}

pub fn adopt(
    core: &Core,
    account_id: &str,
    generation_id: &str,
    bundle: &[u8],
) -> Result<(), Unavailable> {
    crate::ids::account_id(account_id).map_err(|_| Unavailable::Failed)?;
    let current = load(account_id)?.map(|r| r.generation_id);
    if current.as_deref() == Some(generation_id) && attached(core, account_id) {
        return Ok(());
    }
    save(account_id, generation_id, bundle)?;
    detach(core, account_id);
    Ok(())
}

pub fn prune(core: &Core, account_id: &str) {
    let Ok(Some(record)) = load(account_id) else {
        return;
    };
    if !attached(core, account_id) {
        return;
    }
    let root = crate::mirror::Mirror::root();
    let Ok(dir) = search_db::search_dir(&root, account_id) else {
        return;
    };
    if let Err(err) = search_db::remove_other_generations(&dir, &record.generation_id) {
        tracing::warn!("search: removing old generations failed: {err}");
    }
}

pub fn attached(core: &Core, account_id: &str) -> bool {
    core.mirror()
        .with_conn(account_id, |conn| Ok(search_db::is_attached(conn)))
        .unwrap_or(false)
}

pub fn ensure(core: &Core, account_id: &str) -> Result<(), Unavailable> {
    crate::ids::account_id(account_id).map_err(|_| Unavailable::Failed)?;
    if attached(core, account_id) {
        return Ok(());
    }
    let (session, record) = open_root(core, account_id)?;
    let salt = salt_of(&record).ok_or(Unavailable::Failed)?;
    let key = session.db_key(&salt).map_err(|err| refused(&err))?;
    drop(session);
    let root = crate::mirror::Mirror::root();
    let path = search_db::search_db_path(&root, account_id, &record.generation_id)
        .map_err(|_| Unavailable::Failed)?;
    core.mirror()
        .with_conn(account_id, |conn| {
            search_db::attach(conn, &path, &key).map_err(|e| e.to_string())
        })
        .map_err(|err| {
            tracing::warn!("search: attaching the index failed: {err}");
            Unavailable::Failed
        })?;
    core.search().forget(account_id);
    Ok(())
}

pub fn detach(core: &Core, account_id: &str) {
    core.search().forget(account_id);
    if !attached(core, account_id) {
        return;
    }
    if let Err(err) = core.mirror().with_conn(account_id, |conn| {
        search_db::detach(conn).map_err(|e| e.to_string())
    }) {
        tracing::warn!("search: detaching the index failed: {err}");
    }
}

pub fn drain(core: &Core, account_id: &str) -> Result<usize, String> {
    core.mirror().with_conn(account_id, |conn| {
        search_db::drain_dirty(conn, DRAIN_BATCH).map_err(|e| e.to_string())
    })
}

pub async fn catch_up(core: std::sync::Arc<Core>, account_id: String) {
    loop {
        let draining = core.clone();
        let id = account_id.clone();
        match tokio::task::spawn_blocking(move || drain(&draining, &id)).await {
            Ok(Ok(0)) => return,
            Ok(Ok(_)) => tokio::task::yield_now().await,
            Ok(Err(err)) => {
                tracing::warn!("search: indexing pending mail failed: {err}");
                return;
            }
            Err(err) => {
                tracing::warn!("search: indexing task failed: {err}");
                return;
            }
        }
    }
}
