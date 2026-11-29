use serde::{Deserialize, Serialize};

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
    TlogInclusionInvalid => "tlog_inclusion_invalid",
    TlogVrfInvalid => "tlog_vrf_invalid",
    TlogTreeRolledBack => "tlog_tree_rolled_back",
    TlogCheckpointConflict => "tlog_checkpoint_conflict",
    TlogConsistencyUnavailable => "tlog_consistency_unavailable",
    TlogConsistencyInvalid => "tlog_consistency_invalid",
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
});

impl DirectoryCode {
    pub fn from_trust(code: &str) -> Option<Self> {
        Some(match code {
            "statementMalformed" => Self::StatementMalformed,
            "signingKeyMismatch" => Self::SigningKeyMismatch,
            "algorithmMismatch" => Self::AlgorithmMismatch,
            "addressMismatch" => Self::AddressMismatch,
            "fingerprintMismatch" => Self::FingerprintMismatch,
            "signatureInvalid" => Self::SignatureInvalid,
            _ => return None,
        })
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    pub code: DirectoryCode,
    pub details: Details,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tlog: Option<TlogOutcome>,
}

impl Refusal {
    pub fn new(code: DirectoryCode, details: Details) -> Self {
        Self {
            code,
            details,
            tlog: None,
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
