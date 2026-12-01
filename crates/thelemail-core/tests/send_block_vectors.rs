use serde::Deserialize;
use serde_json::Value;
use thelemail_core::api::external_keys::ExternalKeyTrust;
use thelemail_core::directory::codes::{Details, DirectoryCode, Refusal};
use thelemail_core::recipient::canonical;
use thelemail_core::trust::RecipientBlock;
use thelemail_i18n::{Locale, set_locale};

const VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/trust/send-block.json"
);

#[derive(Deserialize)]
struct Outcome {
    code: String,
    inner: Option<String>,
    payload: Value,
}

#[derive(Deserialize)]
struct DirectoryCase {
    locale: String,
    name: String,
    address: String,
    code: Option<String>,
    details: Option<Details>,
    shared: bool,
    result: Outcome,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Trust {
    fingerprint: String,
    #[serde(default)]
    previous_fingerprint: Option<String>,
    #[serde(default)]
    previous_first_seen_at: Option<String>,
}

#[derive(Deserialize)]
struct ExternalCase {
    locale: String,
    name: String,
    address: String,
    trust: Trust,
    payload: Value,
}

#[derive(Deserialize)]
struct File {
    signer: String,
    directory: Vec<DirectoryCase>,
    external: Vec<ExternalCase>,
}

fn file() -> File {
    serde_json::from_slice(&std::fs::read(VECTORS).expect("vectors")).expect("json")
}

#[test]
fn recipient_blocks_match_the_web() {
    let file = file();
    assert_eq!(file.directory.len(), 228);
    assert_eq!(file.external.len(), 12);
    for case in &file.directory {
        set_locale(Locale::parse(&case.locale).expect("locale"));
        let requested = canonical(&case.address);
        let block = match &case.code {
            Some(code) => {
                let code = DirectoryCode::parse(code).expect("code");
                let mut refusal = Refusal::new(code, case.details.clone().unwrap_or_default());
                refusal.shared = case.shared;
                RecipientBlock::refused(&refusal, &requested, &file.signer)
            }
            None => RecipientBlock::unverified(&requested, &file.signer),
        };
        let got = serde_json::to_value(&block).expect("serialize");
        assert_eq!(got, case.result.payload, "{} {}", case.locale, case.name);
        let tofu = matches!(block, RecipientBlock::KeyChange(_));
        assert_eq!(
            tofu,
            case.result.code == "tofu",
            "{} {}",
            case.locale,
            case.name
        );
        if let RecipientBlock::Directory(fail) = &block {
            assert_eq!(
                fail.code(),
                case.result.inner.as_deref().unwrap_or("unknown"),
                "{}",
                case.name
            );
        }
    }
    for case in &file.external {
        set_locale(Locale::parse(&case.locale).expect("locale"));
        let trust = ExternalKeyTrust {
            fingerprint: case.trust.fingerprint.clone(),
            previous_fingerprint: case.trust.previous_fingerprint.clone(),
            previous_first_seen_at: case.trust.previous_first_seen_at.clone(),
            ..ExternalKeyTrust::default()
        };
        let got = serde_json::to_value(RecipientBlock::external(&case.address, &trust))
            .expect("serialize");
        assert_eq!(got, case.payload, "{} {}", case.locale, case.name);
    }
}
