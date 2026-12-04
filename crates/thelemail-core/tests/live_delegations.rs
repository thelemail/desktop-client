mod support;

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use thelemail_core::addresses::delegates::{self, ForwardingSetup};
use thelemail_core::addresses::manage::{self, AddressView, current_view};
use thelemail_core::api::directory::{Previous, lookup};
use thelemail_core::api::read_delegations::{self, ForwardingMode, ForwardingState};
use thelemail_core::api::{ApiError, delegations};
use thelemail_core::directory::delegation::{Signed as SignedDelegation, verify_delegation};
use thelemail_core::directory::roots::directory_root;
use thelemail_core::{Core, account};
use thelemail_trust::Family;

struct Signed {
    core: Arc<Core>,
    id: String,
    _dir: tempfile::TempDir,
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name}"))
}

fn open(rt: &tokio::runtime::Runtime) -> Signed {
    let core = Core::new(support::config()).expect("core");
    let session = support::sign_in_as(
        core.keystore(),
        rt,
        &env("THELEMAIL_TEST_EMAIL"),
        &env("THELEMAIL_TEST_PASSWORD"),
    );
    core.auth().adopt(
        &session.account_id,
        &session.access_token,
        Duration::from_secs(900),
        None,
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let key = thelemail_store::generate_db_key();
    let conn =
        thelemail_store::open_account_db(&dir.path().join("offline.db"), &key, &session.account_id)
            .expect("open mirror");
    core.mirror()
        .adopt_connection(&session.account_id, conn)
        .expect("adopt mirror");
    Signed {
        core,
        id: session.account_id,
        _dir: dir,
    }
}

fn view(rt: &tokio::runtime::Runtime, who: &Signed) -> AddressView {
    rt.block_on(async {
        tokio::join!(
            manage::refresh(&who.core, &who.id),
            account::load_billing(&who.core, &who.id),
            account::load_profile(&who.core, &who.id),
        )
    });
    current_view(&who.core, &who.id).expect("address view")
}

fn inspect(armored: &str) -> serde_json::Value {
    thelemail_trust::call(Family::Keys, &json!({"op": "inspect", "armored": armored}))
        .expect("inspect")
}

fn stamp() -> String {
    format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    )
}

#[test]
#[ignore = "requires a local backend, a paid account owning an address on a verified custom domain and a devroot build with the local directory key"]
fn a_desktop_signing_delegation_is_published_verified_and_revoked() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let owner = open(&rt);
    let before = view(&rt, &owner);
    let address = before
        .source
        .iter()
        .find(|a| delegates::delegable(&owner.id, a))
        .cloned()
        .expect("an own address on a custom domain");
    let root = directory_root().expect("directory root");
    let label = format!("Desk {}", stamp());

    let created = rt
        .block_on(delegates::create_signing(
            &owner.core,
            &owner.id,
            &address.id,
            &address.email,
            &label,
            90,
        ))
        .expect("create signing delegation");
    let d = &created.delegation;
    assert_eq!(d.label, label);
    assert_eq!(
        d.signer_fingerprint.to_lowercase(),
        created.key.key_fingerprint_hex.to_lowercase()
    );
    let private = inspect(&created.key.private_key_armored);
    assert_eq!(private["private"], json!(true));
    let public = inspect(&d.public_key_armored);
    assert_eq!(public["emails"], json!([address.email.to_lowercase()]));

    let statement = verify_delegation(
        SignedDelegation {
            id: &d.id,
            public_key_armored: &d.public_key_armored,
            statement: d.statement.as_deref(),
            statement_signature: d.statement_signature.as_deref(),
        },
        &address.email,
        root,
    )
    .expect("statement verifies");
    assert_eq!(statement.revoked_at, None);
    assert_eq!(statement.account_id, owner.id);

    let found = rt
        .block_on(lookup(
            owner.core.api(),
            &owner.id,
            &address.email,
            None,
            Previous::default(),
        ))
        .expect("lookup");
    let served = found
        .delegations
        .iter()
        .find(|s| s.id == d.id)
        .expect("lookup serves the delegation");
    verify_delegation(
        SignedDelegation {
            id: &served.id,
            public_key_armored: &served.public_key_armored,
            statement: served.statement.as_deref(),
            statement_signature: served.statement_signature.as_deref(),
        },
        &address.email,
        root,
    )
    .expect("served statement verifies");

    let revoked = rt
        .block_on(delegates::revoke_signing(
            &owner.core,
            &owner.id,
            &address.id,
            &d.id,
        ))
        .expect("revoke");
    assert!(revoked.revoked_at.is_some());
    let listed = rt
        .block_on(delegations::list(owner.core.api(), &owner.id, &address.id))
        .expect("list");
    let after = listed.iter().find(|s| s.id == d.id).expect("still listed");
    let statement = verify_delegation(
        SignedDelegation {
            id: &after.id,
            public_key_armored: &after.public_key_armored,
            statement: after.statement.as_deref(),
            statement_signature: after.statement_signature.as_deref(),
        },
        &address.email,
        root,
    )
    .expect("revoked statement still verifies");
    assert!(statement.revoked_at.is_some());
    assert_eq!(
        delegates::delegation_status(
            after.revoked_at.as_deref(),
            &after.not_after,
            jiff::Timestamp::now().as_millisecond()
        ),
        delegates::DelegationStatus::Revoked
    );
}

