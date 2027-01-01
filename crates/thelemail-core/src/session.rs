use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use sha2::{Digest, Sha256};
use thelemail_api::Net;
use thelemail_keystore::TryRestoreArgs;
use zeroize::Zeroizing;

use crate::api::{ApiError, REFRESH_SKEW};
use crate::{Core, keychain};

static SAVED_SESSION: Mutex<()> = Mutex::new(());

fn saved_session_lock() -> MutexGuard<'static, ()> {
    SAVED_SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn refresh_cookie_suffix(account_id: &str) -> String {
    let digest = Sha256::digest(account_id.as_bytes());
    hex::encode(&digest[..4])
}

pub(crate) fn refresh_cookie_name(account_id: &str) -> String {
    format!("rt_{}", refresh_cookie_suffix(account_id))
}

fn legacy_refresh_cookie_name(account_id: &str) -> String {
    format!("refresh_token_{}", refresh_cookie_suffix(account_id))
}

fn find_refresh_cookie(cookies: &[(String, String)], account_id: &str) -> Option<String> {
    let name = refresh_cookie_name(account_id);
    let legacy = legacy_refresh_cookie_name(account_id);
    cookies
        .iter()
        .find(|(cookie_name, _)| *cookie_name == name)
        .or_else(|| {
            cookies
                .iter()
                .find(|(cookie_name, _)| *cookie_name == legacy)
        })
        .map(|(_, value)| value.to_owned())
}

fn changed_cookie<'a>(saved: &str, current: Option<&'a str>) -> Option<&'a str> {
    current.filter(|value| !value.is_empty() && *value != saved)
}

fn place_cookie(net: &Net, account_id: &str, value: Option<&str>) {
    let name = refresh_cookie_name(account_id);
    net.forget_cookie(&name);
    net.forget_cookie(&legacy_refresh_cookie_name(account_id));
    if let Some(value) = value
        && let Err(err) = net.import_cookie(&name, value)
    {
        tracing::warn!("session: the sign-in cookie was not stored: {err}");
    }
}

pub(crate) fn held_cookie(net: &Net, account_id: &str) -> Option<Zeroizing<String>> {
    find_refresh_cookie(&net.export_cookies(), account_id).map(Zeroizing::new)
}

pub(crate) fn swap_cookie(
    net: &Net,
    account_id: &str,
    value: Option<&str>,
) -> Option<Zeroizing<String>> {
    let held = held_cookie(net, account_id);
    place_cookie(net, account_id, value);
    held
}

pub fn sync_persisted(net: &Net, account_id: &str) {
    let _guard = saved_session_lock();
    let keychain::Read::Found(saved) = keychain::refresh_cookie(account_id) else {
        return;
    };
    let current = find_refresh_cookie(&net.export_cookies(), account_id);
    let Some(value) = changed_cookie(&saved, current.as_deref()) else {
        return;
    };
    if let Err(err) = keychain::put_refresh_cookie(account_id, value) {
        tracing::warn!("session: could not update the saved sign-in: {err}");
    }
}

pub fn persist(core: &Core, account_id: &str) -> Result<bool, String> {
    crate::ids::account_id(account_id)?;
    let _guard = saved_session_lock();
    let Some(value) = find_refresh_cookie(&core.net().export_cookies(), account_id) else {
        return Ok(false);
    };
    keychain::put_refresh_cookie(account_id, &value)?;
    Ok(true)
}

pub fn restore(core: &Core, account_id: &str) -> Result<bool, String> {
    crate::ids::account_id(account_id)?;
    match keychain::refresh_cookie(account_id) {
        keychain::Read::Found(value) => {
            core.net()
                .import_cookie(&refresh_cookie_name(account_id), &value)
                .map_err(|e| e.to_string())?;
            Ok(true)
        }
        keychain::Read::NotPresent => Ok(false),
        keychain::Read::Failed(err) => Err(err),
    }
}

