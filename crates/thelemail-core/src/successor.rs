use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use thelemail_keystore::{
    CredentialError, HeadInputs, LoadAccountKeysArgs, LoadAccountKeysResponse,
};

use crate::Core;
use crate::api::aliases::AliasKeyGrant;
use crate::api::credential_migrations::AccountState;
use crate::api::wire::segment;
use crate::api::{ApiError, Call, ErrorCode, aliases, keys};
use crate::productkeys::{self, PRODUCT};

const POLL: Duration = Duration::from_secs(1);
const DELAYED_POLL: Duration = Duration::from_secs(5);
const MAX_FAILURES: u32 = 12;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeadError {
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error(transparent)]
    Keystore(#[from] CredentialError),
    #[error("account head is malformed: {0}")]
    Malformed(&'static str),
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

pub(crate) fn lost_response(err: &ApiError) -> bool {
    matches!(
        err,
        ApiError::Network | ApiError::Server { .. } | ApiError::Decode(_)
    )
}

fn decoded(record: Option<&Value>, what: &'static str) -> Result<Value, HeadError> {
    record
        .and_then(Value::as_str)
        .and_then(|raw| b64().decode(raw).ok())
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .ok_or(HeadError::Malformed(what))
}

fn list<'a>(value: &'a Value, field: &str) -> impl Iterator<Item = &'a Value> {
    value
        .get(field)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn text<'a>(value: &'a Value, field: &'static str) -> Result<&'a str, HeadError> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or(HeadError::Malformed(field))
}

fn number(value: &Value, field: &'static str) -> Result<i64, HeadError> {
    value
        .get(field)
        .and_then(Value::as_i64)
        .ok_or(HeadError::Malformed(field))
}

fn has_head(state: &Value) -> bool {
    state.pointer("/head/version").and_then(Value::as_i64) == Some(2)
}

fn enabled(state: &Value) -> bool {
    state
        .pointer("/features/productKeys")
        .and_then(Value::as_bool)
        == Some(true)
}

struct Loaded {
    state: Value,
    product_keys: Value,
    successor: Value,
}

fn successor_state(
    state: &Value,
    events: Vec<Value>,
    pq: Option<(&Value, Vec<Value>)>,
    grants: &[AliasKeyGrant],
) -> Result<Value, HeadError> {
    let mut alias_keys = Vec::with_capacity(grants.len());
    for g in grants {
        let wrapped = b64()
            .decode(&g.wrapped_private_key)
            .ok()
            .and_then(|raw| String::from_utf8(raw).ok())
            .ok_or(HeadError::Malformed("alias key"))?;
        alias_keys.push(json!({
            "aliasId": g.alias_account_id,
            "keyVersion": g.key_version,
            "fingerprintHex": g.alias_key_fingerprint,
            "wrappedPrivateKeyArmored": wrapped,
        }));
    }
    let active = |field: &str, hash: &str| -> Vec<Value> {
        list(state, field)
            .filter(|c| c.get("state").and_then(Value::as_str) == Some("active"))
            .filter_map(|c| c.get(hash).filter(|h| h.is_string()).cloned())
            .collect()
    };
    let availability: Vec<Value> = list(state, "keys")
        .chain(pq.iter().flat_map(|(state, _)| list(state, "keys")))
        .map(|k| json!({"keyId": k["keyId"], "state": k["privateState"]}))
        .collect();
    Ok(json!({
        "scope": state["scope"],
        "sessionEpoch": state["sessionEpoch"],
        "credentialHashes": active("credentials", "recordHash"),
        "slotHashes": active("slots", "wrapperHash"),
        "availability": availability,
        "historyEvents": events,
        "pqHistoryEvents": pq.map(|(_, events)| events).unwrap_or_default(),
        "aliasKeys": alias_keys,
        "aliasKeyVersions": grants.iter().map(|g| g.key_version).collect::<Vec<_>>(),
        "secretBundles": [],
    }))
}

fn committed<'a>(state: &'a Value, head: &Value) -> Result<Vec<(&'a str, i64)>, HeadError> {
    let hashes: HashSet<&str> = list(head, "bundleDescriptorHashes")
        .filter_map(Value::as_str)
        .collect();
    let mut out = Vec::new();
    for bundle in list(state, "bundles") {
        if hashes.contains(text(bundle, "bytesHash")?) {
            out.push((text(bundle, "bundleId")?, number(bundle, "bundleRevision")?));
        }
    }
    Ok(out)
}

struct Heads<'a> {
    core: &'a Arc<Core>,
    account_id: &'a str,
}

