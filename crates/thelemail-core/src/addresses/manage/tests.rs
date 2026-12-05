use std::sync::Mutex as StdMutex;

use serde_json::{Value, json};

use super::*;
use crate::addresses::model::AddressHealth;
use crate::api::billing::WorkspaceType;
use crate::directory::tests::{bundle, first_sight, log, rig, rig_as, unlock, with_proof};
use crate::stub::{Seen, error, json as reply, no_content};

const WS: &str = "ws-1";
const ME: &str = "7d0c4a52-1f3e-4b8a-9c6d-2e5f8a1b3c4d";

fn workspace(owner: &str) -> Workspace {
    Workspace {
        id: WS.into(),
        owner_account_id: owner.into(),
        kind: WorkspaceType::Family,
        name: String::new(),
        catch_all_address_id: None,
    }
}

fn member(account_id: &str, role: MemberRole) -> Member {
    Member {
        account_id: account_id.into(),
        role,
        email: format!("{account_id}@thelemail.test"),
        full_name: String::new(),
    }
}

fn seed(core: &Core, account: &str, role: MemberRole) {
    core.addresses().settings.seed(
        account,
        AddressSettings {
            workspace: Some(workspace(account)),
            members: vec![member(account, role)],
            members_loaded: true,
            ..Default::default()
        },
    );
}

fn row(id: &str, kind: AddressKind, mine: bool, alias: Option<&str>) -> AddressRow {
    AddressRow {
        id: id.into(),
        shared_alias_id: alias.map(str::to_owned),
        email: String::new(),
        local_part: String::new(),
        domain: String::new(),
        custom_domain_id: None,
        title: String::new(),
        kind,
        owner_account_id: String::new(),
        people: Vec::new(),
        is_primary: false,
        is_mine: mine,
        is_own_personal: mine,
        rotation_required: false,
        health: AddressHealth::Live,
        used_by: String::new(),
        signer_summary: String::new(),
        forward_summary: String::new(),
        pending_summary: String::new(),
        can_promote: false,
        can_rename: true,
        can_remove: true,
        can_manage_people: false,
        can_delegate: false,
        can_forward: false,
    }
}

fn deletes(seen: &[Seen]) -> Vec<String> {
    seen.iter()
        .filter(|s| s.method == "DELETE")
        .map(|s| s.path.clone())
        .collect()
}

#[tokio::test]
async fn each_kind_of_address_is_removed_through_its_own_endpoint() {
    let (stub, core, account) = rig(|seen, _| match seen.method.as_str() {
        "DELETE" => no_content(),
        _ => error("500 Internal Server Error", "internal"),
    })
    .await;
    seed(&core, &account, MemberRole::Owner);

    let cases = [
        (
            row("a1", AddressKind::Mailbox, true, None),
            "/v1/me/addresses/a1",
        ),
        (
            row("a2", AddressKind::Alias, false, None),
            "/v1/workspaces/ws-1/aliases/a2",
        ),
        (
            row("a3", AddressKind::Shared, false, Some("s3")),
            "/v1/workspaces/ws-1/shared-aliases/s3",
        ),
    ];
    for (row, _) in &cases {
        remove(&core, &account, row).await.unwrap();
    }
    let want: Vec<_> = cases.iter().map(|(_, p)| p.to_string()).collect();
    assert_eq!(deletes(&stub.requests()), want);
}

#[tokio::test]
async fn a_shared_alias_is_renamed_on_the_alias_and_a_blank_name_clears_an_address() {
    let (stub, core, account) = rig(|seen, _| match seen.method.as_str() {
        "PATCH" if seen.path.contains("shared-aliases") => reply(
            "200 OK",
            r#"{"id":"s1","workspaceId":"ws-1","addressId":"a9","email":"team@thelemail.test","name":"Team","members":[]}"#,
        ),
        "PATCH" => reply(
            "200 OK",
            r#"{"id":"a1","accountId":"x","email":"orla@thelemail.test","localPart":"orla","isPrimary":true}"#,
        ),
        _ => error("500 Internal Server Error", "internal"),
    })
    .await;
    seed(&core, &account, MemberRole::Owner);

    rename(
        &core,
        &account,
        &row("a9", AddressKind::Shared, false, Some("s1")),
        " Team ",
    )
    .await
    .unwrap();
    rename(
        &core,
        &account,
        &row("a1", AddressKind::Mailbox, true, None),
        "  ",
    )
    .await
    .unwrap();
    let patches: Vec<(String, Value)> = stub
        .requests()
        .into_iter()
        .filter(|s| s.method == "PATCH")
        .map(|s| (s.path, serde_json::from_str(&s.body).unwrap()))
        .collect();
    assert_eq!(
        patches,
        [
            (
                "/v1/workspaces/ws-1/shared-aliases/s1".to_owned(),
                json!({"name": "Team"})
            ),
            ("/v1/me/addresses/a1".to_owned(), json!({"name": null})),
        ]
    );
}

