use std::sync::Arc;

use thelemail_api::ApiConfig;
use thelemail_core::Core;
use thelemail_core::recovery::{self, Outcome as Recovered, RecoveryError, offline, phrase};
use thelemail_core::signin::{self, Credentials, Outcome};
use tokio::sync::watch;
use zeroize::Zeroizing;

fn core() -> Arc<Core> {
    let api =
        std::env::var("THELEMAIL_TEST_API").unwrap_or_else(|_| "http://localhost:8180".to_owned());
    let log =
        std::env::var("THELEMAIL_TEST_LOG").unwrap_or_else(|_| "http://localhost:8091".to_owned());
    let core = Core::new(ApiConfig {
        api_base: url::Url::parse(&api).expect("url"),
        submission_base: url::Url::parse("http://localhost:8181").expect("url"),
        web_origin: "http://localhost:5175".to_owned(),
        log_base: url::Url::parse(&log).expect("url"),
    })
    .expect("core");
    core.start();
    core
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name}"))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a local backend and a dev account without two-factor; leaves it with no phrase"]
async fn a_saved_kit_recovers_the_account() {
    let core = core();
    let credentials = Credentials {
        email: env("THELEMAIL_TEST_EMAIL"),
        password: Zeroizing::new(env("THELEMAIL_TEST_PASSWORD")),
        remember: false,
    };
    let (_stop, cancel) = watch::channel(false);
    let Ok(Outcome::SignedIn(signed)) =
        signin::sign_in(&core, &credentials, None, cancel, &|_| {}).await
    else {
        panic!("the dev account must sign in");
    };
    let account_id = &signed.account_id;
    let kit = offline::prepare(&core, account_id)
        .await
        .expect("a kit is made");
    let words = kit.phrase();
    assert!(phrase::is_valid(&words, phrase::WORDS));
    let file = offline::store(&core, &kit)
        .await
        .expect("the kit is stored");
    offline::enroll(&core, account_id, &file.stored.kit_id, &words)
        .await
        .expect("the words are enrolled");
    assert!(
        offline::status(&core, account_id)
            .await
            .expect("status")
            .online
    );

    let fresh = self::core();
    let (_stop, cancel) = watch::channel(false);
    let Ok(Recovered::Unlocked(ready)) =
        recovery::verify_phrase(&fresh, &credentials.email, &words, cancel).await
    else {
        panic!("the saved words must unlock");
    };
    recovery::reset_password(ready, &credentials.password, &|_| {})
        .await
        .expect("the password is reset");
    let (_stop, cancel) = watch::channel(false);
    assert_eq!(
        recovery::verify_phrase(&fresh, &credentials.email, &words, cancel)
            .await
            .err(),
        Some(RecoveryError::WrongPhrase)
    );

    let (_stop, cancel) = watch::channel(false);
    assert!(matches!(
        signin::sign_in(&core, &credentials, None, cancel, &|_| {}).await,
        Ok(Outcome::SignedIn(_))
    ));
}