impl Heads<'_> {
    async fn get(&self, path: String) -> Result<Value, ApiError> {
        self.core.api().json(self.account_id, Call::get(path)).await
    }

    async fn put(&self, path: String, body: &Value) -> Result<(), ApiError> {
        let call = Call::put(path).json(body).without_reauth();
        self.core.api().empty(self.account_id, call).await
    }

    async fn crypto_state(&self) -> Result<Value, ApiError> {
        self.get("/v1/me/crypto-state?limit=128&keyScope=external".to_owned())
            .await
    }

    async fn settled(&self) -> Result<Value, ApiError> {
        let mut failures = 0;
        loop {
            let mut wait = DELAYED_POLL;
            match self.crypto_state().await {
                Ok(state) => {
                    let Some(pending) = state.get("pendingHead").filter(|p| p.is_object()) else {
                        return Ok(state);
                    };
                    failures = 0;
                    if pending.get("delayed").and_then(Value::as_bool) != Some(true) {
                        wait = POLL;
                    }
                }
                Err(err) => {
                    failures += 1;
                    let again = lost_response(&err) || matches!(err, ApiError::RateLimited { .. });
                    if !again || failures >= MAX_FAILURES {
                        return Err(err);
                    }
                }
            }
            tokio::time::sleep(wait).await;
        }
    }

    async fn history(&self, first: &Value, scope: &str) -> Result<Vec<Value>, ApiError> {
        let mut events: Vec<Value> = first
            .get("history")
            .map(|h| list(h, "events").cloned().collect())
            .unwrap_or_default();
        let mut cursor = first
            .pointer("/history/nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        while let Some(at) = cursor {
            let page =
                keys::history_page(self.core.api(), self.account_id, scope, Some(&at)).await?;
            events.extend(page.events.into_iter().map(Value::String));
            cursor = page.next_cursor;
        }
        Ok(events)
    }

    async fn post_quantum(&self) -> Result<Option<(Value, Vec<Value>)>, ApiError> {
        let state = match self
            .get("/v1/me/crypto-state?limit=128&keyScope=internal-pq".to_owned())
            .await
        {
            Ok(state) => state,
            Err(err) if err.code() == Some(&ErrorCode::KeyRotationUnavailable) => return Ok(None),
            Err(err) => return Err(err),
        };
        let events = self.history(&state, "internal-pq").await?;
        Ok(Some((state, events)))
    }

    async fn load(&self, state: Value) -> Result<Loaded, HeadError> {
        let events = self.history(&state, "external").await?;
        let pq = self.post_quantum().await?;
        let product_keys = self.get(format!("/v1/me/product-keys/{PRODUCT}")).await?;
        let grants = aliases::list_keys(self.core.api(), self.account_id).await?;
        let pq = pq.as_ref().map(|(state, events)| (state, events.clone()));
        let successor = successor_state(&state, events, pq, &grants)?;
        Ok(Loaded {
            state,
            product_keys,
            successor,
        })
    }

    async fn secret_bundles(&self, state: &Value, head: &Value) -> Result<Vec<Value>, HeadError> {
        let mut out = Vec::new();
        for (id, revision) in committed(state, head)? {
            out.push(
                self.get(format!(
                    "/v1/me/crypto-state/bundles/{}/revisions/{revision}",
                    segment(id)
                ))
                .await?,
            );
        }
        Ok(out)
    }

    async fn inputs(&self, loaded: Loaded) -> Result<HeadInputs, HeadError> {
        let Loaded {
            state,
            product_keys,
            mut successor,
        } = loaded;
        let head = decoded(state.pointer("/head/head"), "head")?;
        successor["secretBundles"] = Value::Array(self.secret_bundles(&state, &head).await?);
        let refs = productkeys::bundle_refs(&product_keys)
            .map_err(|_| HeadError::Malformed("identity manifest"))?;
        let mut product_bundles = Vec::with_capacity(refs.len());
        for r in refs {
            let path = format!(
                "/v1/me/product-keys/{PRODUCT}/bundles/{}/revisions/{}",
                segment(&r.bundle_id),
                r.revision
            );
            product_bundles.push(self.get(path).await?);
        }
        let head_mark = productkeys::accepted(self.core.mirror(), self.account_id)
            .map_err(|_| HeadError::Malformed("stored head mark"))?;
        Ok(HeadInputs {
            product_keys,
            product_bundles,
            successor,
            head_mark,
        })
    }

    async fn put_manifest(&self, manifest: &Value) -> Result<(), HeadError> {
        let path = format!(
            "/v1/me/product-keys/{}/manifests/{}/revisions/{}/pages/{}",
            segment(text(manifest, "product")?),
            segment(text(manifest, "kind")?),
            number(manifest, "revision")?,
            number(manifest, "page")?
        );
        let body = json!({"record": manifest["record"], "signature": manifest["signature"]});
        Ok(self.put(path, &body).await?)
    }

    async fn publish(&self, out: &Value) -> Result<(), HeadError> {
        for b in list(out, "secretBundles") {
            let path = format!(
                "/v1/me/crypto-state/bundles/{}/revisions/{}",
                segment(text(b, "bundleId")?),
                number(b, "revision")?
            );
            self.put(path, &json!({"kind": b["kind"], "bundle": b["bundle"]}))
                .await?;
        }
        for b in list(out, "productBundles") {
            let path = format!(
                "/v1/me/product-keys/{}/bundles/{}/revisions/{}",
                segment(text(b, "product")?),
                segment(text(b, "bundleId")?),
                number(b, "revision")?
            );
            self.put(path, &json!({"bundle": b["bundle"]})).await?;
        }
        for m in list(out, "identityManifests") {
            self.put_manifest(m).await?;
        }
        let body = json!({
            "head": out["head"],
            "mac": out["mac"],
            "authoritySignature": out["authoritySignature"],
            "legacySignature": out["legacySignature"],
            "transitionSignature": null,
            "authorityPublicKey": out["authorityPublicKey"],
            "delegations": out["delegations"],
        });
        let call = Call::post("/v1/me/crypto-state/heads")
            .json(&body)
            .without_reauth();
        match self.core.api().empty(self.account_id, call).await {
            Ok(()) => {}
            Err(err)
                if lost_response(&err) || err.code() == Some(&ErrorCode::CryptoHeadPending) =>
            {
                let state = self.settled().await?;
                if state.pointer("/head/head") != Some(&out["head"]) {
                    return Err(err.into());
                }
            }
            Err(err) => return Err(err.into()),
        }
        remember(self.core, self.account_id, out.get("headMark"));
        for m in list(out, "dataManifests") {
            self.put_manifest(m).await?;
        }
        Ok(())
    }

    async fn candidate(&self) -> Result<Option<Value>, HeadError> {
        let base = format!("/v1/me/product-keys/{PRODUCT}");
        let found = match self.get(format!("{base}/candidate")).await {
            Ok(found) => found,
            Err(ApiError::NotFound(_)) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let record = text(&found, "record")?;
        let refs =
            productkeys::refs_in(record).map_err(|_| HeadError::Malformed("key candidate"))?;
        let mut bundles = Vec::with_capacity(refs.len());
        for r in refs {
            let path = format!(
                "{base}/bundles/{}/revisions/{}",
                segment(&r.bundle_id),
                r.revision
            );
            bundles.push(self.get(path).await?);
        }
        Ok(Some(json!({
            "record": record,
            "rootBundle": found["rootBundle"],
            "bundles": bundles,
        })))
    }

    async fn load_keys(&self) -> Result<(), HeadError> {
        let listed = serde_json::from_value(self.get("/v1/me/keys".to_owned()).await?)
            .map_err(|_| HeadError::Malformed("account keys"))?;
        let args = LoadAccountKeysArgs::from_list(self.account_id, listed);
        match self.core.keystore().load_account_keys(args) {
            LoadAccountKeysResponse::Err { code, .. } => {
                Err(CredentialError::Refused(format!("account keys: {code}")).into())
            }
            _ => Ok(()),
        }
    }

    async fn create(&self, state: &Value) -> Result<(), HeadError> {
        self.load_keys().await?;
        let events = self.history(state, "external").await?;
        let pq = self.post_quantum().await?;
        let grants = aliases::list_keys(self.core.api(), self.account_id).await?;
        let pq = pq.as_ref().map(|(state, events)| (state, events.clone()));
        let mut inputs = successor_state(state, events, pq, &grants)?;
        inputs["previousHeadHash"] = state.pointer("/head/headHash").cloned().unwrap_or_default();
        inputs["candidate"] = self.candidate().await?.unwrap_or_default();
        let mark = productkeys::accepted(self.core.mirror(), self.account_id)
            .map_err(|_| HeadError::Malformed("stored head mark"))?;
        let clock = self.core.net().clock_offset_ms();
        let out = self
            .core
            .keystore()
            .build_bootstrap(self.account_id, inputs, mark, clock)
            .await?;
        self.publish(&out).await
    }

    async fn ensure_head(&self) -> Result<bool, HeadError> {
        let state = self.settled().await?;
        if has_head(&state) {
            return Ok(true);
        }
        if !enabled(&state) || crate::policy::allow_key_change(self.core).await.is_err() {
            return Ok(false);
        }
        match self.create(&state).await {
            Ok(()) => Ok(true),
            Err(HeadError::Keystore(CredentialError::Refused(reason))) => {
                tracing::warn!("successor: first head refused: {reason}");
                Ok(false)
            }
            Err(HeadError::Api(err @ (ApiError::Conflict(_) | ApiError::Forbidden(_)))) => {
                if has_head(&self.settled().await?) {
                    return Ok(true);
                }
                match err {
                    ApiError::Forbidden(_) => Ok(false),
                    err => Err(err.into()),
                }
            }
            Err(err) => Err(err),
        }
    }

    async fn ensure_current(&self) -> Result<bool, HeadError> {
        let state = self.settled().await?;
        if !enabled(&state) || !has_head(&state) {
            return Ok(false);
        }
        let loaded = self.load(state).await?;
        let keystore = self.core.keystore();
        if !keystore.head_drift(self.account_id, &loaded.product_keys, &loaded.successor)? {
            return Ok(false);
        }
        let inputs = self.inputs(loaded).await?;
        let out = keystore.build_successor(self.account_id, inputs).await?;
        if out.get("unchanged").and_then(Value::as_bool) == Some(true) {
            return Ok(false);
        }
        self.publish(&out).await?;
        Ok(true)
    }
}