pub fn forget(
    core: &Core,
    account_id: &str,
    purge: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    crate::ids::account_id(account_id)?;
    let _guard = saved_session_lock();
    core.auth().forget(account_id);
    core.account().forget(account_id);
    core.passkeys().forget(account_id);
    core.net().forget_cookie(&refresh_cookie_name(account_id));
    core.net()
        .forget_cookie(&legacy_refresh_cookie_name(account_id));
    crate::keystore::forget_persisted(core, account_id);
    let purged = purge(account_id);
    let cookie = keychain::forget_refresh_cookie(account_id);
    let db_key = keychain::forget_db_key(account_id);
    let search = keychain::forget_search_record(account_id);
    let dpop = core.auth().dpop().forget(account_id);
    purged.and(cookie).and(db_key).and(search).and(dpop)
}

pub async fn sign_out(core: &Arc<Core>, account_id: &str) -> Result<(), String> {
    crate::ids::account_id(account_id)?;
    crate::search_share::stop(core, account_id).await;
    if let Err(err) = crate::api::session::logout(core.api(), account_id).await {
        tracing::warn!("session: server sign-out failed: {err}");
    }
    core.realtime().close(account_id);
    let cleared = core.clone();
    let id = account_id.to_owned();
    let forgotten = tokio::task::spawn_blocking(move || {
        crate::keystore::clear_account(&cleared, &id);
        forget(&cleared, &id, |id| cleared.mirror().purge(id))
    })
    .await
    .map_err(|e| e.to_string())?;
    core.accounts().remove(account_id);
    forgotten
}

pub async fn sign_out_all(core: &Arc<Core>) -> Result<(), String> {
    let records = core.accounts().list();
    let current = core
        .accounts()
        .active()
        .filter(|id| records.iter().any(|r| r.account_id == *id))
        .or_else(|| records.first().map(|r| r.account_id.clone()));
    for r in &records {
        crate::search_share::stop(core, &r.account_id).await;
    }
    if let Some(current) = current
        && let Err(err) = crate::api::session::logout_all(core.api(), &current).await
    {
        tracing::warn!("session: server sign-out of every account failed: {err}");
    }
    core.realtime().close_all();
    let cleared = core.clone();
    let ids: Vec<String> = records.into_iter().map(|r| r.account_id).collect();
    let forgotten = tokio::task::spawn_blocking(move || {
        crate::keystore::clear_all(&cleared);
        ids.iter()
            .map(|id| forget(&cleared, id, |id| cleared.mirror().purge(id)))
            .fold(Ok(()), Result::and)
    })
    .await
    .map_err(|e| e.to_string())?;
    core.accounts().clear();
    forgotten
}

const FRESH_RETRY: Duration = Duration::from_secs(30);

