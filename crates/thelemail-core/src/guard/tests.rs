use serde::Deserialize;

use super::*;

#[derive(Deserialize)]
struct Cases {
    stages: Vec<StageCase>,
    gates: Vec<GateCase>,
}

#[derive(Deserialize)]
struct StageCase {
    info: Option<LifecycleInfo>,
    stage: Stage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GateCase {
    pathname: String,
    search: String,
    slot: u8,
    recovery_enabled: Option<bool>,
    target: Option<String>,
}

fn cases() -> Cases {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/guard/cases.json"
    )))
    .expect("guard fixtures")
}

#[test]
fn stages_match_the_web() {
    for case in cases().stages {
        assert_eq!(
            derive_stage(case.info.as_ref()),
            case.stage,
            "{:?}",
            case.info
        );
    }
}

#[test]
fn the_recovery_gate_matches_the_web() {
    for case in cases().gates {
        assert_eq!(
            recovery_gate_target(
                &case.pathname,
                &case.search,
                case.slot,
                case.recovery_enabled
            ),
            case.target,
            "{} {} {:?}",
            case.pathname,
            case.search,
            case.recovery_enabled
        );
    }
}

fn verdict() -> Verdict {
    Verdict {
        deletion_pending: false,
        stage: Stage::Active,
        entitled: Some(true),
        recovery_enabled: Some(true),
    }
}

fn at(verdict: &Verdict, path: &str) -> Option<String> {
    let (pathname, search) = match path.find('?') {
        Some(i) => path.split_at(i),
        None => (path, ""),
    };
    decide(verdict, 2, pathname, search)
}

#[test]
fn a_healthy_account_stays_where_it_is() {
    for path in [
        "/u/2/mail/inbox",
        "/u/2/settings/account",
        "/u/2/billing/choose",
    ] {
        assert_eq!(at(&verdict(), path), None, "{path}");
    }
}

#[test]
fn deletion_pending_wins_over_everything() {
    let v = Verdict {
        deletion_pending: true,
        stage: Stage::Suspended,
        entitled: Some(false),
        recovery_enabled: Some(false),
    };
    assert_eq!(
        at(&v, "/u/2/mail/inbox").as_deref(),
        Some("/u/2/deletion-pending")
    );
    assert_eq!(at(&v, "/u/2/deletion-pending"), None);
    assert_eq!(
        at(&verdict(), "/u/2/deletion-pending").as_deref(),
        Some("/u/2/mail/inbox")
    );
}

#[test]
fn suspended_and_expired_go_to_their_screens_unless_escaping() {
    let suspended = Verdict {
        stage: Stage::Suspended,
        ..verdict()
    };
    let expired = Verdict {
        stage: Stage::Expired,
        ..verdict()
    };
    assert_eq!(
        at(&suspended, "/u/2/mail/inbox").as_deref(),
        Some("/u/2/lifecycle/suspended")
    );
    assert_eq!(
        at(&expired, "/u/2/settings").as_deref(),
        Some("/u/2/lifecycle/expired")
    );
    assert_eq!(at(&suspended, "/u/2/billing/choose"), None);
    assert_eq!(at(&expired, "/u/2/lifecycle/export"), None);
}

#[test]
fn grace_stays_in_mail() {
    let grace = Verdict {
        stage: Stage::Grace,
        entitled: Some(false),
        ..verdict()
    };
    assert_eq!(at(&grace, "/u/2/mail/inbox"), None);
}

#[test]
fn restore_bounces_once_entitled_again() {
    assert_eq!(
        at(&verdict(), "/u/2/lifecycle/restore").as_deref(),
        Some("/u/2/mail/inbox")
    );
    let unpaid = Verdict {
        entitled: None,
        ..verdict()
    };
    assert_eq!(at(&unpaid, "/u/2/lifecycle/restore"), None);
}

#[test]
fn an_unentitled_account_chooses_a_plan() {
    let unpaid = Verdict {
        entitled: Some(false),
        ..verdict()
    };
    assert_eq!(
        at(&unpaid, "/u/2/mail/inbox").as_deref(),
        Some("/u/2/billing/choose")
    );
    assert_eq!(at(&unpaid, "/u/2/billing/start"), None);
    assert_eq!(at(&unpaid, "/u/2/lifecycle/downgrade"), None);
}

#[test]
fn an_unknown_subscription_never_forces_billing() {
    let unknown = Verdict {
        entitled: None,
        ..verdict()
    };
    assert_eq!(at(&unknown, "/u/2/mail/inbox"), None);
}

#[test]
fn missing_recovery_gates_every_account_with_native_custody() {
    let unset = Verdict {
        recovery_enabled: Some(false),
        ..verdict()
    };
    assert_eq!(
        at(&unset, "/u/2/mail/sent").as_deref(),
        Some("/u/2/recovery?redirect=%2Fu%2F2%2Fmail%2Fsent")
    );
    let me: Me = serde_json::from_value(serde_json::json!({
        "accountId": "a", "email": "nora@thelemail.test", "status": "active",
        "createdAt": "t", "keyFingerprint": "ab", "keyVersion": 1,
        "recoveryEnabled": false, "productKeysActive": true
    }))
    .unwrap();
    assert_eq!(
        at(&Verdict::of(&me, Some(true)), "/u/2/mail/sent").as_deref(),
        Some("/u/2/recovery?redirect=%2Fu%2F2%2Fmail%2Fsent")
    );
    let unknown = Verdict {
        recovery_enabled: None,
        ..verdict()
    };
    assert_eq!(at(&unknown, "/u/2/mail/sent"), None);
}

#[test]
fn billing_runs_before_the_recovery_gate() {
    let both = Verdict {
        entitled: Some(false),
        recovery_enabled: Some(false),
        ..verdict()
    };
    assert_eq!(
        at(&both, "/u/2/mail/inbox").as_deref(),
        Some("/u/2/billing/choose")
    );
}

#[test]
fn a_verdict_survives_the_registry_file() {
    let v = Verdict {
        stage: Stage::Expired,
        entitled: None,
        recovery_enabled: Some(false),
        ..verdict()
    };
    let json = serde_json::to_string(&v).unwrap();
    assert_eq!(serde_json::from_str::<Verdict>(&json).unwrap(), v);
}

#[test]
fn components_are_encoded_like_the_browser() {
    assert_eq!(
        encode_uri_component("/u/0/mail/inbox?q=a b&c=ü"),
        "%2Fu%2F0%2Fmail%2Finbox%3Fq%3Da%20b%26c%3D%C3%BC"
    );
    assert_eq!(encode_uri_component("A-z_0.!~*'()"), "A-z_0.!~*'()");
}

#[tokio::test]
async fn an_account_the_keystore_forgot_loses_its_proof_key() {
    let stub = crate::stub::Stub::start(|_, _| crate::stub::json("200 OK", "{}")).await;
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    let id = uuid::Uuid::new_v4().to_string();
    core.accounts().add(&id, "ada@thelemail.test");
    core.auth()
        .dpop()
        .proof(
            Some(&id),
            "GET",
            "https://api.thelemail.test/v1/me",
            None,
            0,
        )
        .expect("proof key");
    assert!(core.auth().dpop().holds(&id));
    assert_eq!(check(&core, &id).await, Outcome::Forgotten);
    assert!(core.accounts().by_id(&id).is_none());
    assert!(!core.auth().dpop().holds(&id));
}
