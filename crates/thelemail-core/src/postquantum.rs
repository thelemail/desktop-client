use std::sync::Arc;

use serde::Serialize;

use crate::Core;
use crate::api::{ApiError, Call, ErrorCode, addresses, me};
use crate::send::dispatch::reload_account_keys;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    Switched,
    NotReady,
    Unavailable,
    ReauthenticationRequired,
    Failed,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Introduction<'a> {
    previous_key_fingerprint: &'a str,
    signature: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddKey<'a> {
    public_key_armored: &'a str,
    encrypted_private_key: &'a str,
    introduction: Introduction<'a>,
    proof_of_possession: &'a str,
}

pub async fn activate(core: &Arc<Core>, account_id: &str) -> Activation {
    let _guard = crate::account_keys::key_lock(account_id).await;
    let Ok(profile) = me::get(core.api(), account_id).await else {
        return Activation::Failed;
    };
    if profile.post_quantum() {
        return Activation::Switched;
    }
    if !profile.post_quantum_ready() {
        return Activation::NotReady;
    }
    let Ok(mut owned) = addresses::list(core.api(), account_id).await else {
        return Activation::Failed;
    };
    owned.sort_by_key(|a| !a.is_primary);
    let emails: Vec<String> = owned
        .into_iter()
        .filter(|a| !a.shared)
        .map(|a| a.email)
        .collect();
    if let Err(err) = crate::productkeys::require(core, account_id).await {
        tracing::warn!("postquantum: {account_id} not switched: {err}");
        return Activation::Failed;
    }
    let clock = core.net().clock_offset_ms();
    let (c, id) = (core.clone(), account_id.to_owned());
    let prepared = tokio::task::spawn_blocking(move || {
        c.keystore().prepare_post_quantum_key(&id, &emails, clock)
    })
    .await;
    let prepared = match prepared {
        Ok(Ok(prepared)) => prepared,
        Ok(Err("pq_key_exists")) => return Activation::Switched,
        Ok(Err("locked" | "not_opaque")) => return Activation::Unavailable,
        _ => return Activation::Failed,
    };
    let body = AddKey {
        public_key_armored: &prepared.public_key_armored,
        encrypted_private_key: &prepared.encrypted_private_key,
        introduction: Introduction {
            previous_key_fingerprint: &prepared.introduction_key_fingerprint_hex,
            signature: &prepared.introduction_signature_b64,
        },
        proof_of_possession: &prepared.proof_of_possession_b64,
    };
    let sent = core
        .api()
        .empty(
            account_id,
            Call::post("/v1/me/keys/internal-pq").json(&body),
        )
        .await;
    core.keystore().abandon_post_quantum_key(account_id);
    let outcome = match sent {
        Ok(()) | Err(ApiError::Conflict(_)) => Activation::Switched,
        Err(e) if e.code() == Some(&ErrorCode::ReauthenticationRequired) => {
            return Activation::ReauthenticationRequired;
        }
        Err(e) if e.code() == Some(&ErrorCode::KeyRotationUnavailable) => {
            return Activation::NotReady;
        }
        Err(_) => return Activation::Failed,
    };
    if reload_account_keys(core, account_id).await.is_err() {
        return Activation::Failed;
    }
    outcome
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Activation, activate};
    use crate::directory::tests::{rig, unlock};
    use crate::stub::{error, json as reply};

    fn profile(extra: Value) -> String {
        let mut me = json!({
            "accountId": "acct",
            "email": "ada@thelemail.test",
            "status": "active",
            "createdAt": "2026-01-01T00:00:00Z",
            "keyFingerprint": "ab".repeat(32),
            "keyVersion": 1,
            "mailWriteProfile": "mail-classic-v1"
        });
        if let (Some(me), Some(extra)) = (me.as_object_mut(), extra.as_object()) {
            me.extend(extra.clone());
        }
        me.to_string()
    }

    const ADDRESSES: &str =
        r#"{"addresses":[{"id":"a1","email":"ada@thelemail.test","isPrimary":true}]}"#;
    const ADD: &str = "/v1/me/keys/internal-pq";

    #[tokio::test]
    async fn an_admitted_account_posts_a_key_introduced_by_its_account_key() {
        let me = profile(json!({}));
        let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
            "/v1/me" => reply("200 OK", &me),
            "/v1/me/addresses" => reply("200 OK", ADDRESSES),
            ADD => reply("201 Created", "{}"),
            _ => error("500 Internal Server Error", "internal_error"),
        })
        .await;
        let key = unlock(&core, &account);

        activate(&core, &account).await;

        let posted: Vec<Value> = stub
            .requests()
            .iter()
            .filter(|s| s.path == ADD)
            .map(|s| serde_json::from_str(&s.body).unwrap())
            .collect();
        assert_eq!(posted.len(), 1);
        let body = &posted[0];
        assert!(
            body["publicKeyArmored"]
                .as_str()
                .unwrap()
                .contains("PGP PUBLIC KEY")
        );
        assert!(!body["encryptedPrivateKey"].as_str().unwrap().is_empty());
        assert!(!body["proofOfPossession"].as_str().unwrap().is_empty());
        assert_eq!(
            body["introduction"]["previousKeyFingerprint"]
                .as_str()
                .map(str::to_lowercase),
            key["fingerprint"].as_str().map(str::to_lowercase)
        );
    }

    #[tokio::test]
    async fn an_account_that_is_not_admitted_posts_nothing() {
        for blocker in [
            "not_admitted",
            "rollout_stopped",
            "device_outdated",
            "unavailable",
        ] {
            let me = profile(json!({"pqAdmissionBlocker": blocker}));
            let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
                "/v1/me" => reply("200 OK", &me),
                _ => error("500 Internal Server Error", "internal_error"),
            })
            .await;
            unlock(&core, &account);
            assert_eq!(activate(&core, &account).await, Activation::NotReady);
            assert_eq!(stub.hits(ADD), 0);
        }
    }

    #[tokio::test]
    async fn a_switched_account_posts_nothing() {
        let me =
            profile(json!({"mailWriteProfile": "mail-pq-v1", "pqKeyFingerprint": "cd".repeat(32)}));
        let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
            "/v1/me" => reply("200 OK", &me),
            _ => error("500 Internal Server Error", "internal_error"),
        })
        .await;
        unlock(&core, &account);
        assert_eq!(activate(&core, &account).await, Activation::Switched);
        assert_eq!(stub.hits(ADD), 0);
    }

    #[tokio::test]
    async fn a_sign_in_that_is_too_old_is_reported_and_leaves_no_key_behind() {
        let me = profile(json!({}));
        let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
            "/v1/me" => reply("200 OK", &me),
            "/v1/me/addresses" => reply("200 OK", ADDRESSES),
            ADD => error("403 Forbidden", "reauthentication_required"),
            _ => error("500 Internal Server Error", "internal_error"),
        })
        .await;
        unlock(&core, &account);
        assert_eq!(
            activate(&core, &account).await,
            Activation::ReauthenticationRequired
        );
        assert_eq!(stub.hits(ADD), 1);
        assert!(!matches!(
            core.keystore().get_pq_public_key(&account),
            thelemail_keystore::GetPublicKeyResponse::Ok { .. }
        ));
    }
}
