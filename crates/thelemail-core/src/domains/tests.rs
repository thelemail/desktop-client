use serde_json::Value;

use super::*;
use crate::api::domains::{CheckResult, CheckStage, CustomDomain};

type Rule = fn(&CustomDomain) -> bool;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../../fixtures/domains/cases.json")).expect("fixture")
}

fn stage(name: &str) -> CheckStage {
    CheckStage::from(name.to_owned())
}

fn code(value: &Value) -> Option<CheckResult> {
    value.as_str().map(|c| CheckResult::from(c.to_owned()))
}

fn named(name: &str) -> CustomDomain {
    let fixture = fixture();
    let case = fixture["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .find(|c| c["name"] == name)
        .expect("named case")
        .clone();
    serde_json::from_value(case["domain"].clone()).expect("domain")
}

#[test]
fn every_rule_matches_the_web_on_every_case() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().expect("cases");
    assert!(cases.len() > 150);
    for case in cases {
        let name = case["name"].as_str().expect("name");
        let d: CustomDomain = serde_json::from_value(case["domain"].clone()).expect(name);
        let flags: [(&str, Rule); 10] = [
            ("ownershipVerified", ownership_verified),
            ("sendingVerified", sending_verified),
            ("routingVerified", routing_verified),
            ("ownershipLapsing", ownership_lapsing),
            ("ownershipProven", ownership_proven),
            ("canSend", can_send),
            ("inboundLive", inbound_live),
            ("usable", usable),
            ("isDormant", is_dormant),
            ("checkRunning", check_running),
        ];
        for (key, rule) in flags {
            assert_eq!(rule(&d), case[key], "{name} {key}");
        }
        assert_eq!(resume_step(&d).as_str(), case["resumeStep"], "{name}");
        assert_eq!(domain_state(&d).as_str(), case["state"], "{name}");
        let badge = domain_badge(&d);
        assert_eq!(badge.state.as_str(), case["badge"]["state"], "{name}");
        assert_eq!(badge.label, case["badge"]["label"], "{name}");
        assert_eq!(badge.kind.as_str(), case["badge"]["kind"], "{name}");
        for step in DOMAIN_STEPS {
            let want = &case["steps"][step.as_str()];
            let at = format!("{name} {}", step.as_str());
            assert_eq!(step_complete(&d, step), want["complete"], "{at}");
            assert_eq!(step_reachable(&d, step), want["reachable"], "{at}");
            assert_eq!(
                reachable_step(&d, step).as_str(),
                want["reachableStep"],
                "{at}"
            );
            assert_eq!(step_running(&d, step), want["running"], "{at}");
        }
        for name_of in ["ownership", "sending", "routing"] {
            let want = &case["stages"][name_of];
            let s = stage(name_of);
            let at = format!("{name} {name_of}");
            assert_eq!(stage_check_state(&d, &s).as_str(), want["state"], "{at}");
            assert_eq!(can_request_check(&d, &s, true), want["manager"], "{at}");
            assert_eq!(can_request_check(&d, &s, false), want["member"], "{at}");
        }
        for (raw, want) in case["reasons"].as_object().expect("reasons") {
            let c = CheckResult::from(raw.clone());
            assert_eq!(reason_stands(&d, Some(&c)), *want, "{name} {raw}");
        }
        assert!(!reason_stands(&d, None), "{name}");
    }
}

#[test]
fn reason_stages_and_copy_match_the_web() {
    for row in fixture()["reasons"].as_array().expect("reasons") {
        let c = code(&row["code"]);
        assert_eq!(
            c.as_ref()
                .and_then(reason_stage)
                .map(|s| s.as_str().to_owned()),
            row["stage"].as_str().map(str::to_owned),
            "{row}"
        );
        assert_eq!(reason_message(c.as_ref()), row["message"].as_str(), "{row}");
    }
}

#[test]
fn steps_move_in_order_and_stop_at_both_ends() {
    for row in fixture()["order"].as_array().expect("order") {
        let step = DomainStep::parse(row["step"].as_str().expect("step")).expect("known");
        assert_eq!(step.next().as_str(), row["next"]);
        assert_eq!(step.previous().as_str(), row["previous"]);
    }
    assert_eq!(DomainStep::parse("cutover"), None);
}

#[test]
fn a_running_check_reports_only_its_own_stage() {
    let d = named("owned+sending:running");
    assert_eq!(
        stage_check_state(&d, &CheckStage::Sending),
        StageCheckState::Running
    );
    assert_eq!(
        stage_check_state(&d, &CheckStage::Routing),
        StageCheckState::Idle
    );
    assert!(step_running(&d, DomainStep::Sending));
    assert!(!step_running(&d, DomainStep::Recipients));
    assert!(!can_request_check(&d, &CheckStage::Sending, true));
}

#[test]
fn an_unclaimed_domain_earns_no_step_even_with_every_record() {
    let d = named("pendingEverything");
    for step in DOMAIN_STEPS {
        assert!(!step_complete(&d, step), "{}", step.as_str());
    }
    assert_eq!(resume_step(&d), DomainStep::Ownership);
}

#[test]
fn a_lapsing_domain_reopens_ownership_but_keeps_sending() {
    let d = named("lapsing");
    assert_eq!(resume_step(&d), DomainStep::Ownership);
    assert!(can_send(&d));
    assert!(!usable(&d));
    assert!(!step_reachable(&d, DomainStep::Done));
    assert!(can_request_check(&d, &CheckStage::Ownership, true));
}

#[test]
fn steps_left_counts_the_unfinished_ladder() {
    assert_eq!(steps_left(&named("fresh")), 4);
    assert_eq!(steps_left(&named("ready")), 2);
    assert_eq!(steps_left(&named("readyWithAddresses")), 1);
    assert_eq!(steps_left(&named("live")), 0);
}

#[test]
fn the_check_result_outranks_the_stored_error() {
    let mut d = named("owned+sending:running");
    d.last_error = Some(CheckResult::DkimMissing);
    assert_eq!(current_reason(&d), Some(&CheckResult::SpfMismatch));
    d.check = None;
    assert_eq!(current_reason(&d), Some(&CheckResult::DkimMissing));
}
