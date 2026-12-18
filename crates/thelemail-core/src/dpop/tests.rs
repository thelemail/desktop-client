use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature, VerifyingKey};
use serde::Deserialize;

use super::proof::{self, Claims, Jwk};
use super::{Dpop, Key, Request, Signer};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vector {
    public_key: String,
    jwk: Jwk,
    jkt: String,
    access_token: String,
    ath: String,
    claims: Claims,
    signing_input: String,
    signature: String,
    proof: String,
    normalize: std::collections::BTreeMap<String, String>,
}

fn vector() -> Vector {
    serde_json::from_str(include_str!("../../tests/fixtures/dpop.json")).expect("dpop vector")
}

fn segment(part: &str) -> serde_json::Value {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).expect("base64url")).expect("json")
}

#[test]
fn the_signing_input_is_rebuilt_byte_for_byte_from_the_vector() {
    let v = vector();
    assert_eq!(
        proof::signing_input(&proof::header(&v.jwk), &v.claims),
        v.signing_input
    );
}

#[test]
fn the_thumbprint_and_token_hash_match_the_vector() {
    let v = vector();
    let point = STANDARD.decode(&v.public_key).expect("point");
    let jwk = Jwk::from_point(&point).expect("jwk");
    assert_eq!(jwk, v.jwk);
    assert_eq!(jwk.thumbprint(), v.jkt);
    assert_eq!(v.jwk.thumbprint(), v.jkt);
    assert_eq!(proof::access_token_hash(&v.access_token), v.ath);
    assert_eq!(v.claims.ath.as_deref(), Some(v.ath.as_str()));
}

#[test]
fn the_vector_signature_assembles_into_the_vector_proof() {
    let v = vector();
    let der = STANDARD.decode(&v.signature).expect("der");
    let raw = proof::raw_signature(&der).expect("raw signature");
    assert_eq!(proof::assemble(&v.signing_input, &raw), v.proof);
    let point = STANDARD.decode(&v.public_key).expect("point");
    let key = VerifyingKey::from_sec1_bytes(&point).expect("key");
    let signature = Signature::from_slice(&raw).expect("signature");
    key.verify(v.signing_input.as_bytes(), &signature)
        .expect("the vector signature verifies");
}

#[test]
fn target_uris_normalize_like_the_reference() {
    for (raw, want) in vector().normalize {
        assert_eq!(
            proof::normalize_uri(&raw).as_deref(),
            Ok(want.as_str()),
            "{raw}"
        );
    }
    for bad in [
        "ftp://api.thelemail.test/",
        "https://a@api.thelemail.test/",
        "/v1/me",
    ] {
        assert!(proof::normalize_uri(bad).is_err(), "{bad}");
    }
}

#[test]
fn malformed_signatures_are_refused() {
    assert!(proof::raw_signature(&[0u8; 63]).is_err());
    assert!(proof::raw_signature(&[0x30, 0x02, 0x02, 0x00]).is_err());
    let mut der = STANDARD.decode(vector().signature).expect("der");
    der.push(0);
    assert!(proof::raw_signature(&der).is_err());
}

fn software() -> (Signer, Vec<u8>) {
    let key = super::generate().expect("key");
    let point = key.verifying_key().to_sec1_bytes().into_vec();
    (Signer::new(Key::Software(key)).expect("signer"), point)
}

#[test]
fn a_software_proof_verifies_with_the_p256_crate() {
    let (signer, point) = software();
    let proof = signer
        .proof(Request {
            method: "post",
            url: "https://API.thelemail.test:443/v1/auth/refresh?x=1",
            access: Some("access-token"),
            nonce: Some("n-1".to_owned()),
            iat: 1_790_856_000,
        })
        .expect("proof");
    let parts: Vec<&str> = proof.split('.').collect();
    assert_eq!(parts.len(), 3);
    let header = segment(parts[0]);
    assert_eq!(header["typ"], "dpop+jwt");
    assert_eq!(header["alg"], "ES256");
    let jwk: Jwk = serde_json::from_value(header["jwk"].clone()).expect("jwk");
    assert_eq!(jwk, Jwk::from_point(&point).expect("jwk"));
    assert!(header["jwk"].get("d").is_none());
    let claims: Claims = serde_json::from_value(segment(parts[1])).expect("claims");
    assert_eq!(claims.htm, "POST");
    assert_eq!(claims.htu, "https://api.thelemail.test/v1/auth/refresh");
    assert_eq!(claims.iat, 1_790_856_000);
    assert_eq!(claims.ath, Some(proof::access_token_hash("access-token")));
    assert_eq!(claims.nonce.as_deref(), Some("n-1"));
    assert_eq!(URL_SAFE_NO_PAD.decode(&claims.jti).expect("jti").len(), 16);
    let raw = URL_SAFE_NO_PAD.decode(parts[2]).expect("signature");
    let signature = Signature::from_slice(&raw).expect("raw r||s");
    VerifyingKey::from_sec1_bytes(&point)
        .expect("key")
        .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
        .expect("the proof verifies");
}

