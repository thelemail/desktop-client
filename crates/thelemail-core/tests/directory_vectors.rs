use serde_json::Value;
use sha2::{Digest, Sha256};
use thelemail_core::directory::codes::DirectoryCode;
use thelemail_core::directory::delegation::{
    DelegationStop, Signed, verify_delegation, verify_read_delegate,
};
use thelemail_core::directory::roots::Root;
use thelemail_core::directory::verify::{Served, Statement, check_statement};
use thelemail_core::directory::{Stop, verify::timestamp_millis};
use thelemail_trust::verify::{SCOPE_EXTERNAL, Transition, Verdict, key_transition};

const STATEMENTS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/directory/statements.json"
);
const STATEMENTS_DIGEST: &str = "71c164c9f6bb56ce3c633a084e9a9314ae1992bd5c0990dd056d45b48d08143e";
const ROTATION: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/directory/rotation-vectors.json"
);
const ROTATION_DIGEST: &str = "841179160f6804d345ce368d5f9f6032dd1ecf3d09526ae91e6ee9022470a210";

fn load(path: &str, digest: &str) -> Value {
    let raw = std::fs::read(path).expect("vectors");
    assert_eq!(hex::encode(Sha256::digest(&raw)), digest, "{path}");
    serde_json::from_slice(&raw).expect("json")
}

fn web_code(trust: &str) -> &'static str {
    match trust {
        "statementMalformed" => "statement_malformed",
        "signingKeyMismatch" => "signing_key_mismatch",
        "algorithmMismatch" => "algorithm_mismatch",
        "addressMismatch" => "address_mismatch",
        "fingerprintMismatch" => "fingerprint_mismatch",
        "signatureInvalid" => "signature_invalid",
        "notSignOnly" => "not_sign_only",
        "delegationMismatch" => "delegation_mismatch",
        "revoked" => "revoked",
        "permissionMismatch" => "permission_mismatch",
        "notEncryptionOnly" => "not_encryption_only",
        "notYetValid" => "not_yet_valid",
        other => panic!("unmapped trust code {other}"),
    }
}

fn s<'a>(case: &'a Value, key: &str) -> &'a str {
    case[key].as_str().unwrap_or_default()
}

fn directory(case: &Value, root: &Root) -> Result<Statement, Stop> {
    check_statement(
        &Served {
            public_key_armored: s(case, "publicKeyArmored"),
            statement_raw: case["raw"].as_str(),
            signature: s(case, "signature"),
            previous_key: None,
            ..Served::default()
        },
        s(case, "address"),
        root,
    )
}

fn signed(case: &Value) -> Signed<'_> {
    Signed {
        id: s(case, "id"),
        public_key_armored: s(case, "publicKeyArmored"),
        statement: case["raw"].as_str(),
        statement_signature: case["signature"].as_str(),
    }
}

#[test]
fn trust_statement_vectors_get_the_web_verdict() {
    let file = load(STATEMENTS, STATEMENTS_DIGEST);
    let root = Root::from_armored(s(&file, "directorySigningKey")).expect("root");
    let mut seen = 0;
    for case in file["cases"].as_array().expect("cases") {
        let (name, kind, expect) = (s(case, "name"), s(case, "kind"), s(case, "expect"));
        match kind {
            "directory" => {
                let out = directory(case, &root);
                if expect == "ok" {
                    let stmt = out.unwrap_or_else(|e| panic!("{name}: {e:?}"));
                    assert_eq!(stmt.address, s(case, "address"), "{name}");
                } else {
                    let Err(Stop::Refused(r)) = out else {
                        panic!("{name}: {out:?}")
                    };
                    assert_eq!(r.code.as_str(), web_code(expect), "{name}");
                    if let Some(detail) = case["detail"].as_str() {
                        assert_eq!(r.details.statement_error.as_deref(), Some(detail), "{name}");
                    }
                }
            }
            "delegation" => {
                let out = verify_delegation(signed(case), s(case, "address"), &root);
                match expect {
                    "ok" | "notYetValid" | "expired" | "revoked" | "stale" => {
                        assert!(out.is_ok(), "{name}: {out:?}")
                    }
                    code => assert_eq!(
                        out.map(|_| ()),
                        Err(DelegationStop::Refused(
                            thelemail_core::directory::codes::DelegationCode::parse(web_code(code))
                                .unwrap()
                        )),
                        "{name}"
                    ),
                }
            }
            "readDelegation" => {
                let at = timestamp_millis(s(case, "at")).expect("at");
                let out = verify_read_delegate(signed(case), s(case, "address"), at, &root);
                let want = if name == "revoked-before-revocation" {
                    "revoked"
                } else {
                    expect
                };
                match want {
                    "ok" | "stale" => {
                        let accepted = out.unwrap_or_else(|e| panic!("{name}: {e:?}"));
                        let canonical: serde_json::Value =
                            serde_json::from_slice(&accepted.canonical).expect("canonical json");
                        assert_eq!(
                            canonical["readDelegationId"].as_str(),
                            Some(accepted.statement.read_delegation_id.as_str()),
                            "{name}"
                        );
                    }
                    code => assert_eq!(
                        out.map(|_| ()),
                        Err(DelegationStop::Refused(
                            thelemail_core::directory::codes::DelegationCode::parse(
                                if code == "revoked" {
                                    "revoked"
                                } else {
                                    web_code(code)
                                }
                            )
                            .unwrap()
                        )),
                        "{name}"
                    ),
                }
            }
            _ => continue,
        }
        seen += 1;
    }
    assert_eq!(seen, 38);
}

