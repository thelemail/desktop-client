use serde_json::{Value, json};

use super::*;
use crate::api::addresses::WireAddress;
use crate::api::domains::CustomDomain;
use crate::api::workspaces::Member;

fn fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/addresses/cases.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json")
}

fn domains(cases: &Value) -> Vec<CustomDomain> {
    serde_json::from_value(cases["domains"].clone()).expect("domains")
}

fn addresses(cases: &Value) -> Vec<AccountAddress> {
    let wire: Vec<WireAddress> =
        serde_json::from_value(cases["addresses"].clone()).expect("addresses");
    wire.into_iter()
        .map(|a| AccountAddress {
            id: a.id,
            account_id: a.account_id,
            email: a.email,
            local_part: a.local_part,
            custom_domain_id: a.custom_domain_id,
            name: a.name,
            shared: a.shared,
            is_primary: a.is_primary,
            shared_alias_id: a.shared_alias_id,
            suspended: a.suspended,
        })
        .collect()
}

fn context(case: &Value, domains: &[CustomDomain]) -> AddressContext {
    let c = &case["context"];
    let members: Vec<Member> = serde_json::from_value(c["members"].clone()).expect("members");
    AddressContext {
        account_id: c["accountId"].as_str().map(str::to_owned),
        manage: c["manage"].as_bool().unwrap(),
        members,
        domains: domains.to_vec(),
        platform_domains: serde_json::from_value(c["platformDomains"].clone()).unwrap(),
        shared_aliases: serde_json::from_value(c["sharedAliases"].clone()).unwrap(),
        full_name: c["fullName"].as_str().map(str::to_owned),
        delegations: serde_json::from_value(c["delegations"].clone()).expect("delegations"),
        forwardings: serde_json::from_value(c["forwardings"].clone()).expect("forwardings"),
    }
}

fn row_json(row: &AddressRow) -> Value {
    json!({
        "id": row.id,
        "sharedAliasId": row.shared_alias_id,
        "email": row.email,
        "localPart": row.local_part,
        "domain": row.domain,
        "customDomainId": row.custom_domain_id,
        "title": row.title,
        "kind": row.kind.as_str(),
        "ownerAccountId": row.owner_account_id,
        "people": row.people.iter().map(|p| json!({
            "accountId": p.account_id,
            "name": p.name,
            "email": p.email,
        })).collect::<Vec<_>>(),
        "isPrimary": row.is_primary,
        "isMine": row.is_mine,
        "isOwnPersonal": row.is_own_personal,
        "rotationRequired": row.rotation_required,
        "health": row.health.as_str(),
        "usedBy": row.used_by,
        "signerSummary": row.signer_summary,
        "forwardSummary": row.forward_summary,
        "pendingSummary": row.pending_summary,
        "canPromote": row.can_promote,
        "canRename": row.can_rename,
        "canRemove": row.can_remove,
        "canManagePeople": row.can_manage_people,
        "canDelegate": row.can_delegate,
        "canForward": row.can_forward,
    })
}

fn tone(t: BadgeTone) -> &'static str {
    match t {
        BadgeTone::Brand => "brand",
        BadgeTone::Neutral => "neutral",
        BadgeTone::Warning => "warning",
    }
}

