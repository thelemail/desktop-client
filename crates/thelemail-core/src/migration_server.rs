use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use thelemail_trust::Family;

use crate::Core;
use crate::opaque_server::Server;
use crate::stub::{Seen, Stub, error, json as reply, no_content};

const PINNED_CONFIG: &str = "0372dabb860974b2e2eefa80fcb2305f709feefe1b66280ad9280cbed9de6f32";
const KEY_NAMESPACE: uuid::Uuid = uuid::uuid!("7d0f1c56-3b0e-5a8e-9b57-2f6b4a0c1e11");
const PRODUCT_KEYS: &str = "/v1/me/product-keys/app";

pub(crate) const GOOD_CODE: &str = "123456";

#[derive(Default)]
pub(crate) struct Behaviour {
    pub(crate) two_factor: bool,
    pub(crate) recovery_two_factor: bool,
    pub(crate) hidden_keys: bool,
    pub(crate) corrupt: Option<&'static str>,
    pub(crate) lost_activations: usize,
    pub(crate) pending_polls: usize,
    pub(crate) lost_head: bool,
    pub(crate) rival: Option<Value>,
    pub(crate) wrong_passkey: bool,
    pub(crate) refuse: Option<(&'static str, &'static str, &'static str)>,
}

#[derive(Default)]
struct State {
    product_keys: Value,
    crypto: Value,
    keys: Value,
    root: Value,
    secrets: HashMap<String, Value>,
    bundles: HashMap<String, Value>,
    uploads: HashMap<String, Value>,
    foreign_uploads: usize,
    migration: Value,
    staged: Value,
    recovery: Value,
    passkey: Value,
    descriptor: String,
    behaviour: Behaviour,
}

pub(crate) struct MigrationServer {
    account_id: String,
    opaque: Server,
    state: Mutex<State>,
}

fn b64(raw: impl AsRef<[u8]>) -> String {
    base64::engine::general_purpose::STANDARD.encode(raw)
}

fn unb64(value: &Value) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(value.as_str().expect("base64 text"))
        .expect("base64")
}

fn sha(raw: impl AsRef<[u8]>) -> String {
    b64(Sha256::digest(raw))
}

fn record(value: &Value) -> Value {
    serde_json::from_slice(&unb64(value)).expect("record")
}

fn dearmored(armored: &str) -> Vec<u8> {
    let body: String = armored
        .lines()
        .skip_while(|l| !l.is_empty())
        .take_while(|l| !l.starts_with('=') && !l.starts_with("-----END"))
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(body)
        .expect("armor")
}

fn at(id: &Value, revision: &Value) -> String {
    format!("{}/revisions/{revision}", id.as_str().expect("bundle id"))
}

fn revokes(migration_kind: &Value) -> bool {
    matches!(
        migration_kind.as_str(),
        Some("password_change" | "recovery_reset")
    )
}

fn active_hash(state: &State, field: &str, hash: &str, recovery: bool) -> Value {
    let mut active = state.crypto[field]
        .as_array()
        .expect("entries")
        .iter()
        .filter(|e| e["state"] == "active");
    let entry = if recovery {
        active.nth(1)
    } else {
        active.next()
    };
    entry.map_or(Value::Null, |e| e[hash].clone())
}

fn settle_hashes(state: &mut State, field: &str, hash: &str, head: &Value) {
    let kind = state.migration["kind"].clone();
    let password = active_hash(state, field, hash, false);
    let listed = head.as_array().expect("hashes");
    let recovery = active_hash(state, field, hash, true);
    let other = |known: &Value| listed.iter().find(|h| *h != known).cloned();
    let (password, recovery) = match kind.as_str() {
        Some("recovery_enroll") => (password.clone(), other(&password)),
        _ if listed.len() > 1 => (
            other(&recovery).expect("password"),
            Some(recovery).filter(Value::is_string),
        ),
        _ => (listed[0].clone(), None),
    };
    state.crypto[field] = std::iter::once(password)
        .chain(recovery)
        .map(|h| json!({"state": "active", hash: h}))
        .collect();
}

