use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use sha2::{Digest, Sha256};
use thelemail_api::Net;
use thelemail_keystore::TryRestoreArgs;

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

fn refresh_cookie_name(account_id: &str) -> String {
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
    core.net().forget_cookie(&refresh_cookie_name(account_id));
    core.net()
        .forget_cookie(&legacy_refresh_cookie_name(account_id));
    crate::keystore::forget_persisted(core, account_id);
    let purged = purge(account_id);
    let cookie = keychain::forget_refresh_cookie(account_id);
    let db_key = keychain::forget_db_key(account_id);
    purged.and(cookie).and(db_key)
}

pub async fn sign_out(core: &Arc<Core>, account_id: &str) -> Result<(), String> {
    crate::ids::account_id(account_id)?;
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
        ApiError::SessionLost | ApiError::Unauthorized(_) | ApiError::Forbidden(_) => {
            Unlock::Refused
        }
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
