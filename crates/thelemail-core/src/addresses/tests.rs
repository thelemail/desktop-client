use std::time::Duration;

use super::*;
use crate::stub::{ACCOUNT, Stub, json};

async fn core_with(stub: &Stub) -> Arc<Core> {
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    core.auth()
        .adopt(ACCOUNT, "held", Duration::from_secs(900), None);
    core
}

const OWN: &str = r#"{"addresses":[{"id":"a1","accountId":"acc","email":"orla@thelemail.test","localPart":"orla","name":null,"isPrimary":true,"createdAt":"x","updatedAt":"x"},{"id":"a2","accountId":"acc","email":"old@thelemail.test","localPart":"old","name":"Old","isPrimary":false,"suspended":true,"createdAt":"x","updatedAt":"x"}]}"#;
const SHARED: &str = r#"{"sharedAliases":[{"id":"s1","workspaceId":"w","addressId":"a9","email":"team@thelemail.test","localPart":"team","name":"Team","keyVersion":1,"aliasPublicKeyArmored":"","keyAlgorithm":"","memberCount":2,"rotationRequired":false,"members":[],"createdAt":"x","updatedAt":"x"}]}"#;

#[tokio::test]
async fn own_addresses_come_first_and_shared_aliases_follow_as_aliases() {
    let stub = Stub::start(|req, _| {
        if req.path == "/v1/me/addresses" {
            json("200 OK", OWN)
        } else {
            json("200 OK", SHARED)
        }
    })
    .await;
    let core = core_with(&stub).await;
    load(&core, ACCOUNT).await;
    let items = core
        .addresses()
        .get(ACCOUNT)
        .data()
        .cloned()
        .expect("loaded");
    let emails: Vec<_> = items.iter().map(|a| a.email.as_str()).collect();
    assert_eq!(
        emails,
        [
            "orla@thelemail.test",
            "old@thelemail.test",
            "team@thelemail.test"
        ]
    );
    assert!(items[1].suspended);
    assert_eq!(
        items[2],
        AccountAddress {
            id: "a9".into(),
            account_id: ACCOUNT.into(),
            email: "team@thelemail.test".into(),
            local_part: "team".into(),
            custom_domain_id: None,
            name: Some("Team".into()),
            shared: true,
            is_primary: false,
            shared_alias_id: Some("s1".into()),
            suspended: false,
        }
    );
}

#[tokio::test]
async fn a_failed_shared_alias_list_still_loads_own_addresses() {
    let stub = Stub::start(|req, _| {
        if req.path == "/v1/me/addresses" {
            json("200 OK", OWN)
        } else {
            json("500 Internal Server Error", r#"{"error":"internal"}"#)
        }
    })
    .await;
    let core = core_with(&stub).await;
    load(&core, ACCOUNT).await;
    assert_eq!(core.addresses().get(ACCOUNT).data().map(Vec::len), Some(2));
}

#[tokio::test]
async fn a_failed_address_list_fails_the_resource() {
    let stub =
        Stub::start(|_, _| json("500 Internal Server Error", r#"{"error":"internal"}"#)).await;
    let core = core_with(&stub).await;
    load(&core, ACCOUNT).await;
    assert!(matches!(
        core.addresses().get(ACCOUNT),
        Resource::Failed { data: None, .. }
    ));
}
