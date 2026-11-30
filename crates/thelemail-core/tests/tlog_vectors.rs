use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use thelemail_core::api::directory::ConsistencyProof;
use thelemail_core::directory::codes::Refusal;
use thelemail_core::directory::tlog::{Attempt, Input, Mode, Policy, attempt};
use thelemail_store::tlog::LogState;

const OUTCOMES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/tlog/outcomes.json"
);

fn cases() -> Vec<Value> {
    let file: Value =
        serde_json::from_slice(&std::fs::read(OUTCOMES).expect("outcomes")).expect("json");
    file["cases"].as_array().expect("cases").clone()
}

fn policy(case: &Value, mode: &str) -> Policy {
    let mut p = case["policy"].clone();
    p["mode"] = json!(mode);
    Policy::parse(&p.to_string()).unwrap_or_else(|| panic!("{}: policy", case["name"]))
}

fn previous(case: &Value, origin: &str) -> Option<LogState> {
    let p = case.get("previous").filter(|p| !p.is_null())?;
    Some(LogState {
        origin: origin.to_owned(),
        tree_size: p["treeSize"].as_u64().unwrap(),
        root_hash: STANDARD
            .decode(p["rootHash"].as_str().unwrap())
            .unwrap_or_default(),
        updated_at: 0,
    })
}

fn consistency(case: &Value) -> Option<ConsistencyProof> {
    let c = case.get("consistency").filter(|c| !c.is_null())?;
    Some(ConsistencyProof {
        from_size: c["fromSize"].as_u64().unwrap(),
        to_size: c["toSize"].as_u64().unwrap(),
        hashes: serde_json::from_value(c["hashes"].clone()).unwrap(),
    })
}

fn run(case: &Value, mode: &str) -> (Value, Option<Refusal>, Option<Value>) {
    let policy = policy(case, mode);
    let stored = previous(case, &policy.origin);
    let statement = case["statement"].as_str().unwrap().as_bytes();
    let input = Input {
        label: case["label"].as_str().unwrap(),
        statement,
        proof: case["proof"].as_str(),
    };
    let now = case["nowUnix"].as_i64().unwrap();
    let step = attempt(
        &policy,
        &input,
        stored.as_ref(),
        consistency(case).as_ref(),
        false,
        now * 1_000,
        Some(now),
    );
    let Attempt::Done { check, save } = step else {
        panic!("{}: asked to refetch", case["name"]);
    };
    let after = save
        .or(stored)
        .map(|s| json!({"treeSize": s.tree_size, "rootHash": STANDARD.encode(&s.root_hash)}));
    (
        serde_json::to_value(&check.outcome).unwrap(),
        check.enforced,
        after,
    )
}

#[test]
fn every_verdict_matches_the_web() {
    let cases = cases();
    let count = |source: &str| cases.iter().filter(|c| c["source"] == source).count();
    assert_eq!(count("trust-vectors"), 30);
    assert_eq!(count("web-proofs"), 40);
    assert_eq!(count("web-consistency"), 18);
    for case in &cases {
        let name = format!(
            "{}/{}",
            case["source"].as_str().unwrap(),
            case["name"].as_str().unwrap()
        );
        let (outcome, enforced, after) = run(case, "enforce");
        assert_eq!(outcome, case["outcome"], "{name}: outcome");
        assert_eq!(
            after.unwrap_or(Value::Null),
            case["stored"],
            "{name}: stored state"
        );
        match case["outcome"]["state"].as_str().unwrap() {
            "failed" => {
                let refusal = enforced.unwrap_or_else(|| panic!("{name}: not enforced"));
                assert_eq!(json!(refusal.code), case["outcome"]["code"], "{name}");
                assert_eq!(json!(refusal.details), case["outcome"]["details"], "{name}");
            }
            _ => assert_eq!(enforced, None, "{name}"),
        }
        let (monitored, enforced, _) = run(case, "monitor");
        assert_eq!(monitored, case["outcome"], "{name}: monitor outcome");
        assert_eq!(enforced, None, "{name}: monitor enforced");
    }
}

#[test]
fn rollback_and_fork_fail_closed_and_keep_the_accepted_tree() {
    let cases = cases();
    let closed: Vec<&Value> = cases
        .iter()
        .filter(|c| {
            matches!(
                c["outcome"]["code"].as_str(),
                Some("tlog_tree_rolled_back" | "tlog_checkpoint_conflict")
            )
        })
        .collect();
    assert!(closed.len() >= 8, "{}", closed.len());
    for case in closed {
        let name = case["name"].as_str().unwrap();
        let (_, enforced, after) = run(case, "enforce");
        assert!(enforced.is_some(), "{name}");
        let before = previous(case, "").expect("a fork or rollback needs a stored tree");
        assert_eq!(
            after.unwrap()["treeSize"],
            json!(before.tree_size),
            "{name}"
        );
    }
}

#[test]
fn a_consistency_gap_asks_once_for_a_proof_from_the_stored_size() {
    let cases = cases();
    let gap = cases
        .iter()
        .find(|c| c["source"] == "web-consistency" && c["name"] == "growth-without-proof")
        .expect("growth-without-proof");
    let policy = policy(gap, "enforce");
    let stored = previous(gap, &policy.origin).unwrap();
    let now = gap["nowUnix"].as_i64().unwrap();
    let input = Input {
        label: gap["label"].as_str().unwrap(),
        statement: gap["statement"].as_str().unwrap().as_bytes(),
        proof: gap["proof"].as_str(),
    };
    assert_eq!(
        attempt(
            &policy,
            &input,
            Some(&stored),
            None,
            true,
            now * 1_000,
            Some(now)
        ),
        Attempt::Refetch {
            since: stored.tree_size
        }
    );
    assert_eq!(policy.mode, Mode::Enforce);
}