fn keep_hashes(state: &mut State, field: &str, hash: &str, head: &Value) {
    let held = state.crypto[field].as_array().expect("entries").clone();
    let listed = head.as_array().expect("hashes");
    let kept = held.iter().filter(|e| listed.contains(&e[hash])).cloned();
    let added = listed
        .iter()
        .filter(|h| !held.iter().any(|e| e[hash] == **h))
        .map(|h| json!({"state": "active", "kind": "passkey", hash: h}));
    state.crypto[field] = kept.chain(added).collect();
}

impl MigrationServer {
    fn build(account_id: &str, state: State) -> Arc<Self> {
        Arc::new(Self {
            account_id: account_id.to_owned(),
            opaque: Server::start(),
            state: Mutex::new(state),
        })
    }

    pub(crate) fn without_head(account_id: &str, behaviour: Behaviour) -> Arc<Self> {
        let state = State {
            product_keys: json!({"product": "app", "head": null}),
            crypto: json!({
                "scope": {"authEpoch": 1}, "sessionEpoch": 1, "head": null, "pendingHead": null,
                "credentials": [{"state": "active", "recordHash": sha("credential")}],
                "slots": [{"state": "active", "wrapperHash": sha("slot")}],
                "features": {"productKeys": false}
            }),
            behaviour,
            ..State::default()
        };
        Self::build(account_id, state)
    }

    pub(crate) fn with_head(account_id: &str, account: &Value, behaviour: Behaviour) -> Arc<Self> {
        let scope = uuid::Uuid::parse_str(account_id).expect("account id");
        let listed = account["accountKeys"]["keys"].as_array().expect("keys");
        let mut events = Vec::new();
        let mut held = Vec::new();
        for key in listed {
            let public = dearmored(key["publicKeyArmored"].as_str().expect("public key"));
            let mut name = scope.as_bytes().to_vec();
            name.extend(hex::decode(key["keyFingerprint"].as_str().expect("fp")).expect("hex"));
            let id = uuid::Uuid::new_v5(&KEY_NAMESPACE, &name).to_string();
            let event = json!({
                "eventType": "introduced", "keyId": id, "keyEpoch": key["keyVersion"],
                "profileId": "mail-classic-v1", "publicKeyHash": sha(&public),
                "eventPayload": {"publicKeyBytes": b64(&public)},
            });
            events.push(b64(event.to_string()));
            held.push(json!({"keyId": id, "privateState": "available"}));
        }
        let mut state = State {
            product_keys: account["productKeys"].clone(),
            keys: account["accountKeys"].clone(),
            root: account["rootDescriptor"].clone(),
            behaviour,
            ..State::default()
        };
        for secret in [&account["rootDescriptor"], &account["authority"]] {
            state.secrets.insert(
                at(&secret["bundleId"], &secret["bundleRevision"]),
                secret.clone(),
            );
        }
        for bundle in account["productBundles"].as_array().expect("bundles") {
            state.bundles.insert(
                at(&bundle["bundleId"], &bundle["bundleRevision"]),
                bundle.clone(),
            );
        }
        state.crypto = json!({
            "scope": {
                "stateRevision": 1, "activeKeyEpoch": listed.len(), "activeGeneration": 0,
                "authEpoch": 1, "recoveryEpoch": 0, "amkEpoch": 0, "minimumWriteProfile": null,
                "historyEventCount": listed.len(), "keyHistoryRoot": sha("history"),
            },
            "sessionEpoch": 1,
            "head": state.product_keys["head"], "pendingHead": null,
            "credentials": [
                {"state": "active", "recordHash": sha("credential")},
                {"state": "retired", "recordHash": sha("older")},
            ],
            "slots": [{"state": "active", "wrapperHash": sha("slot")}],
            "keys": held,
            "history": {"events": events, "nextCursor": null},
            "features": {"productKeys": true},
        });
        Self::build(account_id, state)
    }

    pub(crate) fn drop_head(&self, before: Value) -> Value {
        let mut state = self.state.lock().unwrap();
        let head = std::mem::replace(&mut state.crypto["head"], before.clone());
        state.product_keys = json!({"product": "app", "head": before});
        state.root = Value::Null;
        state.secrets.clear();
        state.bundles.clear();
        head
    }

    pub(crate) fn behave(&self, change: impl FnOnce(&mut Behaviour)) {
        change(&mut self.state.lock().unwrap().behaviour);
    }

    pub(crate) fn features(&self, product_keys: bool) {
        self.state.lock().unwrap().crypto["features"] = json!({"productKeys": product_keys});
    }

