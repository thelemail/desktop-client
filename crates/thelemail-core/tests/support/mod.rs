#![allow(dead_code)]

use serde_json::json;
use thelemail_api::{ApiConfig, Net};
use thelemail_keystore::*;

pub fn api() -> String {
    std::env::var("THELEMAIL_TEST_API").unwrap_or_else(|_| "http://localhost:8180".to_owned())
}

fn post(
    client: &reqwest::blocking::Client,
    path: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    let resp = client
        .post(format!("{}{path}", api()))
        .header("Origin", "http://localhost:5175")
        .json(&body)
        .send()
        .expect("request");
    let status = resp.status();
    let text = resp.text().expect("body");
    assert!(status.is_success(), "{path} -> {status}: {text}");
    serde_json::from_str(&text).unwrap_or(serde_json::Value::Null)
}

pub fn config() -> ApiConfig {
    unsafe {
        std::env::set_var("THELEMAIL_DESKTOP_API_BASE_URL", api());
        std::env::set_var(
            "THELEMAIL_DESKTOP_SUBMISSION_BASE_URL",
            "http://localhost:8181",
        );
        std::env::set_var("THELEMAIL_DESKTOP_WEB_ORIGIN", "http://localhost:5175");
    }
    ApiConfig::from_env().expect("config")
}

pub struct Session {
    pub account_id: String,
    pub access_token: String,
    pub net: Net,
}

pub fn sign_in(ks: &Keystore, rt: &tokio::runtime::Runtime) -> Session {
    let email = std::env::var("THELEMAIL_TEST_EMAIL").expect("THELEMAIL_TEST_EMAIL");
    let password = std::env::var("THELEMAIL_TEST_PASSWORD").expect("THELEMAIL_TEST_PASSWORD");
    sign_in_as(ks, rt, &email, &password)
}

pub fn sign_in_as(
    ks: &Keystore,
    rt: &tokio::runtime::Runtime,
    email: &str,
    password: &str,
) -> Session {
    let (email, password) = (email.to_owned(), password.to_owned());

    let http = reqwest::blocking::Client::builder()
        .cookie_store(true)
        .build()
        .expect("client");

    let start = rt
        .block_on(ks.opaque_start_auth(OpaqueStartAuthArgs {
            password: password.clone(),
            email: Some(email.clone()),
            recovery: false,
        }))
        .expect("start auth");

    let init = post(
        &http,
        "/v1/auth/login/init",
        json!({ "email": email, "ke1": start.ke1 }),
    );
    let account_id = init["accountId"].as_str().expect("accountId").to_owned();

    let finished = rt.block_on(ks.opaque_finish_auth(OpaqueFinishAuthArgs {
        operation_id: start.operation_id.clone(),
        account_id: account_id.clone(),
        ke2: init["ke2"].as_str().expect("ke2").to_owned(),
        recovery: false,
    }));
    let ke3 = match &finished {
        OpaqueFinishAuthResponse::Ok { ke3, .. } => ke3.clone(),
        OpaqueFinishAuthResponse::Err { code, .. } => panic!("finish auth: {code}"),
    };

    let complete = post(
        &http,
        "/v1/auth/login/complete",
        json!({
            "challengeId": init["challengeId"].as_str().expect("challengeId"),
            "ke3": ke3,
            "enrollPersistentSession": false
        }),
    );
    let grant = complete.get("grant").cloned().unwrap_or(complete.clone());
    let access_token = grant["accessToken"]
        .as_str()
        .expect("accessToken")
        .to_owned();

    let unlocked = ks.opaque_complete_login_unlock(
        OpaqueCompleteLoginUnlockArgs {
            operation_id: start.operation_id,
            account_id: account_id.clone(),
            encrypted_private_key: grant["encryptedPrivateKey"]
                .as_str()
                .expect("key")
                .to_owned(),
            wrapped_master_key: grant["wrappedMasterKey"].as_str().expect("wmk").to_owned(),
            master_key_id: grant["masterKeyId"].as_str().expect("mkid").to_owned(),
            opaque_params_version: grant["opaqueParamsVersion"].as_i64().unwrap_or(1),
            server_auth_scheme: AuthScheme::OpaqueV1,
        },
        Vec::new(),
    );
    assert!(
        matches!(unlocked, OpaqueCompleteLoginUnlockResponse::Ok { .. }),
        "vault must unlock"
    );

    let net = Net::new(config()).expect("net");

    let mut key_headers = std::collections::HashMap::new();
    key_headers.insert("Authorization".to_owned(), format!("Bearer {access_token}"));
    key_headers.insert("X-Account-Id".to_owned(), account_id.clone());
    let keys = rt
        .block_on(net.request(thelemail_api::ApiRequest {
            url: format!("{}v1/me/keys", net.config().api_base),
            method: "GET".to_owned(),
            headers: key_headers,
            body: None,
        }))
        .expect("list account keys");
    assert_eq!(keys.status, 200, "listing the account keys must succeed");
    let list: serde_json::Value =
        serde_json::from_slice(&keys.body.expect("body")).expect("parse keys");
    let b64 = base64::engine::general_purpose::STANDARD;
    let loaded = ks.load_account_keys(LoadAccountKeysArgs {
        account_id: account_id.clone(),
        current_version: list["currentVersion"].as_i64().expect("currentVersion"),
        keys: list["keys"]
            .as_array()
            .expect("keys")
            .iter()
            .map(|k| AccountKeyInput {
                key_version: k["keyVersion"].as_i64().expect("keyVersion"),
                fingerprint_hex: k["keyFingerprint"]
                    .as_str()
                    .expect("fingerprint")
                    .to_lowercase(),
                encrypted_private_key_armored: k["encryptedPrivateKey"]
                    .as_str()
                    .expect("encrypted key")
                    .to_owned(),
                is_current: k["isCurrent"].as_bool().unwrap_or(false),
                transitions: k["transitions"]
                    .as_array()
                    .map(|ts| {
                        ts.iter()
                            .map(|t| AccountKeyTransitionInput {
                                previous_key_fingerprint_hex: t["previousKeyFingerprint"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_lowercase(),
                                signature: base64::Engine::decode(
                                    &b64,
                                    t["signature"].as_str().unwrap_or_default(),
                                )
                                .unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            })
            .collect(),
    });
    assert!(
        matches!(loaded, LoadAccountKeysResponse::Ok { .. }),
        "the account keys must load: {loaded:?}"
    );
    Session {
        account_id,
        access_token,
        net,
    }
}
