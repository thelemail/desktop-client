use serde::Serialize;
use thelemail_i18n::m;

use super::format::{day, fingerprint_hex, verified_at};
use super::message::{b64_hex, iso_seconds_millis};
use crate::api::external_keys::ExternalKeyTrust;
use crate::directory::codes::{DirectoryCode, Refusal, TechnicalRow, row};

const ACCEPTED_LABELS: &str =
    "openpgp-curve25519-v6, openpgp-curve25519-v4, openpgp-curve25519-legacy";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyChange {
    pub address: String,
    pub previous_fingerprint: Option<String>,
    pub previous_last_seen: Option<String>,
    pub current_fingerprint: String,
    pub current_fingerprint_hex: String,
    pub shared: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub post_quantum_lost: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalKeyChange {
    pub address: String,
    pub previous_fingerprint: Option<String>,
    pub previous_first_seen: Option<String>,
    pub current_fingerprint: String,
    pub current_fingerprint_b64: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryFail {
    #[serde(skip)]
    pub inner: Option<DirectoryCode>,
    pub address: String,
    pub requested_address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_key_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub served_key_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_signer_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_signer_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_algorithm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub served_key_algorithm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement_field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub served_version: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind")]
pub enum RecipientBlock {
    #[serde(rename = "tofu")]
    KeyChange(KeyChange),
    #[serde(rename = "external-key-change")]
    ExternalKeyChange(ExternalKeyChange),
    #[serde(rename = "directory")]
    Directory(DirectoryFail),
}

fn formatted(hex: Option<&str>) -> Option<String> {
    hex.filter(|h| !h.is_empty()).map(fingerprint_hex)
}

impl RecipientBlock {
    pub fn refused(refusal: &Refusal, requested: &str, signer_hex: &str) -> Self {
        let d = &refusal.details;
        if refusal.code == DirectoryCode::FingerprintChanged {
            let current = d.current_fingerprint.clone().unwrap_or_default();
            return Self::KeyChange(KeyChange {
                address: requested.to_owned(),
                previous_fingerprint: formatted(d.previous_fingerprint.as_deref()),
                previous_last_seen: d
                    .previous_verified_at_millis
                    .zip(d.previous_version)
                    .map(|(at, version)| verified_at(at, version)),
                current_fingerprint: fingerprint_hex(&current),
                current_fingerprint_hex: current,
                shared: refusal.shared,
                post_quantum_lost: d.post_quantum_lost,
            });
        }
        Self::Directory(DirectoryFail {
            inner: Some(refusal.code),
            address: requested.to_owned(),
            requested_address: requested.to_owned(),
            statement_address: d.statement_address.clone(),
            signed_key_fingerprint: formatted(d.signed_key_fingerprint.as_deref()),
            served_key_fingerprint: formatted(d.served_key_fingerprint.as_deref()),
            expected_signer_fingerprint: formatted(Some(
                d.expected_signer_fingerprint
                    .as_deref()
                    .unwrap_or(signer_hex),
            )),
            actual_signer_fingerprint: formatted(d.actual_signer_fingerprint.as_deref()),
            previous_fingerprint: formatted(d.previous_fingerprint.as_deref()),
            current_fingerprint: formatted(d.current_fingerprint.as_deref()),
            key_algorithm: d.key_algorithm.clone(),
            served_key_algorithm: d.served_key_algorithm.clone(),
            statement_field: d.statement_field.clone(),
            seen_version: d.previous_version,
            served_version: d.current_version,
        })
    }

    pub fn unverified(requested: &str, signer_hex: &str) -> Self {
        Self::Directory(DirectoryFail {
            address: requested.to_owned(),
            requested_address: requested.to_owned(),
            expected_signer_fingerprint: formatted(Some(signer_hex)),
            ..DirectoryFail::default()
        })
    }

    pub fn external(address: &str, trust: &ExternalKeyTrust) -> Self {
        let current = b64_hex(&trust.fingerprint).unwrap_or_default();
        Self::ExternalKeyChange(ExternalKeyChange {
            address: address.to_owned(),
            previous_fingerprint: trust
                .previous_fingerprint
                .as_deref()
                .and_then(b64_hex)
                .map(|hex| fingerprint_hex(&hex)),
            previous_first_seen: trust
                .previous_first_seen_at
                .as_deref()
                .and_then(iso_seconds_millis)
                .map(day),
            current_fingerprint: fingerprint_hex(&current),
            current_fingerprint_b64: trust.fingerprint.clone(),
        })
    }

    pub fn address(&self) -> &str {
        match self {
            Self::KeyChange(k) => &k.address,
            Self::ExternalKeyChange(k) => &k.address,
            Self::Directory(d) => &d.address,
        }
    }
}

impl DirectoryFail {
    pub fn code(&self) -> &'static str {
        self.inner.map_or("unknown", DirectoryCode::as_str)
    }

    pub fn plain(&self) -> &'static str {
        match self.inner {
            Some(DirectoryCode::SignatureInvalid) => m::mail_dirfail_plain_signature_invalid(),
            Some(DirectoryCode::SigningKeyMismatch) => m::mail_dirfail_plain_signing_key_mismatch(),
            Some(DirectoryCode::AddressMismatch) => m::mail_dirfail_plain_address_mismatch(),
            Some(DirectoryCode::FingerprintMismatch) => {
                m::mail_dirfail_plain_fingerprint_mismatch()
            }
            Some(DirectoryCode::AlgorithmMismatch) => m::mail_dirfail_plain_algorithm_mismatch(),
            Some(DirectoryCode::VersionRolledBack) => m::mail_dirfail_plain_version_rolled_back(),
            Some(DirectoryCode::FingerprintChanged) => m::mail_dirfail_plain_fingerprint_changed(),
            Some(DirectoryCode::KeyTransitionInvalid) => {
                m::mail_dirfail_plain_key_transition_invalid()
            }
            Some(DirectoryCode::TlogPending) => m::mail_dirfail_plain_tlog_pending(),
            Some(DirectoryCode::StatementMalformed) => m::mail_dirfail_plain_statement_malformed(),
            None => m::mail_dirfail_plain_unknown(),
            Some(_) => m::mail_dirfail_plain_default(),
        }
    }

    pub fn rows(&self) -> Vec<TechnicalRow> {
        let addr = Some(self.requested_address.clone());
        let version = |v: Option<u64>| v.map(|v| format!("v{v}"));
        let pairs: Vec<(&str, Option<String>)> = match self.inner {
            Some(DirectoryCode::SignatureInvalid) => vec![
                (m::mail_dirfail_address(), addr),
                (
                    m::mail_dirfail_trusted_signer(),
                    self.expected_signer_fingerprint.clone(),
                ),
            ],
            Some(DirectoryCode::SigningKeyMismatch) => vec![
                (
                    m::mail_dirfail_expected_signer(),
                    self.expected_signer_fingerprint.clone(),
                ),
                (
                    m::mail_dirfail_statement_signed_by(),
                    self.actual_signer_fingerprint.clone(),
                ),
            ],
            Some(DirectoryCode::AddressMismatch) => vec![
                (m::mail_dirfail_you_addressed(), addr),
                (
                    m::mail_dirfail_record_is_for(),
                    self.statement_address.clone(),
                ),
            ],
            Some(DirectoryCode::FingerprintMismatch) => vec![
                (
                    m::mail_dirfail_directory_signed(),
                    self.signed_key_fingerprint.clone(),
                ),
                (
                    m::mail_dirfail_server_returned(),
                    self.served_key_fingerprint.clone(),
                ),
            ],
            Some(DirectoryCode::AlgorithmMismatch) => vec![
                (m::mail_dirfail_record_claims(), self.key_algorithm.clone()),
                (
                    m::mail_dirfail_served_key_is(),
                    self.served_key_algorithm.clone(),
                ),
                (
                    m::mail_dirfail_accepted_here(),
                    Some(ACCEPTED_LABELS.to_owned()),
                ),
            ],
            Some(DirectoryCode::VersionRolledBack) => vec![
                (
                    m::mail_dirfail_verified_before(),
                    version(self.seen_version),
                ),
                (
                    m::mail_dirfail_server_now_serves(),
                    version(self.served_version),
                ),
            ],
            Some(
                DirectoryCode::FingerprintChanged
                | DirectoryCode::KeyTransitionInvalid
                | DirectoryCode::TlogPending,
            ) => vec![
                (
                    m::mail_dirfail_previously_pinned(),
                    self.previous_fingerprint.clone(),
                ),
                (
                    m::mail_dirfail_now_serves(),
                    self.current_fingerprint.clone(),
                ),
                (
                    m::mail_dirfail_verified_before(),
                    version(self.seen_version),
                ),
                (
                    m::mail_dirfail_server_now_serves(),
                    version(self.served_version),
                ),
            ],
            Some(DirectoryCode::StatementMalformed) => vec![
                (m::mail_dirfail_address(), addr),
                (
                    m::mail_dirfail_invalid_field(),
                    self.statement_field.clone(),
                ),
            ],
            _ => vec![(m::mail_dirfail_address(), addr)],
        };
        std::iter::once((m::mail_dirfail_error_code(), Some(self.code().to_owned())))
            .chain(pairs)
            .filter_map(|(label, value)| value.filter(|v| !v.is_empty()).map(|v| row(label, v)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use thelemail_i18n::{Locale, set_locale};

    use super::*;
    use crate::directory::codes::Details;

    fn refusal(code: DirectoryCode, details: Details) -> Refusal {
        Refusal::new(code, details)
    }

    #[test]
    fn the_found_rows_follow_the_code_and_drop_empty_values() {
        set_locale(Locale::En);
        let block = RecipientBlock::refused(
            &refusal(
                DirectoryCode::AddressMismatch,
                Details {
                    statement_address: Some("ada@other.test".into()),
                    ..Details::default()
                },
            ),
            "ada@thelemail.test",
            "ab",
        );
        let RecipientBlock::Directory(fail) = block else {
            panic!("directory");
        };
        let rows: Vec<(String, String)> = fail
            .rows()
            .into_iter()
            .map(|r| (r.label, r.value))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("Error code".into(), "address_mismatch".into()),
                ("You addressed".into(), "ada@thelemail.test".into()),
                ("Record is for".into(), "ada@other.test".into()),
            ]
        );
        assert_eq!(fail.plain(), m::mail_dirfail_plain_address_mismatch());
    }

    #[test]
    fn versions_read_with_a_v_and_unknown_codes_fall_back() {
        set_locale(Locale::En);
        let RecipientBlock::Directory(fail) = RecipientBlock::refused(
            &refusal(
                DirectoryCode::VersionRolledBack,
                Details {
                    previous_version: Some(7),
                    current_version: Some(5),
                    ..Details::default()
                },
            ),
            "ada@thelemail.test",
            "ab",
        ) else {
            panic!("directory");
        };
        let values: Vec<String> = fail.rows().into_iter().map(|r| r.value).collect();
        assert_eq!(values, vec!["version_rolled_back", "v7", "v5"]);

        let RecipientBlock::Directory(unknown) =
            RecipientBlock::unverified("ada@thelemail.test", "ab")
        else {
            panic!("directory");
        };
        assert_eq!(unknown.code(), "unknown");
        assert_eq!(unknown.plain(), m::mail_dirfail_plain_unknown());
        let RecipientBlock::Directory(log) = RecipientBlock::refused(
            &refusal(DirectoryCode::TlogInclusionInvalid, Details::default()),
            "ada@thelemail.test",
            "ab",
        ) else {
            panic!("directory");
        };
        assert_eq!(log.plain(), m::mail_dirfail_plain_default());
        assert_eq!(log.rows().len(), 2);
    }

    #[test]
    fn algorithm_mismatch_lists_the_labels_accepted_here() {
        set_locale(Locale::En);
        let RecipientBlock::Directory(fail) = RecipientBlock::refused(
            &refusal(DirectoryCode::AlgorithmMismatch, Details::default()),
            "ada@thelemail.test",
            "ab",
        ) else {
            panic!("directory");
        };
        let last = fail.rows().pop().expect("row");
        assert_eq!(last.value, ACCEPTED_LABELS);
    }
}
