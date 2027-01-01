use super::*;
use crate::migration_server::{Behaviour, Opened, opened};
use crate::passkeys::tests::{Act, Key};

pub(crate) async fn enrolled() -> Opened {
    let o = opened(Behaviour::default()).await;
    let key = Key::new(&o.account_id);
    enrol(&o, &key).await.expect("enrolled");
    o
}

async fn enrol(o: &Opened, key: &Key) -> Result<PasskeyStep, PasskeyError> {
    let mut enrolment = start_enrolment(&o.core, &o.account_id)
        .await
        .expect("start");
    loop {
        match enrolment.advance(key, "Laptop").await? {
            PasskeyStep::Done => return Ok(PasskeyStep::Done),
            _ => continue,
        }
    }
}

fn hits(o: &Opened, end: &str) -> usize {
    let requests = o.stub.requests();
    requests.iter().filter(|s| s.path.ends_with(end)).count()
}

#[tokio::test]
async fn a_passkey_is_added_after_it_has_opened_the_staged_wrapper() {
    let o = opened(Behaviour::default()).await;
    let key = Key::new(&o.account_id);
    assert_eq!(enrol(&o, &key).await, Ok(PasskeyStep::Done));
    assert!(o.server.passkey_active());
    assert_eq!(key.prompts(), 2);
    let head = o.server.head();
    assert_eq!(head["slotDescriptorHashes"].as_array().unwrap().len(), 2);
    assert_eq!(head["authEpoch"], 1);
    assert_eq!(o.core.passkeys().latest(Some(&o.account_id)), Some([9; 32]));
    assert!(o.core.credentials().read(&o.account_id).is_none());
    productkeys::require_confirmed(&o.core, &o.account_id)
        .await
        .expect("the new head reads back");
}

#[tokio::test]
async fn a_device_without_a_secret_at_creation_is_asked_once_more() {
    let o = opened(Behaviour::default()).await;
    let key = Key::new(&o.account_id).acts(&[Act::NoSecret]);
    assert_eq!(enrol(&o, &key).await, Ok(PasskeyStep::Done));
    assert_eq!(key.prompts(), 3);
}

#[tokio::test]
async fn a_passkey_that_cannot_unlock_leaves_nothing_behind() {
    for script in [
        &[Act::Refuse][..],
        &[Act::NoSecret, Act::NoSecret],
        &[Act::Answer, Act::NoSecret],
    ] {
        let o = opened(Behaviour::default()).await;
        let key = Key::new(&o.account_id).acts(script);
        assert_eq!(enrol(&o, &key).await, Err(PasskeyError::CannotUnlock));
        assert_eq!(o.server.migration_state(), "abandoned", "{script:?}");
        assert!(!o.server.passkey_active());
        assert_eq!(hits(&o, "/cancel"), 1);
        assert_eq!(o.core.passkeys().latest(None), None);
    }
}

#[tokio::test]
async fn a_changed_secret_or_staged_wrapper_is_never_activated() {
    for (script, corrupt) in [
        (&[Act::Answer, Act::WrongSecret][..], None),
        (&[], Some("wrapper")),
        (&[], Some("head")),
        (&[], Some("headMac")),
    ] {
        let o = opened(Behaviour {
            corrupt,
            ..Behaviour::default()
        })
        .await;
        let key = Key::new(&o.account_id).acts(script);
        assert_eq!(
            enrol(&o, &key).await,
            Err(PasskeyError::Change(ChangeError::Rejected)),
            "{corrupt:?}"
        );
        assert_eq!(hits(&o, "/activate"), 0);
        assert!(!o.server.passkey_active());
    }
}

#[tokio::test]
async fn a_dismissed_prompt_can_be_repeated() {
    let o = opened(Behaviour::default()).await;
    let key = Key::new(&o.account_id).acts(&[Act::Cancel, Act::Answer, Act::Cancel]);
    let mut enrolment = start_enrolment(&o.core, &o.account_id)
        .await
        .expect("start");
    let dismissed = Err(PasskeyError::Prompt(Error::Cancelled));
    assert_eq!(enrolment.advance(&key, "Laptop").await, dismissed);
    assert_eq!(enrolment.next(), PasskeyStep::Create);
    assert_eq!(
        enrolment.advance(&key, "Laptop").await,
        Ok(PasskeyStep::Confirm)
    );
    assert_eq!(enrolment.advance(&key, "Laptop").await, dismissed);
    assert_eq!(
        enrolment.advance(&key, "Laptop").await,
        Ok(PasskeyStep::Done)
    );
    assert_eq!(hits(&o, "/cancel"), 0);
}

#[tokio::test]
async fn walking_away_cancels_the_enrolment() {
    let o = opened(Behaviour::default()).await;
    let enrolment = start_enrolment(&o.core, &o.account_id)
        .await
        .expect("start");
    enrolment.abandon().await;
    assert_eq!(o.server.migration_state(), "abandoned");
}

#[tokio::test]
async fn a_removed_passkey_leaves_the_head() {
    let o = enrolled().await;
    remove(&o.core, &o.account_id, "one")
        .await
        .expect("removed");
    assert!(!o.server.passkey_active());
    let head = o.server.head();
    assert_eq!(head["slotDescriptorHashes"].as_array().unwrap().len(), 1);
    productkeys::require_confirmed(&o.core, &o.account_id)
        .await
        .expect("the new head reads back");
}

#[tokio::test]
async fn the_server_cannot_swap_the_passkey_to_remove() {
    let o = enrolled().await;
    o.server.behave(|b| b.wrong_passkey = true);
    assert_eq!(
        remove(&o.core, &o.account_id, "one").await,
        Err(ChangeError::Rejected)
    );
    assert_eq!(o.server.migration_state(), "abandoned");
    assert!(o.server.passkey_active());
}