    pub(crate) fn foreign_uploads(&self) -> usize {
        self.state.lock().unwrap().foreign_uploads
    }

    pub(crate) fn state_revision(&self) -> i64 {
        let state = self.state.lock().unwrap();
        state.crypto["scope"]["stateRevision"].as_i64().unwrap_or(0)
    }

    pub(crate) fn migration_state(&self) -> String {
        let state = self.state.lock().unwrap();
        state.migration["state"].as_str().unwrap_or("").to_owned()
    }

    pub(crate) fn head(&self) -> Value {
        record(&self.state.lock().unwrap().crypto["head"]["head"])
    }

    pub(crate) fn hold_head(&self, polls: usize) {
        self.state.lock().unwrap().behaviour.pending_polls = polls;
    }

    pub(crate) fn refuse(&self, step: (&'static str, &'static str, &'static str)) {
        self.state.lock().unwrap().behaviour.refuse = Some(step);
    }

    pub(crate) fn allow(&self) {
        self.state.lock().unwrap().behaviour.refuse = None;
    }

    pub(crate) fn staged_record(&self) -> Value {
        self.state.lock().unwrap().staged["opaqueRecord"].clone()
    }

    pub(crate) fn sign_in(&self, record: &Value, ke1: &Value) -> String {
        self.answer_login(record, ke1, false)
    }

    fn answer_login(&self, record: &Value, ke1: &Value, recovery: bool) -> String {
        self.opaque.ask(json!({
            "op": "login", "accountId": self.account_id, "message": ke1,
            "record": record, "recovery": recovery
        }))
    }

    pub(crate) fn recovery_epoch(&self) -> i64 {
        let state = self.state.lock().unwrap();
        state.crypto["scope"]["recoveryEpoch"]
            .as_i64()
            .expect("epoch")
    }

    fn recovery(&self, state: &State, path: &str, body: &Value) -> Option<String> {
        let ok = |value: &Value| Some(reply("200 OK", &value.to_string()));
        let grant = || {
            let keys = state.keys["keys"].as_array().expect("keys");
            json!({
                "scope": "recovery", "accountId": self.account_id,
                "encryptedPrivateKey": keys.last().expect("key")["encryptedPrivateKey"],
                "wrappedMasterKey": state.recovery["wrappedMasterKey"],
                "resetToken": "reset-1", "resetTokenExpiresInSeconds": 600,
            })
        };
        match path {
            "/v1/auth/recovery/v2/init" => {
                let ke2 = self.answer_login(&state.recovery["opaqueRecord"], &body["ke1"], true);
                ok(&json!({
                    "challengeId": "r1", "accountId": self.account_id, "ke2": ke2,
                    "challengeTtlSeconds": 60,
                }))
            }
            "/v1/auth/recovery/v2/complete" if state.behaviour.recovery_two_factor => {
                ok(&json!({"twoFactor": {
                    "pendingToken": "p1", "expiresInSeconds": 300, "methods": ["totp", "backupCode"],
                }}))
            }
            "/v1/auth/recovery/v2/complete" => ok(&grant()),
            "/v1/auth/2fa/totp/verify" | "/v1/auth/2fa/backup-code/verify"
                if body["pendingToken"] == "p1" =>
            {
                if body["code"] != GOOD_CODE {
                    return Some(error("401 Unauthorized", "invalid_credentials"));
                }
                ok(&grant())
            }
            _ => None,
        }
    }

    pub(crate) fn passkey_active(&self) -> bool {
        self.state.lock().unwrap().passkey["wrapper"].is_string()
    }

    fn start_passkey(state: &mut State, kind: &str, operation_id: &Value) -> Value {
        state.migration = json!({
            "migrationId": uuid::Uuid::new_v4().to_string(),
            "operationId": operation_id, "kind": kind, "state": "open",
            "sourceAuthEpoch": state.crypto["scope"]["authEpoch"],
            "sourceCredentialGeneration": 1,
            "sourceSessionEpoch": state.crypto["sessionEpoch"],
            "targetProfileId": "opaque-current", "targetConfigDigest": "", "targetServerKeyEpoch": 0,
        });
        json!({
            "migration": state.migration, "sourceRecordHash": "", "headRequired": true,
            "migrationGrant": "migration-grant", "migrationGrantTtlSeconds": 600,
        })
    }

    fn passkeys(&self, state: &mut State, seen: &Seen, path: &str, body: &Value) -> Option<String> {
        let ok = |value: &Value| Some(reply("200 OK", &value.to_string()));
        assert!(!seen.body.contains("\"prf\""), "{}", seen.body);
        match path {
            "/v1/auth/migrations/passkey-enrolment" => {
                let started = Self::start_passkey(state, "passkey_enroll", &body["operationId"]);
                let slot = uuid::Uuid::new_v4().to_string();
                state.passkey = json!({
                    "accountId": self.account_id, "credentialId": state.migration["migrationId"],
                    "slotId": slot, "rpId": "auth.thelemail.com", "prfInput": b64([9u8; 32]),
                    "purpose": "passkey-amk", "type": "thelemail-passkey-credential/v1",
                });
                return ok(&json!({
                    "started": started, "slotId": slot, "rpId": "auth.thelemail.com",
                    "prfInput": b64([9u8; 32]),
                    "publicKey": {"challenge": "AQ", "rp": {"id": "auth.thelemail.com", "name": "T"}},
                }));
            }
            "/v1/auth/migrations/passkey-removal" => {
                let mut started =
                    Self::start_passkey(state, "passkey_remove", &body["operationId"]);
                let hash = |field: &str, hash: &str| {
                    let listed = state.crypto[field].as_array().expect("entries");
                    let found = listed.iter().find(|e| e["kind"] == "passkey");
                    found.map_or(Value::Null, |e| e[hash].clone())
                };
                let id = match state.behaviour.wrong_passkey {
                    true => json!(uuid::Uuid::new_v4().to_string()),
                    false => body["passkeyId"].clone(),
                };
                started["removedPasskeys"] = json!([{
                    "passkeyId": id,
                    "credentialHash": hash("credentials", "recordHash"),
                    "wrapperHash": hash("slots", "wrapperHash"),
                }]);
                return ok(&started);
            }
            "/v1/auth/passkey/init" | "/v1/auth/step-up/passkey/init" => {
                return ok(&json!({
                    "challengeId": "p1", "challengeTtlSeconds": 60,
                    "publicKey": {"challenge": "AQ", "rpId": "auth.thelemail.com"},
                }));
            }
            "/v1/auth/passkey/complete" => {
                let keys = state.keys["keys"].as_array().expect("keys");
                let grant = json!({
                    "accessToken": "passkey-access", "tokenType": "DPoP", "expiresInSeconds": 900,
                    "accountId": self.account_id, "csrfToken": "passkey-csrf",
                    "encryptedPrivateKey": keys.last().expect("key")["encryptedPrivateKey"],
                    "descriptor": b64(&state.descriptor), "wrapper": state.passkey["wrapper"],
                    "masterKeyId": state.passkey["masterKeyId"],
                });
                let cookie = crate::session::refresh_cookie_name(&self.account_id);
                let answer = reply("200 OK", &grant.to_string());
                return Some(answer.replacen(
                    "\r\n",
                    &format!("\r\nSet-Cookie: {cookie}=rt-passkey; Path=/v1/auth\r\n"),
                    1,
                ));
            }
            "/v1/auth/logout" => return Some(no_content()),
            "/v1/auth/step-up/opaque/confirm" => {
                return ok(&json!({
                    "accessToken": "stepped", "expiresInSeconds": 900, "accountId": self.account_id,
                }));
            }
            _ => {}
        }
        let (_, step) = path.split_once("/passkey/")?;
        match step {
            "registration" => {
                let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(body["credential"]["id"].as_str().expect("id"))
                    .expect("id");
                state.passkey["webauthnCredentialId"] = json!(b64(raw));
                state.passkey["publicKeyHash"] = json!(sha("public key"));
                state.descriptor = state.passkey.to_string();
                ok(&json!({
                    "webauthnCredentialId": state.passkey["webauthnCredentialId"],
                    "publicKeyHash": state.passkey["publicKeyHash"],
                }))
            }
            "stage" => {
                assert!(body["staged"].get("descriptor").is_none());
                state.staged = body["staged"].clone();
                state.migration["state"] = json!("staged");
                ok(&state.migration)
            }
            "target/init" => ok(&json!({
                "publicKey": {"challenge": "AQ", "rpId": "auth.thelemail.com"},
            })),
            "target/complete" => ok(&json!({
                "migrationId": state.migration["migrationId"], "grant": "target-grant",
                "ttlSeconds": 120, "challenge": b64([7u8; 32]),
            })),
            "staged-state" => {
                assert_eq!(seen.header("X-Migration-Grant"), Some("target-grant"));
                let mut staged = state.staged.clone();
                if let Some(field) = state.behaviour.corrupt {
                    let mut raw = unb64(&staged[field]);
                    *raw.last_mut().expect("bytes") ^= 1;
                    staged[field] = json!(b64(raw));
                }
                ok(&json!({
                    "migration": state.migration, "descriptor": b64(&state.descriptor),
                    "staged": staged,
                }))
            }
            _ => None,
        }
    }

    fn me(&self) -> String {
        let me = json!({
            "accountId": self.account_id, "email": "nora@thelemail.test", "fullName": "Nora",
            "status": "active", "createdAt": "t", "keyFingerprint": "ab", "keyVersion": 1,
            "recoveryEnabled": self.state.lock().unwrap().recovery.is_object(),
        });
        reply("200 OK", &me.to_string())
    }

    fn account_state(state: &State) -> Value {
        let mut product = state.product_keys.clone();
        product.as_object_mut().expect("product").remove("head");
        let bundles: Vec<Value> = state
            .secrets
            .values()
            .chain(state.bundles.values())
            .map(|b| {
                json!({"bundleId": b["bundleId"], "revision": b["bundleRevision"], "bundle": b["bundle"]})
            })
            .collect();
        let mut keys = state.keys.clone();
        if state.behaviour.hidden_keys {
            for key in keys["keys"].as_array_mut().expect("keys") {
                key["encryptedPrivateKey"] = json!("");
            }
        }
        json!({
            "state": Self::crypto_state(state),
            "keys": keys,
            "aliasKeys": [],
            "sources": {
                "headEnvelope": {
                    "products": [product],
                    "authorityPublicKey": state.product_keys["authorityKey"]["publicKey"],
                },
                "publicHistory": {"external": state.crypto["history"]["events"], "internalPq": []},
                "bundles": bundles,
            },
        })
    }

    fn crypto_state(state: &State) -> Value {
        let mut crypto = state.crypto.clone();
        crypto["bundles"] = state
            .secrets
            .values()
            .map(|b| {
                json!({
                    "bundleId": b["bundleId"], "bundleRevision": b["bundleRevision"],
                    "bytesHash": sha(unb64(&b["bundle"])),
                })
            })
            .collect();
        crypto
    }

    pub(crate) fn answer(&self, seen: &Seen) -> Option<String> {
        let mut state = self.state.lock().unwrap();
        let path = seen.path.split('?').next().unwrap_or_default().to_owned();
        let body: Value = serde_json::from_str(&seen.body).unwrap_or(Value::Null);
        if let Some((suffix, status, code)) = state.behaviour.refuse
            && path.ends_with(suffix)
        {
            return Some(error(status, code));
        }
        self.passkeys(&mut state, seen, &path, &body)
            .or_else(|| self.recovery(&state, &path, &body))
            .or_else(|| self.migrations(&mut state, seen, &path, &body))
            .or_else(|| Self::records(&mut state, seen, &path, &body))
    }

    fn migrations(
        &self,
        state: &mut State,
        seen: &Seen,
        path: &str,
        body: &Value,
    ) -> Option<String> {
        let target = || {
            json!({
                "migrationId": state.migration["migrationId"], "grant": "target-grant",
                "ttlSeconds": 120, "challenge": b64([7u8; 32]),
            })
        };
        let ok = |value: &Value| Some(reply("200 OK", &value.to_string()));
        if path == "/v1/auth/2fa/totp/verify" && body["pendingToken"] == "target-pending" {
            if body["code"] != GOOD_CODE {
                return Some(error("401 Unauthorized", "invalid_credentials"));
            }
            return ok(&json!({
                "scope": "migration_target", "accountId": self.account_id, "targetProof": target(),
            }));
        }
        let step = path.strip_prefix("/v1/auth/migrations")?;
        match step {
            "" | "/from-login" | "/recovery-enrolment" | "/from-recovery" => {
                let kind = match step {
                    "" => "password_change",
                    "/from-login" => "opaque_reregister",
                    "/recovery-enrolment" => "recovery_enroll",
                    _ => "recovery_reset",
                };
                state.migration = json!({
                    "migrationId": uuid::Uuid::new_v4().to_string(),
                    "operationId": body["operationId"], "kind": kind, "state": "open",
                    "sourceAuthEpoch": state.crypto["scope"]["authEpoch"],
                    "sourceCredentialGeneration": 1,
                    "sourceSessionEpoch": state.crypto["sessionEpoch"],
                    "targetProfileId": "opaque-current",
                    "targetConfigDigest": b64(hex::decode(PINNED_CONFIG).unwrap()),
                    "targetServerKeyEpoch": 1,
                });
                let recovery = matches!(kind, "recovery_enroll" | "recovery_reset");
                if recovery {
                    state.migration["sourceRecoveryEpoch"] =
                        state.crypto["scope"]["recoveryEpoch"].clone();
                }
                if kind == "recovery_enroll" {
                    state.migration["kitId"] = body["kitId"].clone();
                }
                let enroll = kind == "recovery_enroll";
                let record = active_hash(state, "credentials", "recordHash", enroll);
                let wrapper = active_hash(state, "slots", "wrapperHash", enroll);
                let removed = |field: &str, hash: &str| match kind {
                    "recovery_reset" => active_hash(state, field, hash, true),
                    _ => Value::Null,
                };
                return ok(&json!({
                    "migration": state.migration,
                    "sourceRecordHash": record.as_str().unwrap_or_default(),
                    "sourceWrapperHash": wrapper,
                    "removedRecordHash": removed("credentials", "recordHash"),
                    "removedWrapperHash": removed("slots", "wrapperHash"),
                    "removedKitId": match kind {
                        "recovery_reset" => state.recovery["kitId"].clone(),
                        _ => Value::Null,
                    },
                    "headRequired": state.crypto["head"].is_object(),
                    "migrationGrant": "migration-grant", "migrationGrantTtlSeconds": 600,
                }));
            }
            "/target/init" => {
                let recovery = state.migration["kind"] == "recovery_enroll";
                let ke2 = self.answer_login(&state.staged["opaqueRecord"], &body["ke1"], recovery);
                return ok(&json!({"challengeId": "t1", "ke2": ke2, "challengeTtlSeconds": 120}));
            }
            "/target/complete" if state.behaviour.two_factor => {
                return ok(&json!({"twoFactor": {
                    "pendingToken": "target-pending", "expiresInSeconds": 300,
                    "methods": ["totp", "backupCode"],
                }}));
            }
            "/target/complete" => return ok(&json!({"targetProof": target()})),
            _ => {}
        }
        match step.rsplit('/').next()? {
            "registration" => {
                let response = self.opaque.ask(json!({
                    "op": "register", "accountId": self.account_id,
                    "message": body["registrationRequest"],
                    "recovery": state.migration["kind"] == "recovery_enroll",
                }));
                return ok(&json!({"registrationResponse": response}));
            }
            "account-state" => {
                assert_eq!(seen.header("X-Migration-Grant"), Some("migration-grant"));
                return ok(&Self::account_state(state));
            }
            "stage" => {
                state.staged = body["staged"].clone();
                state.migration["state"] = json!("staged");
            }
            "staged-state" => {
                assert_eq!(seen.header("X-Migration-Grant"), Some("target-grant"));
                let mut staged = state.staged.clone();
                if let Some(field) = state.behaviour.corrupt {
                    let mut raw = unb64(&staged[field]);
                    *raw.last_mut().expect("bytes") ^= 1;
                    staged[field] = json!(b64(raw));
                }
                return ok(&json!({"migration": state.migration, "staged": staged}));
            }
            "prove" => state.migration["state"] = json!("proven"),
            "activate" => {
                Self::activate(state);
                if state.behaviour.lost_activations > 0 {
                    state.behaviour.lost_activations -= 1;
                    return Some(error("502 Bad Gateway", "bad_gateway"));
                }
            }
            "cancel" if state.migration["state"] != "active" => {
                state.migration["state"] = json!("abandoned");
                state.migration["closeReason"] = json!("cancelled");
            }
            _ => {}
        }
        ok(&state.migration)
    }

    fn activate(state: &mut State) {
        if state.migration["state"] == "active" {
            return;
        }
        let ready = match state.migration["kind"].as_str() {
            Some("passkey_remove") => "staged",
            _ => "proven",
        };
        assert_eq!(state.migration["state"], ready);
        state.migration["state"] = json!("active");
        let staged = state.staged.clone();
        if staged["head"].is_string() {
            Self::switch_head(state, &staged["head"], &staged["headMac"], &staged);
        }
        match state.migration["kind"].as_str() {
            Some("recovery_enroll") => {
                state.recovery = staged.clone();
                state.recovery["kitId"] = state.migration["kitId"].clone();
            }
            Some("recovery_reset") => state.recovery = Value::Null,
            Some("passkey_enroll") => {
                state.passkey["wrapper"] = staged["wrapper"].clone();
                state.passkey["masterKeyId"] = staged["masterKeyId"].clone();
            }
            Some("passkey_remove") => state.passkey = Value::Null,
            _ => {}
        }
        let epoch = state.crypto["scope"]["authEpoch"].as_i64().expect("epoch");
        if !staged["head"].is_string() {
            state.crypto["scope"]["authEpoch"] = json!(epoch + 1);
            if revokes(&state.migration["kind"]) {
                state.crypto["sessionEpoch"] = json!(2);
            }
        }
    }

    fn switch_head(state: &mut State, raw: &Value, mac: &Value, sent: &Value) {
        let head = record(raw);
        let previous = state.crypto["scope"]["stateRevision"].as_i64();
        assert_eq!(head["stateRevision"].as_i64(), previous.map(|r| r + 1));
        for (field, from) in [
            ("stateRevision", "stateRevision"),
            ("authEpoch", "authEpoch"),
            ("recoveryEpoch", "recoveryEpoch"),
            ("activeKeyEpoch", "keyEpoch"),
        ] {
            state.crypto["scope"][field] = head[from].clone();
        }
        state.crypto["sessionEpoch"] = head["observedSessionEpoch"].clone();
        let hashes = &head["credentialDescriptorHashes"];
        let slots = &head["slotDescriptorHashes"];
        let settle = match state.migration["kind"].as_str() {
            Some("passkey_enroll" | "passkey_remove") => keep_hashes,
            _ => settle_hashes,
        };
        settle(state, "credentials", "recordHash", hashes);
        settle(state, "slots", "wrapperHash", slots);
        let active = json!({
            "version": 2, "stateRevision": head["stateRevision"], "head": raw, "mac": mac,
            "previousHeadHash": head["previousHeadHash"],
            "authoritySignature": sent["authoritySignature"],
            "legacySignature": sent["legacySignature"], "transitionSignature": null,
        });
        if sent["authorityPublicKey"].is_string() {
            state.product_keys["authorityKey"] = json!({"publicKey": sent["authorityPublicKey"]});
        }
        state.crypto["head"] = active.clone();
        state.product_keys["head"] = active;
        if let Some(manifest) = state.uploads.remove("identity") {
            state.product_keys["identityManifest"] = manifest;
        }
        if let Some(delegation) = sent["delegations"].as_array().and_then(|d| d.first()) {
            state.product_keys["delegation"] = delegation.clone();
        }
        let root = head["productDescriptors"][0]["rootBundleId"].clone();
        let revision = head["productDescriptors"][0]["rootBundleRevision"].clone();
        state.root = state.secrets[&at(&root, &revision)].clone();
    }

    fn records(state: &mut State, seen: &Seen, path: &str, body: &Value) -> Option<String> {
        let ok = |value: &Value| Some(reply("200 OK", &value.to_string()));
        if seen.method == "PUT" {
            let parts: Vec<&str> = path.split('/').collect();
            if let Some(key) = path.strip_prefix("/v1/me/crypto-state/bundles/") {
                state.secrets.insert(
                    key.to_owned(),
                    json!({"bundleId": parts[5], "bundleRevision": parts[7].parse::<i64>().unwrap(), "kind": body["kind"], "bundle": body["bundle"]}),
                );
            } else if let Some(key) = path.strip_prefix(&format!("{PRODUCT_KEYS}/bundles/")) {
                state.bundles.insert(
                    key.to_owned(),
                    json!({"product": "app", "bundleId": parts[6], "bundleRevision": parts[8].parse::<i64>().unwrap(), "bundle": body["bundle"]}),
                );
            } else if !path.starts_with(PRODUCT_KEYS) {
                state.foreign_uploads += 1;
            } else if path.contains("/manifests/identity/") {
                state.uploads.insert("identity".to_owned(), body.clone());
            } else {
                state.product_keys["dataManifest"] = json!([body]);
            }
            return Some(no_content());
        }
        if let Some(key) = path.strip_prefix("/v1/me/crypto-state/bundles/") {
            return ok(state.secrets.get(key)?);
        }
        if let Some(key) = path.strip_prefix(&format!("{PRODUCT_KEYS}/bundles/")) {
            return ok(state.bundles.get(key)?);
        }
        match path {
            "/v1/me/crypto-state" if seen.path.contains("internal-pq") => Some(error(
                "422 Unprocessable Entity",
                "key_rotation_unavailable",
            )),
            "/v1/me/crypto-state" => {
                let mut crypto = Self::crypto_state(state);
                if state.behaviour.pending_polls > 0 {
                    state.behaviour.pending_polls -= 1;
                    crypto["pendingHead"] = json!({"delayed": false});
                }
                ok(&crypto)
            }
            "/v1/me/crypto-state/heads" => {
                if let Some(theirs) = state.behaviour.rival.take() {
                    state.crypto["head"] = theirs.clone();
                    state.product_keys["head"] = theirs;
                    return Some(error("409 Conflict", "crypto_state_stale"));
                }
                Self::switch_head(state, &body["head"], &body["mac"], body);
                if std::mem::take(&mut state.behaviour.lost_head) {
                    return Some(error("502 Bad Gateway", "bad_gateway"));
                }
                if state.behaviour.pending_polls > 0 {
                    return Some(error("409 Conflict", "crypto_head_pending"));
                }
                ok(&state.crypto["head"])
            }
            PRODUCT_KEYS => ok(&state.product_keys),
            "/v1/me/product-keys/app/root-descriptor" => ok(&state.root),
            "/v1/me/keys" if state.keys.is_object() => ok(&state.keys),
            "/v1/me/alias-keys" => ok(&json!({"keys": []})),
            _ => None,
        }
    }
}

pub(crate) fn adopt_store(core: &Core, account_id: &str) {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    core.mirror()
        .adopt_connection(account_id, conn)
        .expect("adopt");
}

pub(crate) struct Opened {
    pub(crate) core: Arc<Core>,
    pub(crate) stub: Stub,
    pub(crate) server: Arc<MigrationServer>,
    pub(crate) account_id: String,
}

pub(crate) async fn opened(behaviour: Behaviour) -> Opened {
    let account_id = uuid::Uuid::new_v4().to_string();
    let account: Value = thelemail_trust::call(
        Family::Testkit,
        &json!({"op": "productKeysAccount", "accountId": account_id, "email": "nora@thelemail.test"}),
    )
    .expect("testkit");
    let half = [0x55u8; 32];
    let persisted: Value = thelemail_trust::call(
        Family::Session,
        &json!({"op": "persist", "accountId": account_id, "serverHalf": b64(half)}),
    )
    .expect("persist");
    let server = MigrationServer::with_head(&account_id, &account, behaviour);
    let answering = server.clone();
    let stub = Stub::start(move |seen, _| {
        if seen.path == "/v1/me" {
            return answering.me();
        }
        answering
            .answer(seen)
            .unwrap_or_else(|| error("404 Not Found", "not_found"))
    })
    .await;
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    let current = &account["accountKeys"]["keys"][1]["encryptedPrivateKey"];
    assert!(core.keystore().restore(
        &account_id,
        "nora@thelemail.test".to_owned(),
        &thelemail_keystore::SavedKeys {
            encrypted_private_key: current.as_str().unwrap().to_owned(),
            key_version: 2,
            key_anchored: false,
            history_keys: Vec::new(),
            internal_pq: None,
        },
        &serde_json::from_value(persisted["wrapped"].clone()).unwrap(),
        persisted["wrapVersion"].as_i64().unwrap(),
        &half,
    ));
    adopt_store(&core, &account_id);
    core.auth()
        .adopt(&account_id, "access", Duration::from_secs(900), None);
    Opened {
        core,
        stub,
        server,
        account_id,
    }
}