pub(crate) fn remember(core: &Core, account_id: &str, mark: Option<&Value>) {
    let Some(mark) = mark.filter(|m| m.is_object()) else {
        return;
    };
    if let Err(err) = productkeys::keep_mark(core.mirror(), account_id, mark) {
        tracing::warn!("successor: head mark for {account_id} not kept: {err}");
    }
}

pub(crate) async fn ensure_current(core: &Arc<Core>, account_id: &str) -> Result<bool, HeadError> {
    Heads { core, account_id }.ensure_current().await
}

pub(crate) async fn ensure_head(core: &Arc<Core>, account_id: &str) -> Result<bool, HeadError> {
    Heads { core, account_id }.ensure_head().await
}

pub(crate) async fn inputs(core: &Arc<Core>, account_id: &str) -> Result<HeadInputs, HeadError> {
    let heads = Heads { core, account_id };
    let state = heads.settled().await?;
    if !has_head(&state) {
        return Err(HeadError::Malformed("no published head"));
    }
    let loaded = heads.load(state).await?;
    heads.inputs(loaded).await
}

pub(crate) async fn committed_bundles(
    core: &Arc<Core>,
    account_id: &str,
    head: &str,
) -> Result<Vec<Value>, HeadError> {
    let heads = Heads { core, account_id };
    let state = heads.crypto_state().await?;
    let head = decoded(Some(&Value::String(head.to_owned())), "staged head")?;
    heads.secret_bundles(&state, &head).await
}

