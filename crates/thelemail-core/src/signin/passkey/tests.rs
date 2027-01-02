use super::*;
use crate::credential_migration::passkey::tests::enrolled;
use crate::migration_server::Opened;
use crate::passkeys::tests::{Act, Key};
use crate::session::refresh_cookie_name;

async fn signed_out() -> Opened {
    let o = enrolled().await;
    o.core.keystore().clear(&o.account_id);
    o.core.auth().forget(&o.account_id);
    o
}

fn request() -> PasskeyRequest<'static> {
    PasskeyRequest {
        email: None,
        expect: None,
        remember: false,
    }
}

fn idle() -> watch::Receiver<bool> {
    watch::channel(false).1
}

async fn run(o: &Opened, key: &Key) -> Result<PasskeyOutcome, PasskeySignInError> {
    sign_in(&o.core, request(), key, idle()).await
}

fn unlocked(o: &Opened) -> bool {
    crate::keystore::holds(&o.core, &o.account_id)
}

fn cookie(o: &Opened) -> Option<String> {
    let name = refresh_cookie_name(&o.account_id);
    let cookies = o.core.net().export_cookies();
    cookies
        .into_iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v)
}

fn assert_out(o: &Opened) {
    assert!(!unlocked(o));
    assert!(!o.core.auth().has_token(&o.account_id));
    assert!(!o.core.auth().dpop().holds(&o.account_id));
    assert_eq!(cookie(o), None);
    assert!(o.core.accounts().by_id(&o.account_id).is_none());
}

#[tokio::test]
async fn a_known_passkey_opens_the_mail_with_one_prompt() {
    let o = signed_out().await;
    let key = Key::new(&o.account_id);
    let Ok(PasskeyOutcome::SignedIn(signed)) = run(&o, &key).await else {
        panic!("expected a signed-in outcome");
    };
    assert_eq!(signed.account_id, o.account_id);
    assert_eq!(signed.email, "nora@thelemail.test");
    assert_eq!(key.inputs(), [Some([9; 32])]);
    assert!(unlocked(&o));
    assert_eq!(cookie(&o).as_deref(), Some("rt-passkey"));
    let complete = crate::signin::tests::last(&o.stub, "/v1/auth/passkey/complete");
    let me = crate::signin::tests::last(&o.stub, "/v1/me");
    let bound = complete.proof().expect("login proof").0["jwk"].clone();
    assert_eq!(me.proof().expect("resource proof").0["jwk"], bound);
}

#[tokio::test]
async fn a_new_device_asks_twice_the_first_time() {
    let o = signed_out().await;
    o.core.passkeys().forget(&o.account_id);
    let key = Key::new(&o.account_id);
    assert!(matches!(
        run(&o, &key).await,
        Ok(PasskeyOutcome::SignedIn(_))
    ));
    assert_eq!(key.inputs(), [None, Some([9; 32])]);
    assert_eq!(o.core.passkeys().latest(None), Some([9; 32]));
}

#[tokio::test]
async fn a_dismissed_second_prompt_waits_without_signing_in() {
    let o = signed_out().await;
    o.core.passkeys().forget(&o.account_id);
    let key = Key::new(&o.account_id).acts(&[Act::Answer, Act::Cancel, Act::Cancel]);
    let Ok(PasskeyOutcome::Again(pending)) = run(&o, &key).await else {
        panic!("expected a second prompt");
    };
    assert!(!o.core.auth().has_token(&o.account_id));
    let Err((PasskeySignInError::Prompt(Error::Cancelled), Some(pending))) =
        pending.confirm(&key).await
    else {
        panic!("expected the prompt to stay open");
    };
    assert!(pending.confirm(&key).await.is_ok());
    assert!(unlocked(&o));
}

#[tokio::test]
async fn leaving_the_second_prompt_ends_the_session() {
    let o = signed_out().await;
    o.core.passkeys().forget(&o.account_id);
    let key = Key::new(&o.account_id).acts(&[Act::Answer, Act::Cancel]);
    let Ok(PasskeyOutcome::Again(pending)) = run(&o, &key).await else {
        panic!("expected a second prompt");
    };
    pending.abandon().await;
    let logout = crate::signin::tests::last(&o.stub, "/v1/auth/logout");
    assert_eq!(logout.header("x-csrf-token"), Some("passkey-csrf"));
    assert!(
        logout
            .header("cookie")
            .unwrap_or_default()
            .contains("rt-passkey")
    );
    assert_out(&o);
}

#[tokio::test]
async fn a_passkey_that_does_not_open_the_vault_leaves_no_session() {
    let wrong = [Act::WrongSecret];
    let none = [Act::Answer, Act::NoSecret];
    for (script, known) in [(&wrong[..], true), (&none[..], false)] {
        let o = signed_out().await;
        if !known {
            o.core.passkeys().forget(&o.account_id);
        }
        let key = Key::new(&o.account_id).acts(script);
        assert_eq!(
            run(&o, &key).await.err(),
            Some(SignInError::UnlockFailed.into())
        );
        assert_eq!(o.stub.hits("/v1/auth/logout"), 1);
        assert_out(&o);
    }
}

#[tokio::test]
async fn a_failed_unlock_keeps_the_session_that_was_open() {
    let o = enrolled().await;
    let name = refresh_cookie_name(&o.account_id);
    o.core.net().import_cookie(&name, "rt-before").unwrap();
    o.core.accounts().add(&o.account_id, "nora@thelemail.test");
    let key = Key::new(&o.account_id).acts(&[Act::WrongSecret]);
    assert!(run(&o, &key).await.is_err());
    assert_eq!(cookie(&o).as_deref(), Some("rt-before"));
    assert!(o.core.auth().has_token(&o.account_id));
    assert!(unlocked(&o));
}

#[tokio::test]
async fn a_refused_passkey_is_forgotten_and_signs_nobody_in() {
    let o = signed_out().await;
    o.server.refuse((
        "/passkey/complete",
        "401 Unauthorized",
        "invalid_credentials",
    ));
    let key = Key::new(&o.account_id);
    assert_eq!(
        run(&o, &key).await.err(),
        Some(SignInError::WrongCredentials.into())
    );
    assert_eq!(o.core.passkeys().latest(None), None);
    assert_out(&o);
}

#[tokio::test]
async fn another_account_or_a_cancelled_screen_never_reaches_completion() {
    let o = signed_out().await;
    let key = Key::new(&o.account_id);
    let other = PasskeyRequest {
        expect: Some(crate::stub::ACCOUNT),
        ..request()
    };
    assert_eq!(
        sign_in(&o.core, other, &key, idle()).await.err(),
        Some(SignInError::AccountMismatch.into())
    );
    let gone = watch::channel(true).1;
    assert_eq!(
        sign_in(&o.core, request(), &key, gone).await.err(),
        Some(SignInError::Cancelled.into())
    );
    assert_eq!(o.stub.hits("/v1/auth/passkey/complete"), 0);
}