#[test]
fn every_proof_carries_a_fresh_jti_and_omits_absent_claims() {
    let (signer, _) = software();
    let build = || {
        let proof = signer
            .proof(Request {
                method: "GET",
                url: "https://api.thelemail.test/v1/me",
                access: None,
                nonce: None,
                iat: 1,
            })
            .expect("proof");
        segment(proof.split('.').nth(1).expect("payload"))
    };
    let (first, second) = (build(), build());
    assert_ne!(first["jti"], second["jti"]);
    let mut keys: Vec<&String> = first.as_object().expect("object").keys().collect();
    keys.sort();
    assert_eq!(keys, ["htm", "htu", "iat", "jti"]);
}

#[test]
fn the_latest_nonce_is_kept_per_origin() {
    let dpop = Dpop::default();
    let headers = |value: &str| {
        std::collections::HashMap::from([("dpop-nonce".to_owned(), value.to_owned())])
    };
    dpop.observe("https://api.thelemail.test/v1/me", &headers("one"));
    dpop.observe(
        "https://api.thelemail.test/v1/auth/refresh",
        &headers("two"),
    );
    dpop.observe("https://submit.thelemail.test/v1/submit", &headers("three"));
    let nonce = |url: &str| {
        let proof = dpop.proof(None, "GET", url, None, 0).expect("proof");
        segment(proof.split('.').nth(1).expect("payload"))["nonce"].clone()
    };
    assert_eq!(nonce("https://api.thelemail.test/v1/x"), "two");
    assert_eq!(nonce("https://submit.thelemail.test/v1/y"), "three");
    assert!(nonce("https://other.thelemail.test/").is_null());
}

#[test]
fn a_skewed_clock_moves_iat_by_the_measured_offset() {
    let now = super::issued_at(0);
    assert!((super::issued_at(20_000) - now).abs() <= 1);
    assert!((super::issued_at(-120_000) - (now - 120)).abs() <= 1);
    assert!((super::issued_at(90_000) - (now + 90)).abs() <= 1);
}

#[test]
fn one_key_per_account_until_it_is_forgotten() {
    let dpop = Dpop::default();
    let account = uuid::Uuid::new_v4().to_string();
    let jwk = |dpop: &Dpop| {
        let proof = dpop
            .proof(
                Some(&account),
                "GET",
                "https://api.thelemail.test/v1/me",
                None,
                0,
            )
            .expect("proof");
        segment(proof.split('.').next().expect("header"))["jwk"].clone()
    };
    let first = jwk(&dpop);
    assert_eq!(jwk(&dpop), first);
    dpop.release(&account);
    assert_eq!(jwk(&dpop), first);
    assert!(dpop.holds(&account));
    assert!(!Dpop::default().holds(&account));
    dpop.forget(&account).expect("forget");
    assert!(!dpop.holds(&account));
    assert_ne!(jwk(&dpop), first);
}

#[test]
fn a_nonce_challenge_is_recognised_by_header_or_body() {
    use std::collections::HashMap;
    let none = HashMap::new();
    let body = br#"{"error":{"code":"use_dpop_nonce","message":"x"}}"#;
    assert!(super::wants_nonce(400, &none, Some(body)));
    assert!(super::wants_nonce(401, &none, Some(body)));
    let header = HashMap::from([(
        "WWW-Authenticate".to_owned(),
        r#"DPoP algs="ES256", error="use_dpop_nonce""#.to_owned(),
    )]);
    assert!(super::wants_nonce(401, &header, None));
    assert!(!super::wants_nonce(500, &header, Some(body)));
    assert!(!super::wants_nonce(
        400,
        &none,
        Some(br#"{"error":{"code":"invalid_dpop_proof"}}"#)
    ));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs a signed build with the secure enclave"]
fn a_secure_enclave_key_signs_proofs_that_verify_and_is_removed() {
    let label = "com.thelemail.desktop.test.dpop.11111111-2222-3333-4444-555555555555";
    let _ = super::enclave::remove(label);
    let key = super::enclave::create(label).expect("enclave key");
    let point = key.point().expect("point");
    let signer = Signer::new(Key::Enclave(key)).expect("signer");
    let proof = signer
        .proof(Request {
            method: "GET",
            url: "https://api.thelemail.test/v1/me",
            access: None,
            nonce: None,
            iat: 1,
        })
        .expect("proof");
    let (input, signature) = proof.rsplit_once('.').expect("signature");
    let raw = URL_SAFE_NO_PAD.decode(signature).expect("signature");
    VerifyingKey::from_sec1_bytes(&point)
        .expect("key")
        .verify(input.as_bytes(), &Signature::from_slice(&raw).expect("raw"))
        .expect("verifies");
    assert!(super::enclave::load(label).expect("load").is_some());
    super::enclave::remove(label).expect("remove");
    assert!(super::enclave::load(label).expect("load").is_none());
}