fn stored(sources: &Value, id: &str, revision: i64) -> Result<Value, HeadError> {
    let bundle = list(sources, "bundles")
        .find(|b| b["bundleId"].as_str() == Some(id) && b["revision"].as_i64() == Some(revision))
        .ok_or(HeadError::Malformed("bundles"))?;
    Ok(json!({"bundleId": id, "bundleRevision": revision, "bundle": bundle["bundle"]}))
}

pub(crate) fn reset_bundles(account: &AccountState, head: &str) -> Result<Vec<Value>, HeadError> {
    let sources = account
        .sources
        .as_ref()
        .ok_or(HeadError::Malformed("sources"))?;
    let head = decoded(Some(&Value::String(head.to_owned())), "staged head")?;
    committed(&account.state, &head)?
        .into_iter()
        .map(|(id, revision)| stored(sources, id, revision))
        .collect()
}

pub(crate) fn reset_inputs(
    core: &Core,
    account_id: &str,
    account: &AccountState,
) -> Result<Option<HeadInputs>, HeadError> {
    let state = &account.state;
    let pending = state.get("pendingHead").is_some_and(Value::is_object);
    let Some(sources) = account
        .sources
        .as_ref()
        .filter(|_| has_head(state) && !pending)
    else {
        return Ok(None);
    };
    let envelope = &sources["headEnvelope"];
    let mut product_keys = list(envelope, "products")
        .find(|p| p["product"].as_str() == Some(PRODUCT))
        .cloned()
        .ok_or(HeadError::Malformed("products"))?;
    product_keys["head"] = state["head"].clone();
    product_keys["authorityKey"] = json!({"publicKey": envelope["authorityPublicKey"]});
    let history = &sources["publicHistory"];
    let events = |field: &str| list(history, field).cloned().collect::<Vec<_>>();
    let pq = account
        .pq_state
        .as_ref()
        .map(|state| (state, events("internalPq")));
    let mut successor = successor_state(state, events("external"), pq, &account.alias_keys)?;
    let head = text(&state["head"], "head")?;
    successor["secretBundles"] = Value::Array(reset_bundles(account, head)?);
    let product_bundles = productkeys::bundle_refs(&product_keys)
        .map_err(|_| HeadError::Malformed("identity manifest"))?
        .iter()
        .map(|r| stored(sources, &r.bundle_id, r.revision))
        .collect::<Result<_, _>>()?;
    let head_mark = productkeys::accepted(core.mirror(), account_id).unwrap_or_default();
    Ok(Some(HeadInputs {
        product_keys,
        product_bundles,
        successor,
        head_mark,
    }))
}