#[test]
#[ignore = "requires a local backend, a paid account owning an address on a verified custom domain and a devroot build with the local directory key"]
fn desktop_forwarding_is_accepted_rotated_paused_and_turned_off() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let owner = open(&rt);
    let before = view(&rt, &owner);
    let address = before
        .source
        .iter()
        .find(|a| delegates::forwardable(&owner.id, before.manage, a) && !a.shared)
        .cloned()
        .expect("an own address on a custom domain");
    let tag = stamp();

    for mode in [ForwardingMode::Encrypted, ForwardingMode::Plain] {
        let label = format!("Desk {} {tag}", mode.as_str());
        let destination = format!("desk-{}-{tag}@helpdesk.example", mode.as_str());
        let key = rt
            .block_on(delegates::create_forwarding(
                &owner.core,
                &owner.id,
                &address.id,
                ForwardingSetup {
                    address: &address.email,
                    label: &label,
                    destination: &destination,
                    mode,
                },
            ))
            .expect("create forwarding");
        assert_eq!(key.is_some(), mode == ForwardingMode::Encrypted);
        let listed = rt
            .block_on(read_delegations::list(
                owner.core.api(),
                &owner.id,
                &address.id,
            ))
            .expect("list");
        let d = listed
            .iter()
            .find(|d| d.label == label)
            .cloned()
            .expect("created delegation listed");
        assert_eq!(d.state, ForwardingState::PendingVerification);
        assert_eq!(d.mode, mode);
        assert_eq!(d.destination, destination);
        if let Some(key) = &key {
            assert_eq!(
                d.encryption_key_fingerprint
                    .as_deref()
                    .map(str::to_lowercase),
                Some(key.key_fingerprint_hex.to_lowercase())
            );
            let private = inspect(&key.private_key_armored);
            assert_eq!(private["private"], json!(true));
            let public = inspect(d.public_key_armored.as_deref().expect("public key"));
            assert_eq!(public["emails"], json!([address.email.to_lowercase()]));
        }

        let resent = rt.block_on(delegates::resend_confirmation(
            &owner.core,
            &owner.id,
            &address.id,
            &d.id,
        ));
        assert!(
            matches!(resent, Err(ApiError::RateLimited { .. })),
            "an immediate resend is held back: {resent:?}"
        );

        let current = if mode == ForwardingMode::Encrypted {
            let rotated = rt
                .block_on(delegates::rotate_forwarding(
                    &owner.core,
                    &owner.id,
                    &address.id,
                    &address.email,
                    &d,
                ))
                .expect("rotate")
                .expect("rotation returns a fresh key");
            let listed = rt
                .block_on(read_delegations::list(
                    owner.core.api(),
                    &owner.id,
                    &address.id,
                ))
                .expect("list");
            let old = listed.iter().find(|x| x.id == d.id).expect("old listed");
            assert_eq!(old.state, ForwardingState::Revoked);
            let next = listed
                .iter()
                .find(|x| x.replaces_id.as_deref() == Some(d.id.as_str()))
                .cloned()
                .expect("replacement listed");
            assert_eq!(
                next.encryption_key_fingerprint
                    .as_deref()
                    .map(str::to_lowercase),
                Some(rotated.key_fingerprint_hex.to_lowercase())
            );
            next
        } else {
            d
        };

        rt.block_on(delegates::pause_forwarding(
            &owner.core,
            &owner.id,
            &address.id,
            &current.id,
        ))
        .expect("pause");
        let paused = owner
            .core
            .addresses()
            .forwarding(&owner.id, &address.id)
            .unwrap_or_default()
            .into_iter()
            .find(|x| x.id == current.id)
            .expect("store holds the paused delegation");
        assert!(paused.paused_at.is_some());
        rt.block_on(delegates::resume_forwarding(
            &owner.core,
            &owner.id,
            &address.id,
            &current.id,
        ))
        .expect("resume");
        let revoked = rt
            .block_on(delegates::revoke_forwarding(
                &owner.core,
                &owner.id,
                &address.id,
                &current.id,
            ))
            .expect("revoke");
        assert_eq!(revoked.state, ForwardingState::Revoked);
    }
}