pub async fn keep_fresh(core: Arc<Core>, account_id: String) {
    loop {
        if core.auth().is_lost(&account_id) {
            core.auth().revived(&account_id).notified().await;
            continue;
        }
        let wait = core
            .auth()
            .expires_in(&account_id)
            .map_or(FRESH_RETRY, |left| left.saturating_sub(REFRESH_SKEW));
        tokio::time::sleep(wait.max(Duration::from_secs(1))).await;
        if core.auth().fresh(core.net(), &account_id).await.is_err() {
            tokio::time::sleep(FRESH_RETRY).await;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlock {
    Open,
    Refused,
    Unreachable,
}

fn unlock_failure(err: &ApiError) -> Unlock {
    match err {
        ApiError::SessionLost | ApiError::Unauthorized(_) => Unlock::Refused,
        ApiError::Forbidden(_) if !err.is_edge_block() => Unlock::Refused,
        _ => Unlock::Unreachable,
    }
}

pub async fn ensure_unlocked(core: &Arc<Core>, account_id: &str) -> Unlock {
    let status = crate::keystore::status(core);
    let Some(account) = status.accounts.iter().find(|a| a.account_id == account_id) else {
        return Unlock::Refused;
    };
    if account.unlocked {
        return Unlock::Open;
    }
    if !account.has_persistent {
        return Unlock::Refused;
    }
    if let Err(err) = core.auth().fresh(core.net(), account_id).await {
        return unlock_failure(&err);
    }
    let half = match crate::api::session::persistent_half(core.api(), account_id).await {
        Ok(half) => half,
        Err(err) => {
            tracing::warn!("session: no server half: {err}");
            return unlock_failure(&err);
        }
    };
    let restoring = core.clone();
    let args = TryRestoreArgs {
        account_id: account_id.to_owned(),
        server_half: Some(half.as_str().to_owned()),
    };
    let restored = tokio::task::spawn_blocking(move || {
        crate::keystore::try_restore_from_persistent(&restoring, args)
    })
    .await;
    match restored {
        Ok(restored) if restored.ok => {
            if let Some(email) = restored.email.as_deref() {
                core.accounts().set_email(account_id, email);
            }
            Unlock::Open
        }
        Ok(restored) => {
            tracing::warn!(
                "session: saved vault did not open: {}",
                restored.reason.unwrap_or("unknown")
            );
            Unlock::Refused
        }
        Err(err) => {
            tracing::warn!("session: restoring the vault failed: {err}");
            Unlock::Refused
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{legacy_refresh_cookie_name, refresh_cookie_name};

    #[test]
    fn a_block_at_the_edge_keeps_the_account_signed_in() {
        use super::{Unlock, unlock_failure};
        use crate::api::{ApiError, ErrorBody};
        assert!(matches!(
            unlock_failure(&ApiError::Forbidden(None)),
            Unlock::Unreachable
        ));
        let body: ErrorBody =
            serde_json::from_str(r#"{"code":"forbidden","message":"no"}"#).expect("body");
        assert!(matches!(
            unlock_failure(&ApiError::Forbidden(Some(body))),
            Unlock::Refused
        ));
        assert!(matches!(
            unlock_failure(&ApiError::SessionLost),
            Unlock::Refused
        ));
    }

    #[tokio::test]
    async fn a_held_token_is_renewed_a_minute_before_it_expires() {
        use crate::stub::{ACCOUNT, Stub, json, refreshed};
        let stub = Stub::start(|s, _| match s.path.as_str() {
            "/v1/auth/refresh" => refreshed("next"),
            _ => json("200 OK", "{}"),
        })
        .await;
        let core = std::sync::Arc::new(crate::Core::with_net(
            thelemail_api::Net::new(stub.config()).expect("net"),
        ));
        core.auth().adopt(
            ACCOUNT,
            "old",
            super::REFRESH_SKEW + std::time::Duration::from_millis(300),
            None,
        );
        let task = tokio::spawn(super::keep_fresh(core.clone(), ACCOUNT.to_owned()));
        tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
        task.abort();
        assert_eq!(stub.hits("/v1/auth/refresh"), 1);
        assert!(core.auth().expires_in(ACCOUNT).unwrap() > super::REFRESH_SKEW);
    }

    #[tokio::test]
    async fn signing_out_of_all_revokes_every_session_in_one_call_and_forgets_each_account() {
        use crate::keychain;
        use crate::stub::{Stub, no_content};
        let stub = Stub::start(|_, _| no_content()).await;
        let core = std::sync::Arc::new(crate::Core::with_net(
            thelemail_api::Net::new(stub.config()).expect("net"),
        ));
        let ids: Vec<String> = (0..3).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        for (n, id) in ids.iter().enumerate() {
            core.auth()
                .dpop()
                .proof(Some(id), "GET", "https://api.thelemail.test/v1/me", None, 0)
                .expect("proof key");
            assert!(core.auth().dpop().holds(id));
            core.accounts().add(id, &format!("ada{n}@thelemail.test"));
            core.net()
                .import_cookie(&refresh_cookie_name(id), &format!("rt-{n}"))
                .unwrap();
            keychain::put_refresh_cookie(id, &format!("rt-{n}")).unwrap();
            keychain::put_db_key(id, &"ab".repeat(32)).unwrap();
        }
        core.accounts().activate(&ids[1]);

        super::sign_out_all(&core).await.unwrap();

        let seen = stub.requests();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].path, "/v1/auth/logout/all");
        assert_eq!(seen[0].header("x-account-id"), Some(ids[1].as_str()));
        let sent = seen[0].header("cookie").unwrap_or_default();
        for id in &ids {
            assert!(sent.contains(&refresh_cookie_name(id)), "{sent}");
            assert!(matches!(
                keychain::refresh_cookie(id),
                keychain::Read::NotPresent
            ));
            assert!(matches!(keychain::db_key(id), keychain::Read::NotPresent));
            assert!(matches!(
                keychain::local_half(id),
                keychain::Read::NotPresent
            ));
            assert!(!crate::paths::accounts_root().join(id).exists());
            assert!(!core.auth().dpop().holds(id));
        }
        assert!(core.accounts().is_empty());
        assert!(
            core.net()
                .export_cookies()
                .iter()
                .all(|(name, _)| !name.starts_with("rt_"))
        );
    }

    #[test]
    fn cookie_name_matches_the_backend_derivation() {
        assert_eq!(
            refresh_cookie_name("11111111-2222-3333-4444-555555555555"),
            expected("11111111-2222-3333-4444-555555555555")
        );
        assert_ne!(
            refresh_cookie_name("11111111-2222-3333-4444-555555555555"),
            refresh_cookie_name("99999999-2222-3333-4444-555555555555"),
            "each account must get its own cookie"
        );
    }

    fn expected(account_id: &str) -> String {
        use sha2::{Digest, Sha256};
        let sum = Sha256::digest(account_id.as_bytes());
        format!("rt_{}", hex::encode(&sum[..4]))
    }

    #[test]
    fn the_suffix_is_eight_hex_characters() {
        let name = refresh_cookie_name("11111111-2222-3333-4444-555555555555");
        let suffix = name.strip_prefix("rt_").expect("prefix");
        assert_eq!(suffix.len(), 8);
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()));
    }

    fn jar(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn a_session_left_under_the_old_name_is_still_persisted() {
        let id = "11111111-2222-3333-4444-555555555555";
        let cookies = jar(&[(&legacy_refresh_cookie_name(id), "carried-over")]);
        assert_eq!(
            super::find_refresh_cookie(&cookies, id),
            Some("carried-over".to_owned())
        );
    }

    #[test]
    fn the_host_only_cookie_wins_over_a_stale_legacy_one() {
        let id = "11111111-2222-3333-4444-555555555555";
        let cookies = jar(&[
            (&legacy_refresh_cookie_name(id), "stale"),
            (&refresh_cookie_name(id), "current"),
        ]);
        assert_eq!(
            super::find_refresh_cookie(&cookies, id),
            Some("current".to_owned())
        );
    }

    #[test]
    fn another_accounts_cookie_is_never_persisted() {
        let id = "11111111-2222-3333-4444-555555555555";
        let other = "99999999-2222-3333-4444-555555555555";
        let cookies = jar(&[(&refresh_cookie_name(other), "theirs")]);
        assert_eq!(super::find_refresh_cookie(&cookies, id), None);
    }

    #[test]
    fn the_saved_cookie_is_replaced_only_when_the_jar_moved_on() {
        assert_eq!(super::changed_cookie("old", Some("new")), Some("new"));
        assert_eq!(super::changed_cookie("same", Some("same")), None);
        assert_eq!(super::changed_cookie("old", None), None);
        assert_eq!(super::changed_cookie("old", Some("")), None);
    }

    #[test]
    fn both_names_share_one_suffix() {
        let id = "11111111-2222-3333-4444-555555555555";
        let suffix = refresh_cookie_name(id)
            .strip_prefix("rt_")
            .expect("prefix")
            .to_owned();
        assert_eq!(
            legacy_refresh_cookie_name(id),
            format!("refresh_token_{suffix}")
        );
    }

    #[test]
    fn a_panic_while_saving_does_not_block_later_saves() {
        let _ = std::thread::spawn(|| {
            let _guard = super::saved_session_lock();
            panic!("keychain write failed");
        })
        .join();
        drop(super::saved_session_lock());
    }
}
