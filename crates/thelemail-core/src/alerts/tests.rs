use serde_json::{Value, json};

use super::*;

const NOW: i64 = 1_790_078_400_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const GIB: u64 = 1 << 30;

fn iso(offset: i64) -> String {
    jiff::Timestamp::from_millisecond(NOW + offset)
        .unwrap()
        .to_string()
}

fn domain(over: Value) -> CustomDomain {
    let at = iso(-2 * DAY);
    let mut base = json!({
        "id": "d1",
        "workspaceId": "w1",
        "domain": "acme.test",
        "status": "active",
        "ownershipVerifiedAt": at,
        "dkimVerifiedAt": at,
        "spfVerifiedAt": at,
        "dmarcVerifiedAt": at,
        "mxVerifiedAt": at,
        "addressCount": 2,
        "actionableStage": null,
    });
    for (k, v) in over.as_object().unwrap() {
        base[k] = v.clone();
    }
    serde_json::from_value(base).unwrap()
}

fn lapsing() -> CustomDomain {
    domain(json!({
        "ownershipMissingSince": iso(-6 * HOUR),
        "releaseAt": iso(42 * HOUR),
        "actionableStage": "ownership",
    }))
}

fn sending_lost() -> CustomDomain {
    domain(json!({ "status": "failed", "dkimVerifiedAt": null, "actionableStage": "sending" }))
}

fn sub(over: Value) -> Subscription {
    let mut base = json!({ "status": "active", "entitled": true, "planCode": "personal" });
    for (k, v) in over.as_object().unwrap() {
        base[k] = v.clone();
    }
    serde_json::from_value(base).unwrap()
}

fn alerts(domains: &[CustomDomain]) -> Vec<SystemAlert> {
    system_alerts(Inputs {
        domains,
        ..Inputs::default()
    })
}

#[test]
fn warns_about_a_missing_ownership_record() {
    assert_eq!(
        alerts(&[lapsing()]),
        vec![SystemAlert::DomainLapse {
            id: "d1".into(),
            domain: "acme.test".into(),
            release_at: NOW + 42 * HOUR,
        }]
    );
}

#[test]
fn warns_about_each_lapsing_domain_on_its_own() {
    let mut other = lapsing();
    other.id = "d2".into();
    other.domain = "other.test".into();
    let keys: Vec<String> = alerts(&[lapsing(), other])
        .iter()
        .map(SystemAlert::key)
        .collect();
    assert_eq!(keys, ["lapse-d1", "lapse-d2"]);
}

#[test]
fn a_lapse_without_a_release_date_stays_quiet() {
    let mut d = lapsing();
    d.release_at = None;
    assert!(alerts(&[d]).is_empty());
}

#[test]
fn a_failing_domain_whose_ownership_record_is_missing_shows_only_the_lapse() {
    let mut d = lapsing();
    d.status = DomainStatus::Failed;
    let found = alerts(&[d]);
    assert_eq!(found.len(), 1);
    assert!(matches!(found[0], SystemAlert::DomainLapse { .. }));
}

#[test]
fn a_failing_domain_points_at_the_step_that_needs_attention() {
    assert_eq!(
        alerts(&[sending_lost()]),
        vec![SystemAlert::DnsFailing {
            id: "d1".into(),
            domain: "acme.test".into(),
            step: DomainStep::Sending,
            more: 0,
        }]
    );
}

#[test]
fn several_failing_domains_share_one_alert() {
    let mut second = sending_lost();
    second.id = "d2".into();
    let found = alerts(&[sending_lost(), second]);
    assert!(matches!(
        found.as_slice(),
        [SystemAlert::DnsFailing { id, more: 1, .. }] if id == "d1"
    ));
}

#[test]
fn paused_domains_stay_quiet() {
    let mut d = sending_lost();
    d.dormant_at = Some(iso(-DAY));
    assert!(alerts(&[d]).is_empty());
}

#[test]
fn payment_overdue_follows_past_due() {
    let overdue = sub(json!({ "status": "past_due" }));
    let found = system_alerts(Inputs {
        subscription: Some(&overdue),
        ..Inputs::default()
    });
    assert_eq!(found, vec![SystemAlert::PaymentOverdue]);
    let fine = sub(json!({}));
    assert!(
        system_alerts(Inputs {
            subscription: Some(&fine),
            ..Inputs::default()
        })
        .is_empty()
    );
}

#[test]
fn storage_warns_from_ninety_percent() {
    let check = |used: u64, limit: u64| {
        let s = sub(json!({ "storageBytesUsed": used, "storageBytesLimit": limit }));
        system_alerts(Inputs {
            subscription: Some(&s),
            ..Inputs::default()
        })
    };
    assert!(check(8 * GIB, 10 * GIB).is_empty());
    assert!(check(5, 0).is_empty());
    assert_eq!(
        check(9 * GIB, 10 * GIB),
        vec![SystemAlert::StorageAlmostFull {
            used: 9 * GIB,
            limit: 10 * GIB,
            free: false,
        }]
    );
}

#[test]
fn storage_on_a_free_plan_offers_an_upgrade() {
    for code in ["free", "free_family"] {
        let s = sub(json!({ "planCode": code, "storageBytesUsed": GIB, "storageBytesLimit": GIB }));
        let found = system_alerts(Inputs {
            subscription: Some(&s),
            ..Inputs::default()
        });
        assert!(matches!(
            found.as_slice(),
            [SystemAlert::StorageAlmostFull { free: true, .. }]
        ));
    }
}

#[test]
fn alerts_keep_the_web_order() {
    let s = sub(json!({
        "status": "past_due",
        "storageBytesUsed": GIB,
        "storageBytesLimit": GIB,
    }));
    let domains = [sending_lost(), {
        let mut d = lapsing();
        d.id = "d2".into();
        d
    }];
    let keys: Vec<String> = system_alerts(Inputs {
        policy: None,
        update_required: true,
        subscription: Some(&s),
        domains: &domains,
    })
    .iter()
    .map(SystemAlert::key)
    .collect();
    assert_eq!(keys, ["update", "payment", "lapse-d2", "dns", "storage"]);
}

#[test]
fn gigabytes_read_like_the_web() {
    assert_eq!(gb(9 * GIB, 1), "9");
    assert_eq!(gb(9 * GIB + GIB / 2, 1), "9.5");
    assert_eq!(gb(10 * GIB, 0), "10");
    assert_eq!(gb(GIB / 4, 1), "0.3");
}
