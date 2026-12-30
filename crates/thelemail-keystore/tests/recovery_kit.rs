use serde_json::Value;
use thelemail_keystore::{export_recovery_kit, open_recovery_kit};
use zeroize::Zeroizing;

fn cases() -> Vec<Value> {
    let raw = include_str!("../../../fixtures/recovery/recovery-kit-v2.json");
    let mut vectors: Value = serde_json::from_str(raw).expect("vectors");
    match vectors["open"].take() {
        Value::Array(cases) => cases,
        other => panic!("cases: {other}"),
    }
}

fn text(case: &Value, field: &str) -> String {
    case[field].as_str().expect(field).to_owned()
}

#[tokio::test]
async fn every_shared_package_opens_or_is_refused_alike() {
    let (mut opened, mut refused) = (0, 0);
    for case in cases() {
        let name = text(&case, "name");
        let phrase = Zeroizing::new(text(&case, "phrase"));
        let result = open_recovery_kit(text(&case, "package").into_bytes(), phrase).await;
        match case.get("error").and_then(Value::as_str) {
            Some(code) => {
                let err = result.expect_err(&name);
                assert_eq!(err.code(), Some(code), "{name}");
                refused += 1;
            }
            None => {
                let contents = result.unwrap_or_else(|err| panic!("{name}: {err}"));
                let want = &case["result"];
                assert_eq!(contents.kit_id, want["kitId"], "{name}");
                assert_eq!(contents.account_id, want["accountId"], "{name}");
                assert_eq!(contents.snapshot_revision, want["snapshotRevision"]);
                assert!(contents.private_keys() > 0, "{name}");
                opened += 1;
            }
        }
    }
    assert!(
        opened >= 3 && refused >= 30,
        "{opened} opened, {refused} refused"
    );
}

#[tokio::test]
async fn exported_keys_need_a_long_passphrase() {
    let case = cases().into_iter().next().expect("case");
    let package = text(&case, "package").into_bytes();
    let phrase = Zeroizing::new(text(&case, "phrase"));
    let export = |passphrase: &str| {
        export_recovery_kit(
            package.clone(),
            phrase.clone(),
            Zeroizing::new(passphrase.to_owned()),
        )
    };
    let err = export("too short").await.expect_err("short passphrase");
    assert_eq!(err.code(), Some("passphrase"));
    let keys = export("long enough for this").await.expect("keys");
    assert!(keys.starts_with("-----BEGIN PGP PRIVATE KEY BLOCK-----"));
}