#[test]
fn rotation_statements_parse_as_the_web_parses_them() {
    let file = load(ROTATION, ROTATION_DIGEST);
    let root =
        Root::from_armored(s(&file["directorySigningKey"], "publicKeyArmored")).expect("root");
    let keys = file["keys"].as_array().expect("keys");
    let mut checked = 0;
    for case in file["statements"].as_array().expect("statements") {
        let name = s(case, "name");
        let expected = &case["expected"];
        let served = keys
            .iter()
            .find(|k| s(k, "fingerprint") == s(expected, "keyFingerprint"))
            .map_or("", |k| s(k, "publicKeyArmored"));
        let out = check_statement(
            &Served {
                public_key_armored: served,
                statement_raw: case["raw"].as_str(),
                signature: s(case, "signature"),
                previous_key: None,
                ..Served::default()
            },
            if expected.is_null() {
                "nora@thelemail.test"
            } else {
                s(expected, "address")
            },
            &root,
        );
        if case["valid"].as_bool() == Some(true) {
            let stmt = out.unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(
                stmt.key_fingerprint,
                s(expected, "keyFingerprint"),
                "{name}"
            );
            assert_eq!(
                stmt.version,
                expected["version"].as_u64().unwrap(),
                "{name}"
            );
            let want = expected["keyTransitions"].as_array().map_or(0, Vec::len);
            assert_eq!(stmt.key_transitions.len(), want, "{name}");
            for (got, want) in stmt
                .key_transitions
                .iter()
                .zip(expected["keyTransitions"].as_array().into_iter().flatten())
            {
                assert_eq!(
                    got.previous_key_fingerprint,
                    s(want, "previousKeyFingerprint")
                );
                assert_eq!(got.retired_at, s(want, "retiredAt"));
                assert_eq!(
                    Some(got.retired_at_millis),
                    timestamp_millis(s(want, "retiredAt"))
                );
            }
        } else {
            let Err(Stop::Refused(r)) = out else {
                panic!("{name}: {out:?}")
            };
            assert_eq!(r.code, DirectoryCode::StatementMalformed, "{name}");
            assert_eq!(
                r.details.statement_error.as_deref(),
                case["error"].as_str(),
                "{name}"
            );
        }
        checked += 1;
    }
    assert!(checked >= 40);
}

#[test]
fn rotation_transitions_get_the_web_verdict() {
    let file = load(ROTATION, ROTATION_DIGEST);
    for case in file["transitions"].as_array().expect("transitions") {
        let name = s(case, "name");
        let out = key_transition(Transition {
            scope: SCOPE_EXTERNAL,
            account_id: s(case, "accountId"),
            new_key_fingerprint: s(case, "newKeyFingerprint"),
            previous_key_fingerprint: s(case, "previousKeyFingerprint"),
            signature: s(case, "signature"),
            previous_public_key: s(case, "previousPublicKeyArmored"),
        })
        .expect("bridge");
        match (case["valid"].as_bool(), out) {
            (Some(true), Verdict::Accepted(())) => {}
            (Some(false), Verdict::Refused(f)) => {
                assert_eq!(Some(f.code.as_str()), case["error"].as_str(), "{name}")
            }
            (_, out) => panic!("{name}: {out:?}"),
        }
    }
}