#[tokio::test]
async fn members_see_their_own_addresses_and_only_managers_load_the_workspace_lists() {
    let routes = |role: &'static str| {
        move |seen: &Seen, _: usize| match seen.path.as_str() {
            "/v1/me/workspace" => reply(
                "200 OK",
                &json!({"id": WS, "ownerAccountId": "boss", "type": "family"}).to_string(),
            ),
            "/v1/workspaces/ws-1/members" => reply(
                "200 OK",
                &json!({"members": [
                    {"accountId": "boss", "role": "owner"},
                    {"accountId": ME, "role": role},
                ]})
                .to_string(),
            ),
            "/v1/workspaces/ws-1/domains" => reply("200 OK", r#"{"domains":[]}"#),
            "/v1/auth/platform-domains" => reply(
                "200 OK",
                r#"{"domains":["thelemail.com"],"hosted":["thelemail.com"]}"#,
            ),
            "/v1/workspaces/ws-1/aliases" => reply("200 OK", r#"{"addresses":[]}"#),
            "/v1/workspaces/ws-1/shared-aliases" => reply("200 OK", r#"{"sharedAliases":[]}"#),
            _ => error("404 Not Found", "not_found"),
        }
    };
    for (role, manages) in [("member", false), ("admin", true)] {
        let (stub, core, account) = rig_as(routes(role), ME.into()).await;
        let fetched = fetch(&core, &account).await.unwrap();
        assert_eq!(fetched.platform_hosted, ["thelemail.com"]);
        let asked = stub.hits("/v1/workspaces/ws-1/aliases") > 0;
        assert_eq!(asked, manages, "role {role}");
    }
}

fn lookup_body() -> (String, String) {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([]),
    );
    (
        with_proof(&lookup, &logged.bundles[0], None).to_string(),
        address,
    )
}

#[tokio::test]
async fn a_shared_alias_is_keyed_to_verified_members_only() {
    let (body, address) = lookup_body();
    let posted = std::sync::Arc::new(StdMutex::new(None::<Value>));
    let seen_post = posted.clone();
    let (stub, core, account) = rig(move |seen, _| match (seen.method.as_str(), seen.path.as_str()) {
        ("GET", "/v1/accounts/lookup") | ("POST", "/v1/accounts/lookup") => reply("200 OK", &body),
        ("POST", "/v1/workspaces/ws-1/shared-aliases") => {
            *seen_post.lock().unwrap() = serde_json::from_str(&seen.body).ok();
            reply(
                "201 Created",
                r#"{"id":"s1","workspaceId":"ws-1","addressId":"a9","email":"team@abbaye.test","name":"Team","members":[]}"#,
            )
        }
        _ => error("500 Internal Server Error", "internal"),
    })
    .await;
    unlock(&core, &account);
    seed(&core, &account, MemberRole::Owner);
    let Outcome::Verified(found) = directory::recipient(&core, &account, &address, None).await
    else {
        panic!("fixture did not verify")
    };
    let owner = found.verification.statement.account_id.clone();
    let domain = AliasDomain::Custom {
        id: "dom-1".into(),
        domain: "abbaye.test".into(),
    };
    let steps = StdMutex::new(Vec::new());
    let note = |s: AliasStep| steps.lock().unwrap().push(s);

    let stranger = Person {
        account_id: "someone-else".into(),
        email: address.clone(),
    };
    let refused =
        create_shared_alias(&core, &account, "Team", "team", &domain, &[stranger], &note).await;
    assert_eq!(
        refused,
        Err(AliasError::Verification("address_mismatch".into()))
    );
    assert!(posted.lock().unwrap().is_none());

    let person = Person {
        account_id: owner.clone(),
        email: address.to_uppercase(),
    };
    let created = create_shared_alias(&core, &account, " Team ", "Team", &domain, &[person], &note)
        .await
        .unwrap();
    assert_eq!(created.email, "team@abbaye.test");
    let body = posted.lock().unwrap().clone().expect("posted");
    assert_eq!(body["customDomainId"], "dom-1");
    assert_eq!(body["localPart"], "team");
    assert_eq!(body["name"], "Team");
    assert!(body.get("domain").is_none_or(Value::is_null));
    let grant = &body["members"][0];
    assert_eq!(grant["accountId"], json!(owner));
    let wrapped = STANDARD
        .decode(grant["wrappedPrivateKey"].as_str().unwrap())
        .unwrap();
    assert!(
        String::from_utf8(wrapped)
            .unwrap()
            .starts_with("-----BEGIN PGP MESSAGE-----")
    );
    let fingerprint = STANDARD
        .decode(grant["memberKeyFingerprint"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        hex::encode(fingerprint),
        found.verification.statement.key_fingerprint
    );
    assert!(steps.lock().unwrap().contains(&AliasStep::CreatingKey));
    assert!(stub.hits("/v1/me/alias-keys") > 0);
}
