mod support;

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use thelemail_core::addresses::manage::{self, AddressView, AliasDomain, Person, current_view};
use thelemail_core::addresses::model::{AddressKind, usable_domains};
use thelemail_core::api::directory::{Previous, lookup};
use thelemail_core::send::{ComposeInput, DispatchOptions, SendingAccount, dispatch_send};
use thelemail_core::{Core, account, addresses, mirror, uid_sync};
use thelemail_mime::Party;
use thelemail_trust::Family;

struct Signed {
    core: Arc<Core>,
    id: String,
    email: String,
    _dir: tempfile::TempDir,
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name}"))
}

fn open(rt: &tokio::runtime::Runtime, email: &str, password: &str) -> Signed {
    let core = Core::new(support::config()).expect("core");
    let session = support::sign_in_as(core.keystore(), rt, email, password);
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
        email: email.to_owned(),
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

fn served_emails(rt: &tokio::runtime::Runtime, asker: &Signed, email: &str) -> Vec<String> {
    let found = rt
        .block_on(lookup(
            asker.core.api(),
            &asker.id,
            email,
            None,
            Previous::default(),
        ))
        .expect("lookup");
    let inspected: serde_json::Value = thelemail_trust::call(
        Family::Keys,
        &json!({"op": "inspect", "armored": found.public_key_armored}),
    )
    .expect("inspect");
    serde_json::from_value(inspected["emails"].clone()).unwrap_or_default()
}

fn arrived_from(rt: &tokio::runtime::Runtime, who: &Signed, subject: &str) -> String {
    for _ in 0..30 {
        rt.block_on(mirror::backfill(who.core.clone(), who.id.clone()));
        let from = who
            .core
            .mirror()
            .with_conn(&who.id, |conn| {
                conn.query_row(
                    "SELECT b.mime FROM messages m JOIN bodies b ON b.rowid = m.rowid \
                     WHERE m.subject = ?1 AND m.direction <> 'sent' AND b.mime IS NOT NULL",
                    [subject],
                    |r| Ok(String::from_utf8_lossy(&r.get::<_, Vec<u8>>(0)?).into_owned()),
                )
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    e => Err(e.to_string()),
                })
            })
            .expect("query mirror");
        if let Some(mime) = from {
            let head = mime.split("\r\n\r\n").next().unwrap_or_default();
            return head
                .split("\r\n")
                .find_map(|l| l.strip_prefix("From: "))
                .unwrap_or_default()
                .to_owned();
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    panic!("{subject:?} never reached {}", who.email);
}

fn send(
    rt: &tokio::runtime::Runtime,
    from: &Signed,
    to: &Signed,
    email: &str,
    alias: Option<String>,
) -> String {
    let subject = format!("Alias send {}", uuid::Uuid::new_v4().simple());
    let input = ComposeInput {
        to: vec![Party::new("", &to.email)],
        subject: subject.clone(),
        body: "Sent from an alias.".into(),
        from_email: Some(email.to_owned()),
        from_alias_id: alias,
        ..ComposeInput::default()
    };
    let account = SendingAccount {
        account_id: from.id.clone(),
        email: from.email.clone(),
        full_name: None,
    };
    rt.block_on(dispatch_send(
        &from.core,
        &account,
        &input,
        &DispatchOptions::default(),
    ))
    .expect("alias send");
    arrived_from(rt, to, &subject)
}

#[test]
#[ignore = "requires a local backend, a workspace owner and member, a verified custom domain and a devroot build with the local directory key"]
fn aliases_are_created_used_edited_and_removed() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let owner = open(
        &rt,
        &env("THELEMAIL_TEST_EMAIL"),
        &env("THELEMAIL_TEST_PASSWORD"),
    );
    let peer = open(
        &rt,
        &env("THELEMAIL_TEST_PEER_EMAIL"),
        &env("THELEMAIL_TEST_PEER_PASSWORD"),
    );
    let before = view(&rt, &owner);
    assert!(
        before.manage && before.owner && before.can_add,
        "manage {} owner {} add {} plan {:?}",
        before.manage,
        before.owner,
        before.can_add,
        before.plan_code
    );
    let domain = usable_domains(&before.settings.domains)
        .first()
        .map(|d| AliasDomain::Custom {
            id: d.id.clone(),
            domain: d.domain.clone(),
        })
        .expect("a usable custom domain");
    let AliasDomain::Custom { id: domain_id, .. } = &domain else {
        unreachable!()
    };
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..8];

    let personal = rt
        .block_on(manage::create_personal_alias(
            &owner.core,
            &owner.id,
            "Native Alias",
            &format!("na{tag}"),
            domain_id,
            &owner.id,
        ))
        .expect("personal alias");
    let own = view(&rt, &owner).own;
    rt.block_on(uid_sync::sync(
        &owner.core,
        &owner.id,
        uid_sync::personal_emails_primary_first(&own),
    ));
    let mut served = Vec::new();
    for _ in 0..20 {
        served = served_emails(&rt, &peer, &personal.email);
        if served.contains(&personal.email) {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    assert!(served.contains(&personal.email), "served {served:?}");
    assert!(send(&rt, &owner, &peer, &personal.email, None).contains(&personal.email));

    let people: Vec<Person> = [&owner, &peer]
        .iter()
        .map(|who| Person {
            account_id: who.id.clone(),
            email: who.email.clone(),
        })
        .collect();
    let steps = std::sync::Mutex::new(Vec::new());
    let shared = rt
        .block_on(manage::create_shared_alias(
            &owner.core,
            &owner.id,
            "Front Desk",
            &format!("FD{tag}"),
            &domain,
            &people,
            &|s| steps.lock().unwrap().push(s),
        ))
        .expect("shared alias");
    let seen = steps.lock().unwrap().clone();
    assert_eq!(
        seen.iter()
            .filter(|s| matches!(s, manage::AliasStep::Verifying(_)))
            .count(),
        2
    );
    assert_eq!(seen.last(), Some(&manage::AliasStep::Saving));
    let after = view(&rt, &owner);
    let alias = after
        .context
        .shared_aliases
        .iter()
        .find(|a| a.email == shared.email)
        .cloned()
        .expect("shared alias listed");
    assert_eq!(alias.members.len(), 2);
    assert!(
        send(&rt, &owner, &peer, &shared.email, Some(alias.id.clone())).contains(&shared.email)
    );

    let personal_row = after
        .rows()
        .into_iter()
        .find(|r| r.email == personal.email)
        .expect("personal row");
    assert_eq!(personal_row.kind, AddressKind::Alias);
    rt.block_on(manage::rename(
        &owner.core,
        &owner.id,
        &personal_row,
        "Renamed Alias",
    ))
    .expect("rename");
    let shared_row = after
        .rows()
        .into_iter()
        .find(|r| r.email == shared.email)
        .expect("shared row");
    rt.block_on(manage::rename(
        &owner.core,
        &owner.id,
        &shared_row,
        "Front Desk Two",
    ))
    .expect("rename shared");
    let renamed = view(&rt, &owner);
    assert_eq!(
        renamed.row(&personal_row.id).unwrap().title,
        "Renamed Alias"
    );
    assert_eq!(renamed.row(&shared_row.id).unwrap().title, "Front Desk Two");

    let primary = before
        .own
        .iter()
        .find(|a| a.is_primary)
        .expect("primary")
        .id
        .clone();
    rt.block_on(manage::make_primary(
        &owner.core,
        &owner.id,
        &personal_row.id,
    ))
    .expect("make primary");
    assert!(view(&rt, &owner).row(&personal_row.id).unwrap().is_primary);
    rt.block_on(manage::make_primary(&owner.core, &owner.id, &primary))
        .expect("primary back");

    let alone = [people[0].clone()];
    rt.block_on(manage::change_people(
        &owner.core,
        &owner.id,
        &alias,
        &alone,
        &|_| {},
    ))
    .expect("change people");
    let rotated = view(&rt, &owner);
    assert_eq!(rotated.alias(&alias.id).map(|a| a.members.len()), Some(1));

    rt.block_on(manage::set_catch_all(
        &owner.core,
        &owner.id,
        Some(&personal_row.id),
    ))
    .expect("catch-all on");
    let caught = view(&rt, &owner);
    assert_eq!(
        caught
            .settings
            .workspace
            .as_ref()
            .and_then(|w| w.catch_all_address_id.clone()),
        Some(personal_row.id.clone())
    );
    rt.block_on(manage::set_catch_all(&owner.core, &owner.id, None))
        .expect("catch-all off");

    let last = view(&rt, &owner);
    for id in [&personal_row.id, &shared_row.id] {
        let row = last.row(id).expect("row before removal");
        rt.block_on(manage::remove(&owner.core, &owner.id, &row))
            .expect("remove");
    }
    let gone = view(&rt, &owner);
    assert!(gone.row(&personal_row.id).is_none());
    assert!(gone.row(&shared_row.id).is_none());
    assert!(
        gone.settings
            .workspace
            .as_ref()
            .is_some_and(|w| w.catch_all_address_id.is_none())
    );
    rt.block_on(addresses::load(&owner.core, &owner.id));
}