#[test]
fn rows_notes_and_blocks_match_the_web() {
    let cases = fixture();
    let domains = domains(&cases);
    let addresses = addresses(&cases);
    let mut checked = 0;
    for case in cases["contexts"].as_array().unwrap() {
        let ctx = context(case, &domains);
        let name = case["name"].as_str().unwrap();
        for (address, want) in addresses.iter().zip(case["rows"].as_array().unwrap()) {
            let row = build_row(&ctx, address);
            let label = format!("{name} {}", address.id);
            assert_eq!(row_json(&row), want["row"], "{label}");
            assert_eq!(lede_for(&ctx, &row), want["lede"], "{label}");
            assert_eq!(
                json!(setup_blocked_note(&row)),
                want["setupBlockedNote"],
                "{label}"
            );
            let block = primary_block(&row);
            assert_eq!(
                json!(block.map(PrimaryBlock::as_str)),
                want["primaryBlock"],
                "{label}"
            );
            assert_eq!(
                json!(primary_block_note(block, &row.domain)),
                want["primaryBlockNote"],
                "{label}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 54);
}

#[test]
fn groups_and_their_order_match_the_web() {
    let cases = fixture();
    let domains = domains(&cases);
    let addresses = addresses(&cases);
    for case in cases["contexts"].as_array().unwrap() {
        let ctx = context(case, &domains);
        let rows = addresses.iter().map(|a| build_row(&ctx, a)).collect();
        let groups: Vec<Value> = group_by_domain(&ctx, rows)
            .iter()
            .map(|g| {
                let mut v = json!({
                    "domain": g.domain,
                    "ownDomain": g.own_domain,
                    "count": g.count,
                    "rows": g.rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
                });
                if let Some((badge, t)) = &g.badge {
                    v["badge"] = json!(badge);
                    v["badgeTone"] = json!(tone(*t));
                }
                v
            })
            .collect();
        let want: Vec<Value> = case["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| {
                let mut g = g.clone();
                g["rows"] = json!(
                    g["rows"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|r| r["id"].clone())
                        .collect::<Vec<_>>()
                );
                g
            })
            .collect();
        assert_eq!(groups, want, "{}", case["name"]);
    }
}

#[test]
fn address_health_matches_the_web() {
    let cases = fixture();
    let domains = domains(&cases);
    for (address, want) in addresses(&cases)
        .iter()
        .zip(cases["health"].as_array().unwrap())
    {
        assert_eq!(want["address"], address.id.as_str());
        assert_eq!(
            address_health(address, &domains).as_str(),
            want["health"],
            "{}",
            address.id
        );
    }
}

#[test]
fn domain_states_match_the_web() {
    let cases = fixture();
    for (domain, want) in domains(&cases)
        .iter()
        .zip(cases["domainCases"].as_array().unwrap())
    {
        let id = &domain.id;
        assert_eq!(want["id"], id.as_str());
        assert_eq!(crate::domains::can_send(domain), want["canSend"], "{id}");
        assert_eq!(crate::domains::usable(domain), want["usable"], "{id}");
        assert_eq!(
            crate::domains::inbound_live(domain),
            want["inboundLive"],
            "{id}"
        );
        assert_eq!(
            crate::domains::ownership_lapsing(domain),
            want["ownershipLapsing"],
            "{id}"
        );
        assert_eq!(
            crate::domains::resume_step(domain).as_str(),
            want["resumeStep"],
            "{id}"
        );
        let badge = crate::domains::domain_badge(domain);
        assert_eq!(badge.label, want["badge"]["label"], "{id}");
        let kind = match badge.kind {
            BadgeKind::Success => "success",
            BadgeKind::Warning => "warning",
            BadgeKind::Info => "info",
            BadgeKind::Neutral => "neutral",
        };
        assert_eq!(kind, want["badge"]["kind"], "{id}");
    }
}

#[test]
fn plan_notes_match_the_web() {
    for case in fixture()["plans"].as_array().unwrap() {
        let code = case["code"].as_str().map(|c| PlanCode::from(c.to_owned()));
        let used = case["used"].as_bool().unwrap();
        assert_eq!(
            json!(plan_note(code.as_ref(), used, "thelemail.com")),
            case["note"],
            "{case}"
        );
    }
}

#[test]
fn initials_and_local_parts_match_the_web() {
    let cases = fixture();
    for case in cases["initials"].as_array().unwrap() {
        let got = initials_of(
            case["fullName"].as_str().unwrap(),
            case["email"].as_str().unwrap(),
        );
        assert_eq!(got, case["initials"], "{case}");
    }
    for case in cases["localParts"].as_array().unwrap() {
        let value = case["value"].as_str().unwrap();
        assert_eq!(is_valid_local_part(value), case["valid"], "{value:?}");
    }
}

#[test]
fn the_first_copy_of_an_address_wins() {
    let a = AccountAddress {
        id: "1".into(),
        email: "a@x".into(),
        ..Default::default()
    };
    let b = AccountAddress {
        id: "1".into(),
        email: "b@x".into(),
        ..Default::default()
    };
    let c = AccountAddress {
        id: "2".into(),
        ..Default::default()
    };
    let first = [a.clone()];
    let second = [b, c.clone()];
    let merged = dedupe_addresses(&[&first, &second]);
    assert_eq!(merged, [a, c]);
}

#[test]
fn managers_see_workspace_aliases_and_members_only_their_own() {
    let alias = |id: &str| SharedAlias {
        id: id.into(),
        ..Default::default()
    };
    let workspace = [alias("w1"), alias("both")];
    let mine = [alias("both"), alias("m1")];
    let ids = |list: Vec<SharedAlias>| list.into_iter().map(|a| a.id).collect::<Vec<_>>();
    assert_eq!(
        ids(visible_shared_aliases(true, &workspace, &mine)),
        ["w1", "both", "m1"]
    );
    assert_eq!(
        ids(visible_shared_aliases(false, &workspace, &mine)),
        ["both", "m1"]
    );
}
