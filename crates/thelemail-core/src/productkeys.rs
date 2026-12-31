use std::sync::Arc;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::Value;
use thelemail_keystore::{
    AccountKeyList, GetPublicKeyResponse, Keystore, LoadAccountKeysArgs, LoadAccountKeysResponse,
    ProductKeysRead,
};
use thelemail_store::head_mark;

use crate::api::{Api, Call};
use crate::directory::codes::DirectoryCode;
use crate::directory::tlog::{Access, Log, LoggedHead};
use crate::keystore::clear_account;
use crate::mirror::Mirror;
use crate::{Core, CoreEvent};

pub(crate) const PRODUCT: &str = "app";

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    NoHead,
    Verified,
    Unreachable(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Refused {
    pub reason: String,
    pub enforce: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Blocked {
    #[error("account head refused")]
    Refused,
    #[error("account head not checked")]
    Held,
    #[error("key changes are paused")]
    Paused,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BundleRef {
    pub(crate) bundle_id: String,
    pub(crate) revision: i64,
}

#[derive(Deserialize)]
struct IdentityManifest {
    bundles: Vec<BundleRef>,
}

enum Fetched {
    Body(Value),
    Refused(u16),
    Unreachable(String),
}

async fn get(api: Api<'_>, account_id: &str, path: &str) -> Fetched {
    match api
        .json::<Value>(account_id, Call::get(format!("/{path}")))
        .await
    {
        Ok(v) => Fetched::Body(v),
        Err(err) if err.is_edge_block() => {
            Fetched::Unreachable(format!("{path} blocked at the edge"))
        }
        Err(err) => match err.status() {
            Some(status @ (401 | 408 | 429 | 500..=599)) => {
                Fetched::Unreachable(format!("{path} returned {status}"))
            }
            Some(status) => Fetched::Refused(status),
            None => Fetched::Unreachable(err.to_string()),
        },
    }
}

pub(crate) fn bundle_refs(product_keys: &Value) -> Result<Vec<BundleRef>, String> {
    let record = product_keys
        .pointer("/identityManifest/record")
        .and_then(Value::as_str)
        .ok_or("account head v2 without an identity manifest")?;
    refs_in(record)
}

pub(crate) fn refs_in(record: &str) -> Result<Vec<BundleRef>, String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(record)
        .map_err(|_| "identity manifest is not base64")?;
    let manifest: IdentityManifest =
        serde_json::from_slice(&raw).map_err(|_| "identity manifest is malformed")?;
    Ok(manifest.bundles)
}

pub(crate) fn accepted(mirror: &Mirror, account_id: &str) -> Result<Option<Value>, String> {
    let raw = mirror.with_conn(account_id, |conn| {
        head_mark::mark(conn, account_id).map_err(|e| e.to_string())
    })?;
    Ok(raw.and_then(|raw| serde_json::from_str(&raw).ok()))
}

fn keep(mirror: &Mirror, account_id: &str, read: &ProductKeysRead) -> Result<(), String> {
    let mark = read.head_mark.as_ref().ok_or("no head mark returned")?;
    keep_mark(mirror, account_id, mark)
}

pub(crate) fn keep_mark(mirror: &Mirror, account_id: &str, mark: &Value) -> Result<(), String> {
    let revision = mark
        .get("stateRevision")
        .and_then(Value::as_i64)
        .ok_or("head mark without a revision")?;
    mirror.with_conn(account_id, |conn| {
        head_mark::advance(conn, account_id, revision, &mark.to_string()).map_err(|e| e.to_string())
    })
}

pub async fn verify(at: Access<'_>, ks: &Keystore, log: &Log) -> Result<Outcome, Refused> {
    match check(at, ks, log).await {
        Err(Refused { reason, .. }) => {
            tracing::info!(
                "productkeys: {} refused, reading again: {reason}",
                at.account_id
            );
            check(at, ks, log).await
        }
        outcome => outcome,
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

async fn check_logged(
    at: Access<'_>,
    log: &Log,
    product_keys: &Value,
) -> Result<Option<String>, Refused> {
    if log.policy().is_none() {
        return Ok(None);
    }
    let state = match get(
        at.api(),
        at.account_id,
        "v1/me/crypto-state?limit=1&keyScope=external",
    )
    .await
    {
        Fetched::Body(v) => v,
        Fetched::Refused(status) => {
            return Ok(Some(format!("crypto state returned {status}")));
        }
        Fetched::Unreachable(err) => return Ok(Some(err)),
    };
    let signed = product_keys
        .pointer("/head/version")
        .and_then(Value::as_i64)
        == Some(2);
    let input = LoggedHead {
        head: text(product_keys.pointer("/head/head")).filter(|_| signed),
        record: text(state.pointer("/publicationEvidence/record")),
        signature: text(state.pointer("/publicationEvidence/signature")),
        proof: text(state.pointer("/publicationEvidence/inclusionProof")),
        label_proof: text(state.get("logLabelProof")),
    };
    let Err(code) = log.check_head(at, input).await else {
        return Ok(None);
    };
    let replacing = state.get("pendingHead").is_some_and(Value::is_object);
    if code.log_unreachable()
        || code == DirectoryCode::TlogProofMissing
        || (code == DirectoryCode::TlogNotCurrent && replacing)
    {
        return Ok(Some(code.as_str().to_owned()));
    }
    Err(Refused {
        reason: code.as_str().to_owned(),
        enforce: true,
    })
}

async fn check(at: Access<'_>, ks: &Keystore, log: &Log) -> Result<Outcome, Refused> {
    let (api, mirror, account_id) = (at.api(), at.mirror, at.account_id);
    let mark = match accepted(mirror, account_id) {
        Ok(mark) => mark,
        Err(err) => return Ok(Outcome::Unreachable(format!("head mark not read: {err}"))),
    };
    let product_keys = match get(api, account_id, &format!("v1/me/product-keys/{PRODUCT}")).await {
        Fetched::Body(v) => v,
        Fetched::Refused(status) => {
            return Ok(Outcome::Unreachable(format!(
                "product keys returned {status}"
            )));
        }
        Fetched::Unreachable(err) => return Ok(Outcome::Unreachable(err)),
    };
    let unconfirmed = check_logged(at, log, &product_keys).await?;
    if product_keys
        .pointer("/head/version")
        .and_then(Value::as_i64)
        != Some(2)
    {
        return match mark {
            None => Ok(unconfirmed.map_or(Outcome::NoHead, Outcome::Unreachable)),
            Some(_) => Err(Refused {
                reason: "an accepted account head is gone".to_owned(),
                enforce: true,
            }),
        };
    }
    let enforce = mark.is_some()
        || product_keys
            .get("nativeEnforcement")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let refuse = |reason: String| Refused { reason, enforce };
    let refs = bundle_refs(&product_keys).map_err(refuse)?;
    let root = match get(
        api,
        account_id,
        &format!("v1/me/product-keys/{PRODUCT}/root-descriptor"),
    )
    .await
    {
        Fetched::Body(v) => v,
        Fetched::Refused(status) => return Err(refuse(format!("product root returned {status}"))),
        Fetched::Unreachable(err) => return Ok(Outcome::Unreachable(err)),
    };
    let mut bundles = Vec::with_capacity(refs.len());
    for r in refs {
        let path = format!(
            "v1/me/product-keys/{PRODUCT}/bundles/{}/revisions/{}",
            r.bundle_id, r.revision
        );
        match get(api, account_id, &path).await {
            Fetched::Body(v) => bundles.push(v),
            Fetched::Refused(status) => {
                return Err(refuse(format!("product bundle returned {status}")));
            }
            Fetched::Unreachable(err) => return Ok(Outcome::Unreachable(err)),
        }
    }
    let keys = match get(api, account_id, "v1/me/keys").await {
        Fetched::Body(v) => v,
        Fetched::Refused(status) => {
            return Ok(Outcome::Unreachable(format!(
                "account keys returned {status}"
            )));
        }
        Fetched::Unreachable(err) => return Ok(Outcome::Unreachable(err)),
    };
    let list: AccountKeyList = serde_json::from_value(keys)
        .map_err(|_| refuse("account key list is malformed".to_owned()))?;
    if let LoadAccountKeysResponse::Err { code, .. } =
        ks.load_account_keys(LoadAccountKeysArgs::from_list(account_id, list))
    {
        tracing::warn!("product keys: loading account keys refused: {code}");
    }
    match ks.read_product_keys(account_id, &product_keys, &root, &bundles, mark.as_ref()) {
        Ok(read) => match &read.refused {
            Some(reason) => Err(refuse(reason.clone())),
            None => match keep(mirror, account_id, &read) {
                Ok(()) => Ok(unconfirmed.map_or(Outcome::Verified, Outcome::Unreachable)),
                Err(err) => Ok(Outcome::Unreachable(format!("head mark not kept: {err}"))),
            },
        },
        Err(err) => Ok(Outcome::Unreachable(err.message().to_owned())),
    }
}

pub async fn require(core: &Arc<Core>, account_id: &str) -> Result<(), Blocked> {
    crate::policy::allow_key_change(core)
        .await
        .map_err(|_| Blocked::Paused)?;
    require_confirmed(core, account_id).await
}

pub async fn require_confirmed(core: &Arc<Core>, account_id: &str) -> Result<(), Blocked> {
    if matches!(
        core.keystore().get_public_key(account_id),
        GetPublicKeyResponse::Err { code: "locked", .. }
    ) {
        return Ok(());
    }
    let (opening, id) = (core.clone(), account_id.to_owned());
    let opened = tokio::task::spawn_blocking(move || opening.mirror().open(&id)).await;
    if !matches!(opened, Ok(Ok(()))) {
        tracing::warn!("productkeys: {account_id} has no store for the head: {opened:?}");
        return Err(Blocked::Held);
    }
    match verify(Access::of(core, account_id), core.keystore(), core.log()).await {
        Ok(Outcome::Unreachable(err)) => {
            tracing::warn!("productkeys: key change for {account_id} held: {err}");
            Err(Blocked::Held)
        }
        Ok(_) => Ok(()),
        Err(refused) => {
            tracing::warn!(
                "productkeys: key change for {account_id} refused: {}",
                refused.reason
            );
            Err(Blocked::Refused)
        }
    }
}

pub async fn verify_or_clear(core: &Core, account_id: &str) -> bool {
    match verify(Access::of(core, account_id), core.keystore(), core.log()).await {
        Ok(Outcome::Unreachable(err)) => {
            tracing::warn!("productkeys: could not check {account_id}: {err}");
            true
        }
        Ok(_) => true,
        Err(Refused {
            reason,
            enforce: false,
        }) => {
            tracing::warn!("productkeys: {account_id} refused, not enforced: {reason}");
            true
        }
        Err(Refused {
            reason,
            enforce: true,
        }) => {
            tracing::warn!("productkeys: {account_id} refused: {reason}");
            core.emit(CoreEvent::AccountHeadRefused {
                account_id: account_id.to_owned(),
            });
            clear_account(core, account_id);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use serde_json::json;
    use thelemail_api::{ApiConfig, Net};
    use thelemail_trust::Family;
    use url::Url;

    use super::*;

    type Routes = HashMap<String, (u16, Value)>;

    fn serve(routes: Routes) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request_line = String::new();
                let _ = reader.read_line(&mut request_line);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let path = request_line.split(' ').nth(1).unwrap_or("/").to_owned();
                let (status, body) = routes
                    .get(&path)
                    .cloned()
                    .unwrap_or((404, json!({"error": "not found"})));
                let body = body.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://{addr}/")
    }

    fn net(api: &str) -> Net {
        Net::new(ApiConfig {
            api_base: Url::parse(api).expect("url"),
            submission_base: Url::parse("http://127.0.0.1:9").expect("url"),
            web_origin: "http://localhost:5175".to_owned(),
            log_base: "http://127.0.0.1:9/".parse().unwrap(),
        })
        .expect("net")
    }

    fn testkit(request: Value) -> Value {
        thelemail_trust::call(Family::Testkit, &request).expect("testkit")
    }

    struct Fixture {
        ks: Keystore,
        account_id: String,
        account: Value,
        mirror: Mirror,
        routes: Routes,
    }

    fn fixture() -> Fixture {
        let ks = Keystore::new();
        let account_id = uuid::Uuid::new_v4().to_string();
        let account = testkit(json!({
            "op": "productKeysAccount",
            "accountId": account_id,
            "email": "nora@thelemail.test",
        }));
        let half = [0x55u8; 32];
        let persisted = thelemail_trust::call::<Value>(
            Family::Session,
            &json!({
                "op": "persist",
                "accountId": account_id,
                "serverHalf": base64::engine::general_purpose::STANDARD.encode(half),
            }),
        )
        .expect("persist");
        let current = account["accountKeys"]["keys"][1]["encryptedPrivateKey"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(ks.restore(
            &account_id,
            "nora@thelemail.test".to_owned(),
            &thelemail_keystore::SavedKeys {
                encrypted_private_key: current,
                key_version: 2,
                key_anchored: false,
                history_keys: Vec::new(),
                internal_pq: None,
            },
            &serde_json::from_value(persisted["wrapped"].clone()).unwrap(),
            persisted["wrapVersion"].as_i64().unwrap(),
            &half,
        ));
        let mirror = Mirror::default();
        let conn = rusqlite::Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        mirror.adopt_connection(&account_id, conn).expect("adopt");
        Fixture {
            ks,
            routes: routes(&account),
            account_id,
            account,
            mirror,
        }
    }

    fn routes(account: &Value) -> Routes {
        let mut routes = Routes::new();
        routes.insert(
            "/v1/me/product-keys/app".to_owned(),
            (200, account["productKeys"].clone()),
        );
        routes.insert(
            "/v1/me/product-keys/app/root-descriptor".to_owned(),
            (200, account["rootDescriptor"].clone()),
        );
        routes.insert(
            "/v1/me/keys".to_owned(),
            (200, account["accountKeys"].clone()),
        );
        for b in account["productBundles"].as_array().unwrap() {
            routes.insert(
                format!(
                    "/v1/me/product-keys/app/bundles/{}/revisions/{}",
                    b["bundleId"].as_str().unwrap(),
                    b["bundleRevision"]
                ),
                (200, b.clone()),
            );
        }
        routes
    }

    fn advance(f: &Fixture) -> Value {
        let mut account = f.account.clone();
        let newer = testkit(json!({
            "op": "advanceAccountHead",
            "accountId": f.account_id,
            "account": account,
        }));
        for (key, value) in newer.as_object().expect("account") {
            account[key] = value.clone();
        }
        account
    }

    fn run(f: &Fixture) -> Result<Outcome, Refused> {
        run_with(f, &Log::new(None, "unused".into()))
    }

    fn run_with(f: &Fixture, log: &Log) -> Result<Outcome, Refused> {
        let net = net(&serve(f.routes.clone()));
        let (events, _) = tokio::sync::broadcast::channel(4);
        let auth = crate::api::Auth::new(events);
        auth.adopt(
            &f.account_id,
            "token",
            std::time::Duration::from_secs(900),
            None,
        );
        tokio::runtime::Runtime::new()
            .expect("runtime")
            .block_on(verify(
                Access {
                    net: &net,
                    auth: &auth,
                    mirror: &f.mirror,
                    account_id: &f.account_id,
                },
                &f.ks,
                log,
            ))
    }

    fn route<'a>(f: &'a mut Fixture, suffix: &str) -> &'a mut (u16, Value) {
        f.routes
            .iter_mut()
            .find(|(path, _)| path.ends_with(suffix))
            .map(|(_, v)| v)
            .expect("route")
    }

    #[test]
    fn a_v2_account_verifies_after_loading_its_rotated_key_list() {
        assert_eq!(run(&fixture()), Ok(Outcome::Verified));
    }

    #[test]
    fn an_older_head_is_refused_once_a_newer_one_was_accepted() {
        let mut f = fixture();
        assert_eq!(run(&f), Ok(Outcome::Verified));
        let newer = advance(&f);
        f.routes = routes(&newer);
        assert_eq!(run(&f), Ok(Outcome::Verified));
        f.routes = routes(&f.account);
        assert!(matches!(run(&f), Err(Refused { enforce: true, .. })));
        f.routes = routes(&newer);
        assert_eq!(run(&f), Ok(Outcome::Verified));
    }

    #[test]
    fn an_older_head_is_refused_while_the_log_cannot_be_read() {
        let dir = tempfile::tempdir().expect("dir");
        let policy = crate::directory::tlog::policy();
        assert!(policy.is_some());
        let log = Log::new(policy, dir.path().join("index"));
        let mut f = fixture();
        f.routes = routes(&advance(&f));
        assert!(matches!(run_with(&f, &log), Ok(Outcome::Unreachable(_))));
        f.routes = routes(&f.account);
        assert!(matches!(
            run_with(&f, &log),
            Err(Refused { enforce: true, .. })
        ));
    }

    #[test]
    fn an_account_whose_accepted_head_is_gone_is_refused() {
        let mut f = fixture();
        assert_eq!(run(&f), Ok(Outcome::Verified));
        route(&mut f, "/product-keys/app").1["head"] = Value::Null;
        assert!(matches!(run(&f), Err(Refused { enforce: true, .. })));
    }

    #[test]
    fn a_forged_head_is_enforced_after_one_was_accepted() {
        let mut f = fixture();
        assert_eq!(run(&f), Ok(Outcome::Verified));
        let keys = &mut route(&mut f, "/product-keys/app").1;
        keys["head"]["mac"] = json!(base64::engine::general_purpose::STANDARD.encode([0u8; 32]));
        keys["nativeEnforcement"] = json!(false);
        assert!(matches!(run(&f), Err(Refused { enforce: true, .. })));
    }

    #[test]
    fn a_head_that_cannot_be_kept_is_not_verified() {
        let f = Fixture {
            mirror: Mirror::default(),
            ..fixture()
        };
        assert!(matches!(run(&f), Ok(Outcome::Unreachable(_))));
    }

    #[test]
    fn a_locked_session_is_not_a_refusal() {
        let f = fixture();
        f.ks.lock(&f.account_id);
        assert!(matches!(run(&f), Ok(Outcome::Unreachable(_))));
    }

    #[test]
    fn a_missing_key_list_is_not_a_refusal() {
        let mut f = fixture();
        route(&mut f, "/me/keys").0 = 503;
        assert!(matches!(run(&f), Ok(Outcome::Unreachable(_))));
    }

    #[test]
    fn an_account_without_a_head_is_left_alone() {
        let mut f = fixture();
        route(&mut f, "/product-keys/app").1["head"] = Value::Null;
        assert_eq!(run(&f), Ok(Outcome::NoHead));
    }

    #[test]
    fn a_server_that_cannot_answer_is_not_a_refusal() {
        let mut f = fixture();
        route(&mut f, "/product-keys/app").0 = 503;
        assert!(matches!(run(&f), Ok(Outcome::Unreachable(_))));

        let mut f = fixture();
        route(&mut f, "/product-keys/app").0 = 404;
        assert!(matches!(run(&f), Ok(Outcome::Unreachable(_))));

        let mut f = fixture();
        route(&mut f, "/revisions/1").0 = 502;
        assert!(matches!(run(&f), Ok(Outcome::Unreachable(_))));
    }

    fn withheld() -> (u16, Value) {
        (
            403,
            json!({"error": {"code": "forbidden", "message": "withheld"}}),
        )
    }

    #[test]
    fn a_block_at_the_edge_is_not_a_refusal() {
        let mut f = fixture();
        *route(&mut f, "/root-descriptor") = (403, json!("Forbidden"));
        route(&mut f, "/product-keys/app").1["nativeEnforcement"] = json!(true);
        assert!(matches!(run(&f), Ok(Outcome::Unreachable(_))));
    }

    #[test]
    fn a_forged_head_is_refused() {
        let mut f = fixture();
        route(&mut f, "/product-keys/app").1["head"]["mac"] =
            json!(base64::engine::general_purpose::STANDARD.encode([0u8; 32]));
        assert!(matches!(run(&f), Err(Refused { enforce: false, .. })));
    }

    #[test]
    fn a_refusal_carries_the_server_enforcement_switch() {
        let mut f = fixture();
        let keys = &mut route(&mut f, "/product-keys/app").1;
        keys["head"]["mac"] = json!(base64::engine::general_purpose::STANDARD.encode([0u8; 32]));
        keys["nativeEnforcement"] = json!(true);
        assert!(matches!(run(&f), Err(Refused { enforce: true, .. })));

        let mut f = fixture();
        *route(&mut f, "/root-descriptor") = withheld();
        route(&mut f, "/product-keys/app").1["nativeEnforcement"] = json!(true);
        assert!(matches!(run(&f), Err(Refused { enforce: true, .. })));
    }

    #[test]
    fn a_v2_head_whose_root_is_withheld_is_refused() {
        let mut f = fixture();
        *route(&mut f, "/root-descriptor") = withheld();
        assert!(run(&f).is_err());

        let mut f = fixture();
        route(&mut f, "/revisions/1").0 = 404;
        assert!(run(&f).is_err());
    }
}
