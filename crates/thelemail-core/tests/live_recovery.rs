use std::sync::Arc;

use thelemail_api::ApiConfig;
use thelemail_core::Core;
use thelemail_core::recovery::{self, Outcome as Recovered, phrase};
use thelemail_core::signin::{self, Credentials, Outcome};
use tokio::sync::watch;
use zeroize::Zeroizing;

fn core() -> Arc<Core> {
    let api =
        std::env::var("THELEMAIL_TEST_API").unwrap_or_else(|_| "http://localhost:8180".to_owned());
    let core = Core::new(ApiConfig {
        api_base: url::Url::parse(&api).expect("url"),
        submission_base: url::Url::parse("http://localhost:8181").expect("url"),
        web_origin: "http://localhost:5175".to_owned(),
        log_base: "http://127.0.0.1:9/".parse().unwrap(),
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
async fn a_saved_phrase_recovers_the_account() {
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
    let setup = recovery::setup_start(&core, &signed.account_id)
        .await
        .expect("a phrase is generated");
    assert!(phrase::is_valid(&setup.phrase(), phrase::WORDS));
    recovery::setup_commit(&core, &setup)
        .await
        .expect("the phrase is saved");

    let (_stop, cancel) = watch::channel(false);
    let Ok(Recovered::Unlocked(ready)) =
        recovery::verify_phrase(&core, &credentials.email, &setup.phrase(), cancel).await
    else {
        panic!("the saved phrase must unlock");
    };
    recovery::reset_password(ready, &credentials.password)
        .await
        .expect("the password is reset");

    let (_stop, cancel) = watch::channel(false);
    assert!(matches!(
        signin::sign_in(&core, &credentials, None, cancel, &|_| {}).await,
        Ok(Outcome::SignedIn(_))
    ));
}
