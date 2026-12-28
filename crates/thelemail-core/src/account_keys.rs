use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use serde::Serialize;
use thelemail_keystore::{
    AccountKeyList, AuthScheme, CommitKeyRotationArgs, CommitKeyRotationResponse,
    GetPublicKeyResponse, ListAccountKeysResponse, LoadAccountKeysArgs, PrepareKeyRotationArgs,
    PrepareKeyRotationResponse, PreparedKeyTransition,
};
use tokio::sync::OwnedMutexGuard;

use crate::Core;
use crate::api::{ApiError, Call, ErrorCode, addresses};
use crate::keystore::OwnKeyBlock;
use crate::productkeys::{self, Blocked};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub fingerprint_hex: String,
    pub key_version: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verification {
    Unknown,
    Verified,
    Unverified,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    pub current: Option<Key>,
    pub history: Vec<Key>,
    pub pq: Option<Key>,
    pub verification: Verification,
    pub incomplete: bool,
    pub locked: bool,
    pub legacy_sign_in: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rotated {
    pub previous: String,
    pub current: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RotateError {
    #[error(transparent)]
    Head(#[from] Blocked),
    #[error("sign-in upgrade required")]
    SignIn,
    #[error("key history incomplete")]
    History,
    #[error("vault locked")]
    Locked,
    #[error("rotation unavailable")]
    Unavailable,
    #[error("rotated too recently")]
    TooSoon,
    #[error("new key not saved")]
    NotSaved,
    #[error("rotation failed")]
    Failed,
    #[error("reauthentication declined")]
    Cancelled,
}

fn locks() -> &'static Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(Default::default)
}

pub async fn key_lock(account_id: &str) -> OwnedMutexGuard<()> {
    let lock = locks()
        .lock()
        .expect("key locks")
        .entry(account_id.to_owned())
        .or_default()
        .clone();
    lock.lock_owned().await
}

async fn reload(core: &Arc<Core>, account_id: &str) -> Result<AccountKeyList, ApiError> {
    let list: AccountKeyList = core
        .api()
        .json(account_id, Call::get("/v1/me/keys"))
        .await?;
    let current_version = list.current_version;
    let current_pq_version = list.current_pq_version;
    let args = LoadAccountKeysArgs::from_list(account_id, list);
    let _ = crate::keystore::load_account_keys(core, args).await;
    Ok(AccountKeyList {
        current_version,
        current_pq_version,
        keys: Vec::new(),
    })
}

fn listed(core: &Core, account_id: &str) -> Option<(Option<Key>, Vec<Key>)> {
    match core.keystore().list_account_keys(account_id) {
        ListAccountKeysResponse::Ok { keys, .. } => {
            let mut current = None;
            let mut history = Vec::new();
            for key in keys {
                let entry = Key {
                    fingerprint_hex: key.fingerprint_hex,
                    key_version: key.key_version,
                };
                if key.is_current {
                    current = Some(entry);
                } else {
                    history.push(entry);
                }
            }
            history.sort_by_key(|k| std::cmp::Reverse(k.key_version));
            Some((current, history))
        }
        ListAccountKeysResponse::Err { .. } => None,
    }
}

fn current_fingerprint(core: &Core, account_id: &str) -> Option<String> {
    listed(core, account_id)
        .and_then(|(current, _)| current)
        .map(|k| k.fingerprint_hex.to_lowercase())
}

fn legacy_sign_in(core: &Core, account_id: &str) -> bool {
    crate::keystore::status(core)
        .accounts
        .iter()
        .any(|a| a.account_id == account_id && a.auth_scheme == AuthScheme::SrpV1)
}

pub async fn post_quantum_confirmed(core: &Arc<Core>, account_id: &str) -> bool {
    matches!(
        core.keystore().get_pq_public_key(account_id),
        GetPublicKeyResponse::Ok { .. }
    ) && crate::keystore::confirm_own_key(core, account_id)
        .await
        .is_ok()
}

pub async fn overview(core: &Arc<Core>, account_id: &str) -> Overview {
    let server = reload(core, account_id).await;
    let incomplete = server.is_err();
    let legacy_sign_in = legacy_sign_in(core, account_id);
    let Some((current, history)) = listed(core, account_id) else {
        return Overview {
            current: None,
            history: Vec::new(),
            pq: None,
            verification: Verification::Unknown,
            incomplete,
            locked: true,
            legacy_sign_in,
        };
    };
    let pq = match core.keystore().get_pq_public_key(account_id) {
        GetPublicKeyResponse::Ok { fingerprint, .. } => Some(Key {
            fingerprint_hex: hex::encode(fingerprint),
            key_version: server
                .as_ref()
                .ok()
                .and_then(|l| l.current_pq_version)
                .unwrap_or_default(),
        }),
        _ => None,
    };
    let verification = if current.is_none() {
        Verification::Unknown
    } else {
        match crate::keystore::confirm_own_key(core, account_id).await {
            Ok(()) => Verification::Verified,
            Err(OwnKeyBlock::Unverified) => Verification::Unverified,
            Err(OwnKeyBlock::Unreachable) => Verification::Unreachable,
        }
    };
    Overview {
        current,
        history,
        pq,
        verification,
        incomplete,
        locked: false,
        legacy_sign_in,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Transition<'a> {
    previous_key_fingerprint: &'a str,
    signature: String,
}

impl<'a> From<&'a PreparedKeyTransition> for Transition<'a> {
    fn from(t: &'a PreparedKeyTransition) -> Self {
        Self {
            previous_key_fingerprint: &t.previous_key_fingerprint_hex,
            signature: base64::engine::general_purpose::STANDARD.encode(&t.signature),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Rotation<'a> {
    expected_key_version: i64,
    public_key_armored: &'a str,
    encrypted_private_key: &'a str,
    transitions: Vec<Transition<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pq_endorsement: Option<Transition<'a>>,
}

fn prepare_failure(code: &str) -> RotateError {
    match code {
        "not_opaque" => RotateError::SignIn,
        "stale_key_version" | "key_history_incomplete" => RotateError::History,
        "locked" => RotateError::Locked,
        _ => RotateError::Failed,
    }
}

fn api_failure(err: &ApiError) -> RotateError {
    match err.code() {
        Some(ErrorCode::AccountKeyStale) => RotateError::History,
        Some(ErrorCode::KeyRotationUnavailable) => RotateError::Unavailable,
        _ if matches!(err, ApiError::RateLimited { .. }) => RotateError::TooSoon,
        _ => RotateError::Failed,
    }
}

async fn address_emails(core: &Arc<Core>, account_id: &str) -> Result<Vec<String>, ApiError> {
    let mut owned = addresses::list(core.api(), account_id).await?;
    owned.sort_by_key(|a| !a.is_primary);
    Ok(owned.into_iter().map(|a| a.email).collect())
}

pub async fn rotate(
    core: &Arc<Core>,
    account_id: &str,
    progress: impl Fn(usize) + Send + Sync,
) -> Result<Rotated, RotateError> {
    let _guard = key_lock(account_id).await;
    progress(1);
    productkeys::require(core, account_id).await?;
    let list = reload(core, account_id)
        .await
        .map_err(|e| api_failure(&e))?;
    let previous = current_fingerprint(core, account_id).unwrap_or_default();
    let emails = address_emails(core, account_id)
        .await
        .map_err(|e| api_failure(&e))?;
    let prepared = crate::keystore::prepare_key_rotation(
        core,
        PrepareKeyRotationArgs {
            account_id: account_id.to_owned(),
            emails,
            expected_key_version: list.current_version,
        },
    )
    .await
    .map_err(|_| RotateError::Failed)?;
    let (public_key_armored, encrypted_private_key, fingerprint_hex, transitions, pq_endorsement) =
        match prepared {
            PrepareKeyRotationResponse::Ok {
                public_key_armored,
                encrypted_private_key,
                fingerprint_hex,
                transitions,
                pq_endorsement,
                ..
            } => (
                public_key_armored,
                encrypted_private_key,
                fingerprint_hex,
                transitions,
                pq_endorsement,
            ),
            PrepareKeyRotationResponse::Err { code, .. } => return Err(prepare_failure(code)),
        };
    progress(2);
    let body = Rotation {
        expected_key_version: list.current_version,
        public_key_armored: &public_key_armored,
        encrypted_private_key: &encrypted_private_key,
        transitions: transitions.iter().map(Transition::from).collect(),
        pq_endorsement: pq_endorsement.as_ref().map(Transition::from),
    };
    let sent = core
        .api()
        .empty(account_id, Call::post("/v1/me/keys/rotations").json(&body))
        .await;
    let rotated = Rotated {
        previous,
        current: fingerprint_hex.clone(),
    };
    if let Err(err) = sent {
        if err.code() == Some(&ErrorCode::ReauthenticationRequired) {
            core.keystore().abandon_key_rotation(account_id);
            return Err(RotateError::Cancelled);
        }
        if err.status().is_some() {
            core.keystore().abandon_key_rotation(account_id);
            return Err(api_failure(&err));
        }
        let _ = reload(core, account_id).await;
        core.keystore().abandon_key_rotation(account_id);
        if current_fingerprint(core, account_id).as_deref()
            != Some(fingerprint_hex.to_lowercase().as_str())
        {
            tracing::warn!("key rotation: publish outcome unknown: {err}");
            return Err(RotateError::Failed);
        }
        progress(4);
        crate::account::load_profile(core, account_id).await;
        return Ok(rotated);
    }
    progress(3);
    let committed = core.keystore().commit_key_rotation(CommitKeyRotationArgs {
        account_id: account_id.to_owned(),
        fingerprint_hex: fingerprint_hex.clone(),
    });
    let _ = reload(core, account_id).await;
    if !matches!(committed, CommitKeyRotationResponse::Ok { .. })
        && current_fingerprint(core, account_id).as_deref()
            != Some(fingerprint_hex.to_lowercase().as_str())
    {
        return Err(RotateError::NotSaved);
    }
    progress(4);
    crate::account::load_profile(core, account_id).await;
    Ok(rotated)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;

    use serde_json::{Value, json};

    use super::*;
    use crate::directory::tests::{rig, unlock};
    use crate::stub::{error, json as reply};

    const ADDRESSES: &str =
        r#"{"addresses":[{"id":"a1","email":"ada@thelemail.test","isPrimary":true}]}"#;
    const ROTATIONS: &str = "/v1/me/keys/rotations";

    fn key_list(key: &Value) -> String {
        json!({
            "currentVersion": 1,
            "keys": [{
                "keyVersion": 1,
                "scope": "account",
                "keyFingerprint": key["fingerprint"],
                "publicKeyArmored": key["publicKey"],
                "encryptedPrivateKey": key["encryptedPrivateKey"],
                "privateState": "available",
                "isCurrent": true
            }]
        })
        .to_string()
    }

    async fn rotation_rig(
        answer: impl Fn(usize) -> String + Send + Sync + 'static,
    ) -> (crate::stub::Stub, Arc<Core>, String, Value) {
        let served = Arc::new(StdMutex::new(String::new()));
        let keys = served.clone();
        let (stub, core, account) = rig(move |seen, hits| match seen.path.as_str() {
            "/v1/me/keys" => reply("200 OK", &keys.lock().unwrap()),
            "/v1/me/addresses" => reply("200 OK", ADDRESSES),
            ROTATIONS => answer(hits),
            _ => error("404 Not Found", "not_found"),
        })
        .await;
        let key = unlock(&core, &account);
        *served.lock().unwrap() = key_list(&key);
        (stub, core, account, key)
    }

    #[tokio::test]
    async fn a_rotation_publishes_a_key_introduced_by_the_current_one() {
        let (stub, core, account, key) = rotation_rig(|_| reply("201 Created", "{}")).await;
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let steps = seen.clone();
        let rotated = rotate(&core, &account, move |s| steps.lock().unwrap().push(s))
            .await
            .expect("rotated");
        let posted: Vec<Value> = stub
            .requests()
            .iter()
            .filter(|s| s.path == ROTATIONS)
            .map(|s| serde_json::from_str(&s.body).unwrap())
            .collect();
        assert_eq!(posted.len(), 1);
        let body = &posted[0];
        assert_eq!(body["expectedKeyVersion"], 1);
        assert!(
            body["publicKeyArmored"]
                .as_str()
                .unwrap()
                .contains("PGP PUBLIC KEY")
        );
        assert_eq!(
            body["transitions"][0]["previousKeyFingerprint"]
                .as_str()
                .map(str::to_lowercase),
            key["fingerprint"].as_str().map(str::to_lowercase)
        );
        assert!(
            !body["transitions"][0]["signature"]
                .as_str()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            rotated.previous,
            key["fingerprint"].as_str().unwrap().to_lowercase()
        );
        assert_ne!(rotated.current.to_lowercase(), rotated.previous);
        assert_eq!(*seen.lock().unwrap(), vec![1, 2, 3, 4]);
    }

    #[tokio::test]
    async fn a_paused_policy_keeps_the_key_and_posts_nothing() {
        let (stub, core, account, key) = rotation_rig(|_| reply("201 Created", "{}")).await;
        core.policy().hold(crate::policy::Standing::NeedsReset);
        assert_eq!(
            rotate(&core, &account, |_| {}).await,
            Err(RotateError::Head(Blocked::Paused))
        );
        assert_eq!(stub.hits(ROTATIONS), 0);
        assert_eq!(
            current_fingerprint(&core, &account),
            key["fingerprint"].as_str().map(str::to_lowercase)
        );
    }

    #[tokio::test]
    async fn a_refused_rotation_maps_the_reason_and_keeps_the_old_key() {
        for (status, code, want) in [
            (
                "429 Too Many Requests",
                "rate_limited",
                RotateError::TooSoon,
            ),
            ("409 Conflict", "account_key_stale", RotateError::History),
            (
                "403 Forbidden",
                "key_rotation_unavailable",
                RotateError::Unavailable,
            ),
            (
                "500 Internal Server Error",
                "internal_error",
                RotateError::Failed,
            ),
        ] {
            let (_, core, account, key) = rotation_rig(move |_| error(status, code)).await;
            assert_eq!(rotate(&core, &account, |_| {}).await, Err(want));
            assert_eq!(
                current_fingerprint(&core, &account),
                key["fingerprint"].as_str().map(str::to_lowercase)
            );
        }
    }

    #[test]
    fn prepare_codes_map_to_what_the_user_can_do() {
        assert_eq!(prepare_failure("not_opaque"), RotateError::SignIn);
        assert_eq!(prepare_failure("stale_key_version"), RotateError::History);
        assert_eq!(
            prepare_failure("key_history_incomplete"),
            RotateError::History
        );
        assert_eq!(prepare_failure("locked"), RotateError::Locked);
        assert_eq!(prepare_failure("no_emails"), RotateError::Failed);
    }
}
