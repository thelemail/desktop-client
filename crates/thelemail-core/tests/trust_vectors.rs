use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;
use thelemail_core::trust::{Channel, Signature, TrustFacts, TrustTier, derive, official_facts};
use thelemail_i18n::{Locale, set_locale};

const TIERS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/trust/tiers.json"
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfficialInput {
    sender_address: String,
    channel: Channel,
    #[serde(default)]
    signature: Option<Signature>,
    #[serde(default)]
    signed_mime: Option<String>,
}

#[derive(Deserialize)]
struct Case {
    locale: String,
    name: String,
    facts: Value,
    #[serde(default)]
    official: Option<OfficialInput>,
    trust: Value,
}

#[derive(Deserialize)]
struct File {
    cases: Vec<Case>,
}

fn cases() -> Vec<Case> {
    let file: File = serde_json::from_slice(&std::fs::read(TIERS).expect("tiers")).expect("json");
    file.cases
}

#[test]
fn every_tier_matches_the_web() {
    let cases = cases();
    assert_eq!(cases.len(), 416);
    let mut tiers = BTreeSet::new();
    for case in &cases {
        let locale = Locale::parse(&case.locale).expect("locale");
        set_locale(locale);
        let facts: TrustFacts = serde_json::from_value(case.facts.clone())
            .unwrap_or_else(|e| panic!("{} facts: {e}", case.name));
        if let Some(input) = &case.official {
            let got = official_facts(
                &input.sender_address,
                input.channel,
                input.signature.as_ref(),
                input.signed_mime.as_deref(),
            );
            assert_eq!(Some(got), facts.official, "{} official facts", case.name);
        }
        let trust = derive(&facts);
        tiers.insert(trust.tier.as_str());
        let got = serde_json::to_value(&trust).expect("serialize");
        assert_eq!(got, case.trust, "{} [{}]", case.name, case.locale);
    }
    let all: BTreeSet<_> = TrustTier::ALL.iter().map(|t| t.as_str()).collect();
    assert_eq!(tiers, all, "every tier is covered");
    set_locale(Locale::En);
}
