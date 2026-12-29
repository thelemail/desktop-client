use std::sync::Arc;

use thelemail_api::ApiConfig;
use thelemail_core::api::session::CodeKind;
use thelemail_core::signin::{self, Credentials, Outcome, SignInError, StepUpError};
use thelemail_core::{Core, keystore};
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

fn credentials(password: &str) -> Credentials {
    Credentials {
        email: env("THELEMAIL_TEST_EMAIL"),
        password: Zeroizing::new(password.to_owned()),
        remember: false,
    }
}

async fn sign_in(core: &Arc<Core>, password: &str) -> Result<Outcome, SignInError> {
    let (_stop, cancel) = watch::channel(false);
    signin::sign_in(core, &credentials(password), None, cancel, &|_| {}).await
}

fn unlocked(core: &Core, account_id: &str) -> bool {
    keystore::status(core)
        .accounts
        .iter()
        .any(|a| a.account_id == account_id && a.unlocked)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a local backend and a dev account without two-factor"]
async fn a_dev_account_signs_in_and_steps_up() {
    let core = core();
    assert_eq!(
        sign_in(&core, "certainly not the password").await.err(),
        Some(SignInError::WrongCredentials)
    );
    let password = env("THELEMAIL_TEST_PASSWORD");
    let Ok(Outcome::SignedIn(signed)) = sign_in(&core, &password).await else {
        panic!("the dev account must sign in");
    };
    assert!(unlocked(&core, &signed.account_id));
    assert!(core.auth().has_token(&signed.account_id));
    assert_eq!(
        signed.email.to_lowercase(),
        env("THELEMAIL_TEST_EMAIL").to_lowercase()
    );
    let wrong = Zeroizing::new("certainly not the password".to_owned());
    assert_eq!(
        signin::step_up(&core, &signed.account_id, &wrong, None).await,
        Err(StepUpError::Password)
    );
    let right = Zeroizing::new(password);
    assert_eq!(
        signin::step_up(&core, &signed.account_id, &right, None).await,
        Ok(())
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a local backend, a dev account with an authenticator and a fresh code"]
async fn a_dev_account_with_an_authenticator_signs_in() {
    let core = core();
    let password = env("THELEMAIL_TEST_PASSWORD");
    let Ok(Outcome::TwoFactor(mut pending)) = sign_in(&core, &password).await else {
        panic!("the dev account must ask for a second factor");
    };
    assert_eq!(
        signin::verify_two_factor(&mut pending, CodeKind::Totp, "000000")
            .await
            .err(),
        Some(SignInError::CodeRejected)
    );
    let code = env("THELEMAIL_TEST_TOTP");
    let Ok(Outcome::SignedIn(signed)) =
        signin::verify_two_factor(&mut pending, CodeKind::Totp, &code).await
    else {
        panic!("the code must sign in");
    };
    assert!(unlocked(&core, &signed.account_id));
}
