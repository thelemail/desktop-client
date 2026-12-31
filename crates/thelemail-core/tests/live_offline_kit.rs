use std::sync::Arc;

use thelemail_api::ApiConfig;
use thelemail_core::Core;
use thelemail_core::api::recovery_kits::Phase;
use thelemail_core::recovery::{offline, phrase};
use thelemail_core::signin::{self, Credentials, Outcome};
use thelemail_keystore::{export_recovery_kit, open_recovery_kit};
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
#[ignore = "requires a local backend, a dev account without two-factor and a devroot build with the local directory key; replaces its offline kit"]
async fn a_saved_kit_is_checked_and_opens_without_the_server() {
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

    assert!(
        offline::ready(&core, account_id)
            .await
            .expect("the account head is in place")
    );
    let kit = offline::prepare(&core, account_id)
        .await
        .expect("a kit is made");
    assert_eq!(kit.words().len(), phrase::WORDS);
    let file = offline::store(&core, &kit)
        .await
        .expect("the kit is stored");
    offline::enroll(&core, account_id, &file.stored.kit_id, &kit.phrase())
        .await
        .expect("the words are enrolled");
    let phase = || async {
        offline::status(&core, account_id)
            .await
            .expect("status")
            .phase(true)
    };
    assert_eq!(phase().await, Phase::Unchecked);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(file.name());
    std::fs::write(&path, &file.bytes[..file.bytes.len() / 2]).unwrap();
    offline::confirm_saved(&core, account_id, &file.stored, &path)
        .await
        .expect_err("half a file is refused");
    assert_eq!(phase().await, Phase::Unchecked);

    let latest = offline::latest(&core, account_id).await.expect("download");
    assert_eq!(latest.bytes, file.bytes);
    std::fs::write(&path, &latest.bytes).unwrap();
    offline::confirm_saved(&core, account_id, &latest.stored, &path)
        .await
        .expect("the saved file is complete");
    assert_eq!(phase().await, Phase::Checked);

    let saved = offline::read_file(&path).await.unwrap();
    let opened = open_recovery_kit(saved.clone(), kit.phrase())
        .await
        .expect("the words open the file");
    assert_eq!(&opened.account_id, account_id);
    assert!(opened.private_keys() > 0);
    let keys = export_recovery_kit(
        saved,
        kit.phrase(),
        Zeroizing::new("a long passphrase".to_owned()),
    )
    .await
    .expect("the keys are exported");
    assert_eq!(
        keys.matches("BEGIN PGP PRIVATE KEY BLOCK").count(),
        opened.private_keys()
    );
    if let Ok(dir) = std::env::var("THELEMAIL_TEST_KIT_DIR") {
        std::fs::write(format!("{dir}/desktop-kit.json"), &latest.bytes).unwrap();
        std::fs::write(format!("{dir}/desktop-words"), kit.phrase().as_bytes()).unwrap();
    }
}
