use serde::{Deserialize, Serialize};
use thelemail_i18n::m;
use thelemail_mime::iso_date;

macro_rules! codes {
    ($name:ident { $($variant:ident => $wire:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $wire)] $variant,)+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)+
                }
            }

            pub fn parse(value: &str) -> Option<Self> {
                match value {
                    $($wire => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

codes!(DirectoryCode {
    SignatureInvalid => "signature_invalid",
    AddressMismatch => "address_mismatch",
    FingerprintMismatch => "fingerprint_mismatch",
    AlgorithmMismatch => "algorithm_mismatch",
    SigningKeyMismatch => "signing_key_mismatch",
    VersionRolledBack => "version_rolled_back",
    FingerprintChanged => "fingerprint_changed",
    KeyTransitionInvalid => "key_transition_invalid",
    TlogPending => "tlog_pending",
    StatementMalformed => "statement_malformed",
    TlogProofMissing => "tlog_proof_missing",
    TlogProofMalformed => "tlog_proof_malformed",
    TlogCheckpointUnverified => "tlog_checkpoint_unverified",
    TlogWitnessPolicyUnmet => "tlog_witness_policy_unmet",
    TlogPolicyInvalid => "tlog_policy_invalid",
    TlogCheckpointStale => "tlog_checkpoint_stale",
    TlogCheckpointBehind => "tlog_checkpoint_behind",
    TlogVrfInvalid => "tlog_vrf_invalid",
    TlogTreeRolledBack => "tlog_tree_rolled_back",
    TlogCheckpointConflict => "tlog_checkpoint_conflict",
    TlogConsistencyUnavailable => "tlog_consistency_unavailable",
    TlogConsistencyInvalid => "tlog_consistency_invalid",
    TlogNotCurrent => "tlog_not_current",
    TlogRecordsIncomplete => "tlog_records_incomplete",
    TlogEquivocation => "tlog_equivocation",
    TlogRecordUnknown => "tlog_record_unknown",
    TlogIndexUnavailable => "tlog_index_unavailable",
    TlogClockBehind => "tlog_clock_behind",
    ScopeMismatch => "scope_mismatch",
    ScopeProfile => "scope_profile",
    PqKeyUnbound => "pq_key_unbound",
    PqKeyRemoved => "pq_key_removed",
    PqKeyChanged => "pq_key_changed",
    TransitionsBroken => "transitions_broken",
    KeyMaterialMismatch => "key_material_mismatch",
    MailIdentityInvalid => "mail_identity_invalid",
    MailIdentityRolledBack => "mail_identity_rolled_back",
});

codes!(TransitionState {
    Absent => "absent",
    AccountChanged => "account_changed",
    PreviousKeyUnavailable => "previous_key_unavailable",
    LogUnverified => "log_unverified",
});

codes!(DelegationCode {
    StatementMalformed => "statement_malformed",
    SigningKeyMismatch => "signing_key_mismatch",
    AddressMismatch => "address_mismatch",
    DelegationMismatch => "delegation_mismatch",
    FingerprintMismatch => "fingerprint_mismatch",
    SignatureInvalid => "signature_invalid",
    NotSignOnly => "not_sign_only",
    Revoked => "revoked",
    NotYetValid => "not_yet_valid",
    PermissionMismatch => "permission_mismatch",
    NotEncryptionOnly => "not_encryption_only",
    NotCurrent => "not_current",
});

impl DirectoryCode {
    pub fn from_log(code: &str) -> Self {
        Self::parse(code)
            .filter(|c| c.as_str().starts_with("tlog_") && *c != Self::TlogPending)
            .unwrap_or(Self::TlogProofMalformed)
    }

    pub fn log_unreachable(self) -> bool {
        matches!(
            self,
            Self::TlogIndexUnavailable
                | Self::TlogCheckpointStale
                | Self::TlogCheckpointBehind
                | Self::TlogWitnessPolicyUnmet
                | Self::TlogConsistencyUnavailable
                | Self::TlogClockBehind
        )
    }

    pub fn from_trust(code: &str) -> Option<Self> {
        Some(match code {
            "statementMalformed" => Self::StatementMalformed,
            "signingKeyMismatch" => Self::SigningKeyMismatch,
            "algorithmMismatch" => Self::AlgorithmMismatch,
            "addressMismatch" => Self::AddressMismatch,
            "fingerprintMismatch" => Self::FingerprintMismatch,
            "signatureInvalid" => Self::SignatureInvalid,
            "scopeMismatch" => Self::ScopeMismatch,
            "scopeProfile" => Self::ScopeProfile,
            "pqKeyUnbound" => Self::PqKeyUnbound,
            "transitionsBroken" => Self::TransitionsBroken,
            _ => return None,
        })
    }

    pub fn from_identity(code: &str) -> Self {
        match code {
            "keyMaterialMismatch" => Self::KeyMaterialMismatch,
            "fingerprintMismatch" => Self::FingerprintMismatch,
            _ => Self::MailIdentityInvalid,
        }
    }
}

impl DelegationCode {
    pub fn from_trust(code: &str) -> Option<Self> {
        Some(match code {
            "statementMalformed" => Self::StatementMalformed,
            "signingKeyMismatch" => Self::SigningKeyMismatch,
            "addressMismatch" => Self::AddressMismatch,
            "delegationMismatch" => Self::DelegationMismatch,
            "fingerprintMismatch" => Self::FingerprintMismatch,
            "signatureInvalid" => Self::SignatureInvalid,
            "notSignOnly" => Self::NotSignOnly,
            "revoked" => Self::Revoked,
            "notYetValid" => Self::NotYetValid,
            "permissionMismatch" => Self::PermissionMismatch,
            "notEncryptionOnly" => Self::NotEncryptionOnly,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Details {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_address: Option<String>,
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
    pub previous_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_verified_at_millis: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_algorithm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub served_key_algorithm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement_field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition: Option<TransitionState>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub post_quantum_lost: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retired_at_millis: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tlog_code: Option<DirectoryCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_tree_size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leaf_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness_threshold: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_witness_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cosignature_timestamp: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TlogOutcome {
    #[serde(rename_all = "camelCase")]
    Verified {
        origin: String,
        tree_size: u64,
        leaf_index: u64,
        valid_witness_count: u64,
        witness_threshold: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        cosignature_timestamp: Option<u64>,
    },
    NotConfigured,
    Failed {
        code: DirectoryCode,
        details: Box<Details>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechnicalRow {
    pub label: String,
    pub value: String,
}

pub(crate) fn row(label: &str, value: impl ToString) -> TechnicalRow {
    TechnicalRow {
        label: label.to_owned(),
        value: value.to_string(),
    }
}

impl TlogOutcome {
    pub fn log_rows(&self) -> Vec<TechnicalRow> {
        match self {
            Self::Verified {
                origin,
                tree_size,
                leaf_index,
                ..
            } => vec![
                row(m::trust_row_log(), origin),
                row(m::trust_row_tree_size(), tree_size),
                row(m::trust_row_leaf_index(), leaf_index),
            ],
            Self::Failed { code, details } => {
                let mut rows = vec![row(m::trust_row_finding(), code.as_str())];
                if let Some(origin) = details.log_origin.as_deref().filter(|o| !o.is_empty()) {
                    rows.push(row(m::trust_row_log(), origin));
                }
                if let Some(size) = details.tree_size {
                    rows.push(row(m::trust_row_tree_size(), size));
                }
                rows
            }
            Self::NotConfigured => Vec::new(),
        }
    }

    pub fn witness_rows(&self) -> Vec<TechnicalRow> {
        match self {
            Self::Verified {
                valid_witness_count,
                witness_threshold,
                cosignature_timestamp,
                ..
            } => {
                let mut rows = vec![
                    row(m::trust_row_confirmed_by(), valid_witness_count),
                    row(m::trust_row_required(), witness_threshold),
                ];
                if let Some(ts) = cosignature_timestamp.filter(|t| *t > 0) {
                    let ts = i64::try_from(ts).unwrap_or(i64::MAX / 1_000);
                    rows.push(row(m::trust_row_last_cosigned(), iso_date(ts)));
                }
                rows
            }
            Self::Failed { details, .. } => match details.valid_witness_count {
                Some(count) => vec![
                    row(m::trust_row_confirmed_by(), count),
                    row(
                        m::trust_row_required(),
                        details.witness_threshold.unwrap_or(0),
                    ),
                ],
                None => Vec::new(),
            },
            Self::NotConfigured => Vec::new(),
        }
    }

    pub fn witnesses_met(&self) -> bool {
        matches!(
            self,
            Self::Verified { valid_witness_count, witness_threshold, .. }
                if *witness_threshold >= 1 && valid_witness_count >= witness_threshold
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    pub code: DirectoryCode,
    pub details: Details,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tlog: Option<TlogOutcome>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

impl Refusal {
    pub fn new(code: DirectoryCode, details: Details) -> Self {
        Self {
            code,
            details,
            tlog: None,
            shared: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlogCheck {
    pub outcome: TlogOutcome,
    pub enforced: Option<Refusal>,
}

impl TlogCheck {
    pub fn not_configured() -> Self {
        Self {
            outcome: TlogOutcome::NotConfigured,
            enforced: None,
        }
    }

    pub fn failed_code(&self) -> Option<DirectoryCode> {
        match &self.outcome {
            TlogOutcome::Failed { code, .. } => Some(*code),
            _ => None,
        }
    }

    pub fn verified(&self) -> bool {
        matches!(self.outcome, TlogOutcome::Verified { .. })
    }
}

pub const PENDING_TLOG_CODES: &[DirectoryCode] = &[DirectoryCode::TlogProofMissing];

#[cfg(test)]
mod tests {
    use thelemail_i18n::{Locale, set_locale};

    use super::*;

    fn pairs(rows: Vec<TechnicalRow>) -> Vec<(String, String)> {
        rows.into_iter().map(|r| (r.label, r.value)).collect()
    }

    fn p(label: &str, value: &str) -> (String, String) {
        (label.to_owned(), value.to_owned())
    }

    #[test]
    fn verified_rows_name_the_log_and_the_cosigners() {
        set_locale(Locale::En);
        let verified = TlogOutcome::Verified {
            origin: "thelemail.com/keys".into(),
            tree_size: 1042,
            leaf_index: 0,
            valid_witness_count: 3,
            witness_threshold: 2,
            cosignature_timestamp: Some(1_790_856_000),
        };
        assert_eq!(
            pairs(verified.log_rows()),
            vec![
                p("Log", "thelemail.com/keys"),
                p("Tree size", "1042"),
                p("Leaf index", "0")
            ]
        );
        assert_eq!(
            pairs(verified.witness_rows()),
            vec![
                p("Confirmed by", "3"),
                p("Required", "2"),
                p("Last cosigned", "2026-10-01T12:00:00.000Z")
            ]
        );
        assert!(verified.witnesses_met());
    }

    #[test]
    fn failed_rows_carry_what_the_finding_knew() {
        set_locale(Locale::En);
        let stale = TlogOutcome::Failed {
            code: DirectoryCode::TlogCheckpointStale,
            details: Box::new(Details {
                log_origin: Some("thelemail.com/keys".into()),
                tree_size: Some(7),
                valid_witness_count: Some(1),
                witness_threshold: Some(2),
                cosignature_timestamp: Some(1),
                ..Details::default()
            }),
        };
        assert_eq!(
            pairs(stale.log_rows()),
            vec![
                p("Finding", "tlog_checkpoint_stale"),
                p("Log", "thelemail.com/keys"),
                p("Tree size", "7")
            ]
        );
        assert_eq!(
            pairs(stale.witness_rows()),
            vec![p("Confirmed by", "1"), p("Required", "2")]
        );
        assert!(!stale.witnesses_met());
        let missing = TlogOutcome::Failed {
            code: DirectoryCode::TlogProofMissing,
            details: Box::new(Details::default()),
        };
        assert_eq!(
            pairs(missing.log_rows()),
            vec![p("Finding", "tlog_proof_missing")]
        );
        assert!(missing.witness_rows().is_empty());
        assert!(TlogOutcome::NotConfigured.log_rows().is_empty());
    }

    #[test]
    fn a_zero_threshold_never_counts_as_witnessed() {
        let unwitnessed = TlogOutcome::Verified {
            origin: "o".into(),
            tree_size: 1,
            leaf_index: 0,
            valid_witness_count: 0,
            witness_threshold: 0,
            cosignature_timestamp: None,
        };
        assert!(!unwitnessed.witnesses_met());
        assert_eq!(unwitnessed.witness_rows().len(), 2);
    }
}
