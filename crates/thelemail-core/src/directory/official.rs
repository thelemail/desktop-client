use std::collections::HashSet;
use std::sync::OnceLock;

use serde::Deserialize;

use super::roots::{js_trim, official_sender_policy};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficialSender {
    pub addresses: HashSet<String>,
    pub keys: Vec<String>,
    pub fingerprints: HashSet<String>,
    pub display_name: String,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError {
    #[error("official sender policy is not valid JSON")]
    Json,
    #[error("official sender policy: addresses must be lowercase email addresses")]
    Addresses,
    #[error("official sender policy: keys must be armored public keys")]
    Keys,
    #[error("official sender policy: one lowercase hex fingerprint is required per key")]
    Fingerprints,
    #[error("official sender policy: displayName is missing or empty")]
    DisplayName,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    addresses: Vec<String>,
    keys: Vec<String>,
    fingerprints: Vec<String>,
    display_name: String,
}

fn lowercase_hex(value: &str) -> bool {
    value.len() >= 32
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl OfficialSender {
    pub fn parse(text: &str) -> Result<Self, PolicyError> {
        let raw: Raw = serde_json::from_str(text).map_err(|_| PolicyError::Json)?;
        if raw.addresses.is_empty()
            || raw
                .addresses
                .iter()
                .any(|a| *a != a.to_lowercase() || !a.contains('@'))
        {
            return Err(PolicyError::Addresses);
        }
        if raw.keys.is_empty() || raw.keys.iter().any(String::is_empty) {
            return Err(PolicyError::Keys);
        }
        if raw.fingerprints.len() != raw.keys.len()
            || !raw.fingerprints.iter().all(|f| lowercase_hex(f))
        {
            return Err(PolicyError::Fingerprints);
        }
        if raw.display_name.is_empty() {
            return Err(PolicyError::DisplayName);
        }
        Ok(Self {
            addresses: raw.addresses.into_iter().collect(),
            keys: raw.keys,
            fingerprints: raw.fingerprints.into_iter().collect(),
            display_name: raw.display_name,
        })
    }

    pub fn embedded() -> Option<&'static Self> {
        static POLICY: OnceLock<Option<OfficialSender>> = OnceLock::new();
        POLICY
            .get_or_init(|| Self::parse(official_sender_policy()).ok())
            .as_ref()
    }

    pub fn is_official_address(&self, address: &str) -> bool {
        self.addresses.contains(&js_trim(address).to_lowercase())
    }

    pub fn is_official_fingerprint(&self, fingerprint: Option<&str>) -> bool {
        fingerprint.is_some_and(|f| {
            !f.is_empty() && self.fingerprints.contains(&js_trim(f).to_lowercase())
        })
    }
}

pub fn is_official_address(address: &str) -> bool {
    OfficialSender::embedded().is_some_and(|p| p.is_official_address(address))
}

pub fn is_official_fingerprint(fingerprint: Option<&str>) -> bool {
    OfficialSender::embedded().is_some_and(|p| p.is_official_fingerprint(fingerprint))
}

pub fn official_keys() -> &'static [String] {
    OfficialSender::embedded().map_or(&[], |p| p.keys.as_slice())
}

pub fn official_display_name() -> Option<&'static str> {
    OfficialSender::embedded().map(|p| p.display_name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_policy_parses_and_names_each_key_by_its_fingerprint() {
        let policy = OfficialSender::embedded().expect("embedded policy");
        assert!(!policy.addresses.is_empty());
        for key in &policy.keys {
            let info = thelemail_trust::verify::inspect(key).expect("official key");
            assert!(!info.private);
            assert!(
                policy
                    .fingerprints
                    .contains(&info.fingerprint.to_lowercase())
            );
        }
    }

    #[test]
    fn addresses_and_fingerprints_match_after_trimming_and_case_folding() {
        let policy = OfficialSender::parse(
            r#"{"addresses":["no-reply@thel.email"],"keys":["k"],"fingerprints":["0123456789abcdef0123456789abcdef"],"displayName":"Thelemail"}"#,
        )
        .expect("policy");
        assert!(policy.is_official_address("  No-Reply@Thel.Email\u{feff}"));
        assert!(!policy.is_official_address("no-reply@thel.email.evil"));
        assert!(policy.is_official_fingerprint(Some(" 0123456789ABCDEF0123456789ABCDEF ")));
        assert!(!policy.is_official_fingerprint(None));
        assert!(!policy.is_official_fingerprint(Some("")));
    }

    #[test]
    fn a_policy_that_breaks_a_rule_is_refused() {
        let base = |a: &str, k: &str, f: &str, d: &str| {
            format!(r#"{{"addresses":{a},"keys":{k},"fingerprints":{f},"displayName":{d}}}"#)
        };
        let fp = r#"["0123456789abcdef0123456789abcdef"]"#;
        let cases = [
            (base("[]", r#"["k"]"#, fp, r#""T""#), PolicyError::Addresses),
            (
                base(r#"["No@x.y"]"#, r#"["k"]"#, fp, r#""T""#),
                PolicyError::Addresses,
            ),
            (
                base(r#"["nobody"]"#, r#"["k"]"#, fp, r#""T""#),
                PolicyError::Addresses,
            ),
            (
                base(r#"["a@b.c"]"#, "[]", "[]", r#""T""#),
                PolicyError::Keys,
            ),
            (
                base(
                    r#"["a@b.c"]"#,
                    r#"["k"]"#,
                    r#"["ABCDEF0123456789abcdef0123456789"]"#,
                    r#""T""#,
                ),
                PolicyError::Fingerprints,
            ),
            (
                base(r#"["a@b.c"]"#, r#"["k","l"]"#, fp, r#""T""#),
                PolicyError::Fingerprints,
            ),
            (
                base(r#"["a@b.c"]"#, r#"["k"]"#, fp, r#""""#),
                PolicyError::DisplayName,
            ),
        ];
        for (text, want) in cases {
            assert_eq!(OfficialSender::parse(&text), Err(want), "{text}");
        }
        assert_eq!(OfficialSender::parse("[]"), Err(PolicyError::Json));
    }
}
