use serde_json::{Value, json};
use thelemail_core::directory::Stop;
use thelemail_core::directory::codes::{Details, DirectoryCode, Refusal, TlogCheck, TlogOutcome};
use thelemail_core::directory::official::OfficialSender;
use thelemail_core::directory::retired::{before_retirement, signed_while_current};
use thelemail_core::directory::roots::{OFFICIAL_SENDER_POLICY, Root};
use thelemail_core::directory::verify::{
    Checked, IdentityCheck, OwnKey, PreviousKey, Served, check_statement, settle, settle_own,
};
use thelemail_store::directory::{Pins, SeenRecord, seen, upsert_seen};

const SCENARIOS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/directory/scenarios.json"
);

fn file() -> Value {
    serde_json::from_slice(&std::fs::read(SCENARIOS).expect("scenarios")).expect("json")
}

fn record(v: &Value) -> SeenRecord {
    SeenRecord {
        address: v["address"].as_str().unwrap().to_owned(),
        version: v["version"].as_u64().unwrap(),
        key_fingerprint: v["keyFingerprint"].as_str().unwrap().to_owned(),
        account_id: v["accountId"].as_str().map(str::to_owned),
        first_seen_at: v["firstSeenAt"].as_i64().unwrap(),
        last_seen_at: v["lastSeenAt"].as_i64().unwrap(),
        pq_key_fingerprint: None,
        identity: None,
    }
}

fn row(r: &SeenRecord) -> Value {
    let mut v = json!({
        "address": r.address,
        "version": r.version,
        "keyFingerprint": r.key_fingerprint,
        "firstSeenAt": r.first_seen_at,
        "lastSeenAt": r.last_seen_at,
    });
    if let Some(a) = &r.account_id {
        v["accountId"] = json!(a);
    }
    v
}

fn tlog_check(s: &Value) -> TlogCheck {
    let mode = s["mode"].as_str().unwrap();
    if mode == "none" {
        return TlogCheck::not_configured();
    }
    let t = &s["tlog"];
    if let Some(v) = t.get("verified") {
        return TlogCheck {
            outcome: TlogOutcome::Verified {
                origin: v["origin"].as_str().unwrap().to_owned(),
                tree_size: v["treeSize"].as_u64().unwrap(),
                leaf_index: v["leafIndex"].as_u64().unwrap(),
                valid_witness_count: v["validWitnessCount"].as_u64().unwrap(),
                witness_threshold: v["witnessThreshold"].as_u64().unwrap(),
                cosignature_timestamp: v["cosignatureTimestamp"].as_u64(),
            },
            enforced: None,
        };
    }
    let f = &t["failed"];
    let code: DirectoryCode = serde_json::from_value(f["code"].clone()).unwrap();
    let details: Details = serde_json::from_value(f["details"].clone()).unwrap();
    TlogCheck {
        outcome: TlogOutcome::Failed {
            code,
            details: Box::new(details.clone()),
        },
        enforced: (mode == "enforce").then(|| Refusal::new(code, details)),
    }
}

fn rows(conn: &rusqlite::Connection, pins: Pins, address: &str) -> Vec<Value> {
    seen(conn, pins, address).unwrap().iter().map(row).collect()
}

