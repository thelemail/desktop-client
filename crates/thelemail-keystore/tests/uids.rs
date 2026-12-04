mod support;

use serde_json::{Value, json};
use support::*;
use thelemail_keystore::*;
use thelemail_trust::Family;

struct Fixture {
    account_id: String,
    pass: Pass,
    key: Key,
    introduced: String,
    unrelated: String,
}

fn fixture() -> Fixture {
    let raw = include_str!("../../../fixtures/keyhistory/introduced.json");
    let f: Value = serde_json::from_str(raw).unwrap();
    let text = |k: &str| f[k].as_str().unwrap().to_owned();
    Fixture {
        account_id: text("accountId"),
        pass: Pass(text("passphrase")),
        key: Key {
            fingerprint_hex: text("fingerprint"),
            encrypted_private_key_armored: text("encryptedPrivateKey"),
            public_key_armored: text("publicKey"),
        },
        introduced: text("introduced"),
        unrelated: text("unrelated"),
    }
}

fn inspect(armored: &str) -> Value {
    thelemail_trust::call(Family::Keys, &json!({"op": "inspect", "armored": armored})).unwrap()
}

fn reformat(
    ks: &Keystore,
    f: &Fixture,
    emails: &[&str],
    events: &[&str],
) -> ReformatKeyWithUidsResponse {
    ks.reformat_key_with_uids(ReformatKeyWithUidsArgs {
        account_id: f.account_id.clone(),
        scope: "external".into(),
        emails: emails.iter().map(|e| (*e).to_owned()).collect(),
        history_events: events.iter().map(|e| (*e).to_owned()).collect(),
    })
}

#[test]
fn a_new_address_becomes_a_user_id_on_the_same_key_and_history_must_hold_it() {
    let f = fixture();
    let ks = Keystore::new();
    open_with_passphrase(&ks, &f.account_id, &f.pass, &f.key, 1);
    let emails = ["orla@thelemail.test", "hello@abbaye.test"];

    let ReformatKeyWithUidsResponse::Rebuilt {
        public_key_armored,
        encrypted_private_key,
    } = reformat(&ks, &f, &emails, &[&f.introduced])
    else {
        panic!("the key was not rebuilt");
    };
    let public = inspect(&public_key_armored);
    assert_eq!(public["fingerprint"], f.key.fingerprint_hex.as_str());
    assert_eq!(public["emails"], json!(emails));
    let private = inspect(&encrypted_private_key);
    assert_eq!(private["fingerprint"], f.key.fingerprint_hex.as_str());
    assert_eq!(private["private"], true);

    assert_eq!(
        reformat(&ks, &f, &emails, &[&f.introduced]),
        ReformatKeyWithUidsResponse::Unchanged
    );
    let ReformatKeyWithUidsResponse::Rebuilt {
        public_key_armored, ..
    } = reformat(&ks, &f, &emails[..1], &[&f.introduced])
    else {
        panic!("a removed address was kept");
    };
    assert_eq!(inspect(&public_key_armored)["emails"], json!(&emails[..1]));

    assert_eq!(
        reformat(
            &ks,
            &f,
            &["orla@thelemail.test", "x@abbaye.test"],
            &[&f.unrelated]
        ),
        ReformatKeyWithUidsResponse::Err("unknown")
    );
    assert_eq!(
        reformat(&ks, &f, &["orla@thelemail.test"], &[]),
        ReformatKeyWithUidsResponse::Err("no_history")
    );
    assert_eq!(
        reformat(&ks, &f, &[" "], &[&f.introduced]),
        ReformatKeyWithUidsResponse::Err("no_emails")
    );
}

#[test]
fn a_locked_vault_is_not_rebuilt() {
    let f = Fixture {
        account_id: new_account_id(),
        ..fixture()
    };
    let ks = Keystore::new();
    assert_eq!(
        reformat(&ks, &f, &["orla@thelemail.test"], &[&f.introduced]),
        ReformatKeyWithUidsResponse::Err("locked")
    );
}