#[test]
fn pins_settle_exactly_as_the_web_settles_them() {
    let file = file();
    let root = Root::from_armored(file["directorySigningKey"].as_str().unwrap()).expect("root");
    let scenarios = file["scenarios"].as_array().unwrap();
    assert!(scenarios.len() >= 39);
    for s in scenarios {
        let name = s["name"].as_str().unwrap();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        thelemail_store::migrations::migrate(&conn).unwrap();
        for r in s["seen"].as_array().unwrap() {
            upsert_seen(&conn, Pins::Contacts, &record(r)).unwrap();
        }
        for r in s["ownSeen"].as_array().unwrap() {
            upsert_seen(&conn, Pins::Own, &record(r)).unwrap();
        }
        let lookup = &s["lookup"];
        let previous = lookup.get("previousKey").map(|p| PreviousKey {
            fingerprint: p["fingerprint"].as_str().unwrap().to_owned(),
            public_key_armored: p["publicKeyArmored"].as_str().unwrap().to_owned(),
        });
        let served = Served {
            public_key_armored: lookup["publicKeyArmored"].as_str().unwrap(),
            statement_raw: lookup["directoryStatementRaw"].as_str(),
            signature: lookup["directorySignature"].as_str().unwrap_or_default(),
            previous_key: previous.as_ref(),
            ..Served::default()
        };
        let requested = s["requested"].as_str().unwrap();
        let tlog = tlog_check(s);
        let now = s["nowMillis"].as_i64().unwrap();
        let checked = check_statement(&served, requested, &root);
        let got = match (&s["own"], checked) {
            (_, Err(Stop::Refused(r))) => json!({ "error": r }),
            (Value::Null, Ok(stmt)) => {
                let checked = Checked {
                    tlog: &tlog,
                    identity: IdentityCheck::Absent,
                    accept: s["accept"].as_str(),
                };
                match settle(&conn, &served, stmt, requested, &checked, now) {
                    Ok(ok) => json!({ "ok": ok }),
                    Err(Stop::Refused(r)) => json!({ "error": r }),
                    Err(other) => panic!("{name}: {other:?}"),
                }
            }
            (own, Ok(stmt)) => {
                let expected = OwnKey {
                    account_id: own["accountId"].as_str().unwrap(),
                    key_fingerprint: own["keyFingerprint"].as_str().unwrap(),
                    pq_key_fingerprint: own["pqKeyFingerprint"].as_str(),
                };
                match settle_own(&conn, stmt, expected, &tlog, now) {
                    Ok(state) => json!({ "own": state }),
                    Err(Stop::Refused(r)) => json!({ "error": r }),
                    Err(other) => panic!("{name}: {other:?}"),
                }
            }
            (_, Err(other)) => panic!("{name}: {other:?}"),
        };
        assert_eq!(got, s["result"], "{name}");

        let addresses = |table: &str| -> Vec<String> {
            let mut out = vec![requested.to_lowercase()];
            for key in [table, &format!("{table}After")] {
                for r in s[key].as_array().unwrap() {
                    let a = r["address"].as_str().unwrap().to_owned();
                    if !out.contains(&a) {
                        out.push(a);
                    }
                }
            }
            out
        };
        let after = |pins: Pins, table: &str| -> Vec<Value> {
            addresses(table)
                .iter()
                .flat_map(|a| rows(&conn, pins, a))
                .collect()
        };
        assert_eq!(
            after(Pins::Contacts, "seen"),
            s["seenAfter"].as_array().unwrap().clone(),
            "{name}: contact pins"
        );
        let baselines = after(Pins::Own, "ownSeen");
        let own_after = s["ownSeenAfter"].as_array().unwrap().clone();
        assert_eq!(baselines, own_after, "{name}: own baselines");
    }
}

#[test]
fn official_sender_checks_match_the_web() {
    let file = file();
    let policy = OfficialSender::parse(OFFICIAL_SENDER_POLICY.trim()).expect("policy");
    for c in file["official"]["addresses"].as_array().unwrap() {
        let address = c["address"].as_str().unwrap();
        assert_eq!(
            policy.is_official_address(address),
            c["official"].as_bool().unwrap(),
            "{address:?}"
        );
    }
    for c in file["official"]["fingerprints"].as_array().unwrap() {
        let fp = c["fingerprint"].as_str();
        assert_eq!(
            policy.is_official_fingerprint(fp),
            c["official"].as_bool().unwrap(),
            "{fp:?}"
        );
    }
}

#[test]
fn retired_key_windows_match_the_web() {
    for c in file()["retired"].as_array().unwrap() {
        let (server, signed) = (c["server"].as_i64(), c["signed"].as_i64());
        let retired = c["retiredAtMillis"].as_i64().unwrap();
        assert_eq!(
            before_retirement(signed, retired),
            c["beforeRetirement"].as_bool().unwrap()
        );
        assert_eq!(
            signed_while_current(server, signed, retired),
            c["signedWhileCurrent"].as_bool().unwrap(),
            "{c}"
        );
    }
}
