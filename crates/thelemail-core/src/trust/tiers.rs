use serde::{Deserialize, Serialize};
use thelemail_i18n::m;
use thelemail_store::trust::DomainAuth;

use super::format::{day, domain_of, fingerprint_hex, iso_millis, relative, verified_at};
use crate::directory::codes::{Details, DirectoryCode, TechnicalRow, TlogOutcome, row};
use crate::directory::verify::{Statement, TransitionResult, timestamp_millis};
use crate::sender::attested_mismatch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustTier {
    Official,
    Verified,
    Encrypted,
    Delegated,
    Authenticated,
    None,
    Attention,
    Failed,
}

impl TrustTier {
    pub const ALL: [Self; 8] = [
        Self::Official,
        Self::Verified,
        Self::Encrypted,
        Self::Delegated,
        Self::Authenticated,
        Self::None,
        Self::Attention,
        Self::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::Verified => "verified",
            Self::Encrypted => "encrypted",
            Self::Delegated => "delegated",
            Self::Authenticated => "authenticated",
            Self::None => "none",
            Self::Attention => "attention",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == value)
    }

    pub fn green(self) -> bool {
        matches!(
            self,
            Self::Official
                | Self::Verified
                | Self::Encrypted
                | Self::Delegated
                | Self::Authenticated
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Pass,
    Absent,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrustCheck {
    pub id: &'static str,
    pub label: String,
    pub state: CheckState,
    pub explain: String,
    pub rows: Vec<TechnicalRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustAction {
    ConfirmKeyChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessageTrust {
    pub tier: TrustTier,
    pub headline: String,
    pub label: String,
    pub checks: Vec<TrustCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footnote: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<TrustAction>,
    pub address: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Internal,
    InboundExternal,
    OutboundExternal,
}

impl Channel {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "internal" => Some(Self::Internal),
            "inbound_external" => Some(Self::InboundExternal),
            "outbound_external" => Some(Self::OutboundExternal),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureState {
    Valid,
    Invalid,
    None,
    UnknownKey,
}

impl SignatureState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Invalid => "invalid",
            Self::None => "none",
            Self::UnknownKey => "unknown_key",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "valid" => Self::Valid,
            "invalid" => Self::Invalid,
            "none" => Self::None,
            _ => Self::UnknownKey,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub state: SignatureState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_fingerprint_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_at_millis: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_key_retired_at_millis: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryTrust {
    pub ok: bool,
    #[serde(default)]
    pub missing: bool,
    #[serde(default)]
    pub statement: Option<Statement>,
    #[serde(default)]
    pub public_key_armored: Option<String>,
    #[serde(default)]
    pub first_contact: bool,
    #[serde(default)]
    pub same_workspace: bool,
    #[serde(default)]
    pub verified_at_millis: Option<i64>,
    pub tlog: TlogOutcome,
    #[serde(default)]
    pub transition: Option<TransitionResult>,
    #[serde(default)]
    pub code: Option<DirectoryCode>,
    #[serde(default)]
    pub details: Option<Details>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalKeyStatus {
    Pinned,
    Changed,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalKeyState {
    pub status: ExternalKeyStatus,
    #[serde(default)]
    pub fingerprint_hex: Option<String>,
    #[serde(default)]
    pub fingerprint_b64: Option<String>,
    #[serde(default)]
    pub previous_fingerprint_hex: Option<String>,
    #[serde(default)]
    pub previous_first_seen_at_millis: Option<i64>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub armored_key: Option<String>,
    #[serde(default)]
    pub first_seen_at_millis: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthState {
    Pass,
    Fail,
}

impl AuthState {
    pub fn from_dmarc(dmarc: Option<&str>) -> Option<Self> {
        match dmarc {
            Some("pass") => Some(Self::Pass),
            Some("fail") => Some(Self::Fail),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialFacts {
    pub claimed: bool,
    pub signed_by_official: bool,
    pub header_bound: bool,
    pub channel_ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedSignerTrust {
    pub label: String,
    pub address: String,
    #[serde(default)]
    pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerSignatureStatus {
    Unsigned,
    Verified,
    Unverified,
    UnknownKey,
    WeakKey,
    Encrypted,
}

impl ServerSignatureStatus {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "unsigned" => Some(Self::Unsigned),
            "verified" => Some(Self::Verified),
            "unverified" => Some(Self::Unverified),
            "unknown_key" => Some(Self::UnknownKey),
            "weak_key" => Some(Self::WeakKey),
            "encrypted" => Some(Self::Encrypted),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSignature {
    pub status: ServerSignatureStatus,
    #[serde(default)]
    pub key_fingerprint_hex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustFacts {
    pub channel: Channel,
    pub sender_address: String,
    pub e2e: bool,
    #[serde(default)]
    pub signature: Option<Signature>,
    #[serde(default)]
    pub directory: Option<DirectoryTrust>,
    #[serde(default)]
    pub external_key: Option<ExternalKeyState>,
    #[serde(default)]
    pub domain_auth: Option<DomainAuth>,
    #[serde(default)]
    pub domain_auth_state: Option<AuthState>,
    #[serde(default)]
    pub official: Option<OfficialFacts>,
    #[serde(default)]
    pub delegated_signer: Option<DelegatedSignerTrust>,
    #[serde(default)]
    pub server_signature: Option<ServerSignature>,
    #[serde(default)]
    pub attested_sender: Option<String>,
    pub now_millis: i64,
}

fn filled(value: Option<&String>) -> Option<&str> {
    value.map(String::as_str).filter(|v| !v.is_empty())
}

fn nonzero(value: Option<i64>) -> Option<i64> {
    value.filter(|v| *v != 0)
}

fn check(
    id: &'static str,
    state: CheckState,
    label: impl Into<String>,
    explain: impl Into<String>,
    rows: Vec<TechnicalRow>,
) -> TrustCheck {
    TrustCheck {
        id,
        label: label.into(),
        state,
        explain: explain.into(),
        rows,
    }
}

fn tlog_attack(dir: Option<&DirectoryTrust>) -> bool {
    use DirectoryCode::*;
    matches!(
        dir.map(|d| &d.tlog),
        Some(TlogOutcome::Failed { code, .. }) if matches!(
            code,
            TlogTreeRolledBack
                | TlogCheckpointConflict
                | TlogConsistencyInvalid
                | TlogNotCurrent
                | TlogRecordsIncomplete
                | TlogEquivocation
                | TlogRecordUnknown
                | TlogVrfInvalid
                | TlogCheckpointUnverified
        )
    )
}

fn blocking_directory(code: DirectoryCode) -> bool {
    use DirectoryCode::*;
    matches!(
        code,
        VersionRolledBack
            | KeyTransitionInvalid
            | TlogTreeRolledBack
            | TlogCheckpointConflict
            | TlogConsistencyInvalid
            | TlogNotCurrent
            | TlogRecordsIncomplete
            | TlogEquivocation
            | TlogRecordUnknown
            | TlogCheckpointUnverified
            | TlogVrfInvalid
            | PqKeyUnbound
            | PqKeyRemoved
            | PqKeyChanged
            | KeyMaterialMismatch
            | MailIdentityInvalid
            | MailIdentityRolledBack
    )
}

fn failure_headline(code: DirectoryCode) -> String {
    use DirectoryCode::*;
    match code {
        AddressMismatch => m::trust_failure_address_mismatch(),
        FingerprintMismatch => m::trust_failure_fingerprint_mismatch(),
        AlgorithmMismatch => m::trust_failure_algorithm_mismatch(),
        SigningKeyMismatch => m::trust_failure_signing_key_mismatch(),
        StatementMalformed => m::trust_failure_statement_malformed(),
        VersionRolledBack => m::trust_failure_version_rolled_back(),
        KeyTransitionInvalid => m::trust_failure_key_transition_invalid(),
        TlogPending => m::trust_failure_tlog_pending(),
        TlogProofMissing => m::trust_failure_tlog_proof_missing(),
        TlogProofMalformed => m::trust_failure_tlog_proof_malformed(),
        TlogCheckpointUnverified => m::trust_failure_tlog_checkpoint_unverified(),
        TlogWitnessPolicyUnmet => m::trust_failure_tlog_witness_policy_unmet(),
        TlogPolicyInvalid => m::trust_failure_tlog_policy_invalid(),
        TlogCheckpointStale => m::trust_failure_tlog_checkpoint_stale(),
        TlogCheckpointBehind => m::trust_failure_tlog_checkpoint_behind(),
        TlogVrfInvalid => m::trust_failure_tlog_vrf_invalid(),
        TlogTreeRolledBack => m::trust_failure_tlog_tree_rolled_back(),
        TlogCheckpointConflict => m::trust_failure_tlog_checkpoint_conflict(),
        TlogConsistencyInvalid => m::trust_failure_tlog_consistency_invalid(),
        TlogConsistencyUnavailable => m::trust_failure_tlog_consistency_unavailable(),
        TlogNotCurrent => m::trust_failure_tlog_not_current(),
        TlogRecordsIncomplete => m::trust_failure_tlog_records_incomplete(),
        TlogEquivocation => m::trust_failure_tlog_equivocation(),
        TlogRecordUnknown => m::trust_failure_tlog_record_unknown(),
        TlogIndexUnavailable => m::trust_failure_tlog_index_unavailable(),
        TlogClockBehind => m::trust_failure_tlog_clock_behind(),
        SignatureInvalid | FingerprintChanged | PqKeyRemoved | PqKeyChanged
        | MailIdentityInvalid => m::trust_failure_signature_invalid(),
        ScopeMismatch | ScopeProfile | PqKeyUnbound | KeyMaterialMismatch => {
            m::trust_failure_fingerprint_mismatch()
        }
        TransitionsBroken => m::trust_failure_statement_malformed(),
        MailIdentityRolledBack => m::trust_failure_version_rolled_back(),
    }
    .to_owned()
}

fn key_rows(dir: Option<&DirectoryTrust>) -> Vec<TechnicalRow> {
    let Some(stmt) = dir.and_then(|d| d.statement.as_ref()) else {
        return Vec::new();
    };
    let record = match timestamp_millis(&stmt.issued_at) {
        Some(at) => verified_at(at, stmt.version),
        None => format!("v{}", stmt.version),
    };
    vec![
        row(
            m::trust_row_sender_key(),
            fingerprint_hex(&stmt.key_fingerprint),
        ),
        row(m::trust_row_directory_record(), record),
        row(
            m::trust_row_signed_by(),
            fingerprint_hex(&stmt.signing_key_fingerprint),
        ),
    ]
}

fn rotation_rows(dir: &DirectoryTrust) -> Vec<TechnicalRow> {
    let mut rows = key_rows(Some(dir));
    if let Some(t) = &dir.transition {
        rows.push(row(
            m::trust_row_previous_key(),
            fingerprint_hex(&t.previous_fingerprint),
        ));
        rows.push(row(m::trust_row_retired(), day(t.retired_at_millis)));
    }
    rows
}

fn change_rows(dir: &DirectoryTrust) -> Vec<TechnicalRow> {
    let Some(d) = &dir.details else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    if let Some(fp) = filled(d.previous_fingerprint.as_ref()) {
        rows.push(row(m::trust_row_key_you_saw(), fingerprint_hex(fp)));
    }
    if let Some(fp) = filled(d.current_fingerprint.as_ref()) {
        rows.push(row(m::trust_row_key_served_now(), fingerprint_hex(fp)));
    }
    if let Some(v) = d.previous_version {
        rows.push(row(m::trust_row_version_you_saw(), format!("v{v}")));
    }
    if let Some(v) = d.current_version {
        rows.push(row(m::trust_row_version_served_now(), format!("v{v}")));
    }
    if let Some(code) = dir.code {
        rows.push(row(m::trust_row_finding(), code.as_str()));
    }
    rows
}

fn signature_rows(sig: Option<&Signature>) -> Vec<TechnicalRow> {
    let Some(sig) = sig.filter(|s| s.state != SignatureState::None) else {
        return Vec::new();
    };
    let mut rows = vec![row(m::trust_row_result(), sig.state.as_str())];
    if let Some(fp) = filled(sig.key_fingerprint_hex.as_ref()) {
        rows.push(row(m::trust_row_signing_key(), fingerprint_hex(fp)));
    }
    if let Some(at) = nonzero(sig.signed_at_millis) {
        rows.push(row(m::trust_row_signed_at(), iso_millis(at)));
    }
    if let Some(retired) = sig.previous_key_retired_at_millis {
        rows.push(row(m::trust_row_retired(), day(retired)));
    }
    rows
}

fn log_rows(dir: Option<&DirectoryTrust>) -> Vec<TechnicalRow> {
    dir.map(|d| d.tlog.log_rows()).unwrap_or_default()
}

fn witness_rows(dir: Option<&DirectoryTrust>) -> Vec<TechnicalRow> {
    dir.map(|d| d.tlog.witness_rows()).unwrap_or_default()
}

fn domain_rows(auth: Option<&DomainAuth>) -> Vec<TechnicalRow> {
    let Some(auth) = auth else {
        return Vec::new();
    };
    [
        ("SPF", &auth.spf),
        ("DKIM", &auth.dkim),
        ("DMARC", &auth.dmarc),
    ]
    .into_iter()
    .filter_map(|(label, value)| filled(value.as_ref()).map(|v| row(label, v)))
    .collect()
}

fn witnesses_met(facts: &TrustFacts) -> bool {
    facts
        .directory
        .as_ref()
        .is_some_and(|d| d.tlog.witnesses_met())
}

fn attested(facts: &TrustFacts) -> Option<&str> {
    filled(facts.attested_sender.as_ref())
}

fn sender_checks(facts: &TrustFacts) -> Vec<TrustCheck> {
    let Some(attested_address) = attested(facts) else {
        return Vec::new();
    };
    let delivered = row(m::trust_row_delivered_from(), attested_address);
    if attested_mismatch(Some(attested_address), &facts.sender_address).is_some() {
        return vec![check(
            "sender",
            CheckState::Fail,
            m::trust_sender_does_not_match_delivery(),
            m::trust_explain_sender_does_not_match_delivery(),
            vec![
                delivered,
                row(m::trust_row_claimed_from(), &facts.sender_address),
            ],
        )];
    }
    vec![check(
        "sender",
        CheckState::Pass,
        m::trust_sender_matches_delivery(),
        m::trust_explain_sender_matches_delivery(),
        vec![delivered],
    )]
}

fn witness_counts(dir: Option<&DirectoryTrust>) -> (u64, u64) {
    match dir.map(|d| &d.tlog) {
        Some(TlogOutcome::Verified {
            valid_witness_count,
            witness_threshold,
            ..
        }) => (*valid_witness_count, *witness_threshold),
        Some(TlogOutcome::Failed { details, .. }) => (
            details.valid_witness_count.unwrap_or(0),
            details.witness_threshold.unwrap_or(0),
        ),
        _ => (0, 0),
    }
}

fn internal_checks(facts: &TrustFacts) -> Vec<TrustCheck> {
    let dir = facts.directory.as_ref();
    let sig = facts.signature.as_ref().map(|s| s.state);
    let (witness_count, witness_need) = witness_counts(dir);
    let unverified_sender = dir.is_none_or(|d| d.missing);
    let previous_key = facts
        .signature
        .as_ref()
        .is_some_and(|s| s.previous_key_retired_at_millis.is_some());

    let encryption = match (facts.e2e, unverified_sender) {
        (true, true) => check(
            "e2e",
            CheckState::Pass,
            m::trust_stored_encrypted_to_your_key(),
            m::trust_explain_thelemail_holds_only_ciphertext_for_this(),
            Vec::new(),
        ),
        (true, false) => check(
            "e2e",
            CheckState::Pass,
            m::trust_encrypted_end_to_end(),
            m::trust_explain_the_message_was_encrypted_to_your(),
            Vec::new(),
        ),
        (false, _) => check(
            "e2e",
            CheckState::Absent,
            m::trust_not_encrypted_end_to_end(),
            m::trust_explain_this_message_arrived_as_ordinary_mail(),
            Vec::new(),
        ),
    };

    let sig_rows = signature_rows(facts.signature.as_ref());
    let signature = match sig {
        Some(SignatureState::Valid) if previous_key => check(
            "signature",
            CheckState::Pass,
            m::trust_signed_with_their_previous_key(),
            m::trust_explain_signed_with_their_previous_key(),
            sig_rows,
        ),
        Some(SignatureState::Valid) => check(
            "signature",
            CheckState::Pass,
            m::trust_signature_is_valid(),
            m::trust_explain_this_device_checked_the_signature_on(),
            sig_rows,
        ),
        Some(SignatureState::Invalid) => check(
            "signature",
            CheckState::Fail,
            m::trust_signature_does_not_match_the_sender_key(),
            m::trust_explain_the_message_carries_a_signature_but(),
            sig_rows,
        ),
        _ if unverified_sender => check(
            "signature",
            CheckState::Absent,
            m::trust_no_signature_to_check(),
            m::trust_explain_there_is_no_published_key_for(),
            sig_rows,
        ),
        _ => check(
            "signature",
            CheckState::Absent,
            m::trust_signature_was_not_checked(),
            m::trust_explain_no_signature_could_be_checked_on(),
            sig_rows,
        ),
    };

    let binding = if sig == Some(SignatureState::Valid) && dir.is_some_and(|d| d.ok) {
        check(
            "binding",
            CheckState::Pass,
            m::trust_sender_address_matches_the_signing_key(),
            m::trust_explain_the_key_that_signed_this_message(),
            key_rows(dir),
        )
    } else {
        check(
            "binding",
            CheckState::Absent,
            m::trust_sender_identity_is_not_cryptographically_verified(),
            if unverified_sender {
                m::trust_explain_binding_no_published_key()
            } else {
                m::trust_explain_binding_missing_part()
            },
            key_rows(dir),
        )
    };

    let transparency = match dir.map(|d| &d.tlog) {
        Some(TlogOutcome::Verified { .. }) => check(
            "tlog",
            CheckState::Pass,
            m::trust_key_is_published_in_the_transparency_log(),
            m::trust_explain_the_sender_key_appears_in_a(),
            log_rows(dir),
        ),
        Some(TlogOutcome::Failed { .. }) if tlog_attack(dir) => check(
            "tlog",
            CheckState::Fail,
            m::trust_the_transparency_log_does_not_vouch_for(),
            m::trust_explain_the_log_proof_did_not_verify(),
            log_rows(dir),
        ),
        Some(TlogOutcome::Failed { .. }) => check(
            "tlog",
            CheckState::Absent,
            m::trust_transparency_log_could_not_be_checked_right(),
            m::trust_explain_the_proof_was_missing_or_the(),
            log_rows(dir),
        ),
        _ => check(
            "tlog",
            CheckState::Absent,
            m::trust_transparency_log_is_not_configured_here(),
            m::trust_explain_this_client_has_no_transparency_log(),
            log_rows(dir),
        ),
    };

    let witnesses = if witnesses_met(facts) {
        check(
            "witnesses",
            CheckState::Pass,
            m::trust_witnesses_confirmed(witness_count, witness_need),
            m::trust_explain_independent_witnesses_cosigned_the_log_checkpoint(),
            witness_rows(dir),
        )
    } else if witness_need > 0 {
        check(
            "witnesses",
            CheckState::Absent,
            m::trust_witness_quorum_unavailable(witness_count, witness_need),
            m::trust_explain_independent_witnesses_are_enrolled_but_this(),
            witness_rows(dir),
        )
    } else {
        check(
            "witnesses",
            CheckState::Absent,
            m::trust_no_independent_witnesses_are_watching_this_log(),
            m::trust_explain_witnesses_are_third_parties_that_cosign(),
            witness_rows(dir),
        )
    };

    let continuity = match dir {
        None => no_key_on_record(),
        Some(d) if d.missing => no_key_on_record(),
        Some(d) if d.ok && d.transition.is_some() => check(
            "keychange",
            CheckState::Pass,
            m::trust_key_rotated_signed_by_previous(),
            m::trust_explain_key_rotated_signed_by_previous(),
            rotation_rows(d),
        ),
        Some(d) if d.ok && d.first_contact => check(
            "keychange",
            CheckState::Absent,
            m::trust_first_message_you_have_had_from_this(),
            m::trust_explain_this_device_has_not_seen_this(),
            key_rows(dir),
        ),
        Some(d) if d.ok => check(
            "keychange",
            CheckState::Pass,
            m::trust_same_key_as_the_last_message_from(),
            m::trust_explain_the_key_matches_the_one_this(),
            key_rows(dir),
        ),
        Some(d) => match d.code {
            Some(DirectoryCode::KeyTransitionInvalid) => check(
                "keychange",
                CheckState::Fail,
                m::trust_key_change_endorsement_invalid(),
                m::trust_explain_key_change_endorsement_invalid(),
                change_rows(d),
            ),
            Some(DirectoryCode::TlogPending) => check(
                "keychange",
                CheckState::Absent,
                m::trust_key_change_waiting_for_log(),
                m::trust_explain_key_change_waiting_for_log(),
                change_rows(d),
            ),
            Some(DirectoryCode::VersionRolledBack) => check(
                "keychange",
                CheckState::Fail,
                m::trust_the_directory_served_an_older_record_than(),
                m::trust_explain_a_directory_record_can_only_move(),
                change_rows(d),
            ),
            _ => check(
                "keychange",
                CheckState::Fail,
                m::trust_the_key_changed_since_you_last_saw(),
                m::trust_explain_the_address_now_publishes_a_different(),
                change_rows(d),
            ),
        },
    };

    let mut checks = sender_checks(facts);
    checks.extend([
        encryption,
        signature,
        binding,
        transparency,
        witnesses,
        continuity,
    ]);
    checks
}

fn no_key_on_record() -> TrustCheck {
    check(
        "keychange",
        CheckState::Absent,
        m::trust_no_key_on_record_for_this_address(),
        m::trust_explain_this_address_publishes_no_key_in(),
        Vec::new(),
    )
}

fn external_auth_checks(facts: &TrustFacts) -> Vec<TrustCheck> {
    let domain = domain_of(&facts.sender_address);
    let rows = domain_rows(facts.domain_auth.as_ref());
    let auth = match facts.domain_auth_state {
        Some(AuthState::Pass) => check(
            "domain",
            CheckState::Pass,
            m::trust_domain_pass(domain),
            m::trust_explain_domain_pass(domain),
            rows,
        ),
        Some(AuthState::Fail) => check(
            "domain",
            CheckState::Fail,
            m::trust_domain_fail(domain),
            m::trust_explain_domain_authentication_failed_so_the_address(),
            rows,
        ),
        None => check(
            "domain",
            CheckState::Absent,
            m::trust_domain_absent(domain),
            m::trust_explain_the_domain_has_no_usable_spf(),
            rows,
        ),
    };
    let signed = facts
        .server_signature
        .as_ref()
        .is_some_and(|s| s.status == ServerSignatureStatus::Verified);

    let mut checks = vec![auth];
    if let Some(sig) = &facts.server_signature {
        checks.push(server_signature_check(sig));
    }
    checks.extend([
        check(
            "e2e",
            CheckState::Absent,
            m::trust_not_encrypted_end_to_end(),
            m::trust_explain_ordinary_mail_is_readable_by_every(),
            Vec::new(),
        ),
        check(
            "identity",
            CheckState::Absent,
            m::trust_the_person_behind_the_address_is_not(),
            if signed {
                m::trust_explain_the_signature_ties_this_message_to()
            } else {
                m::trust_explain_domain_authentication_vouches_for_the_domain()
            },
            Vec::new(),
        ),
        check(
            "tlog",
            CheckState::Absent,
            m::trust_no_key_transparency_for_this_domain(),
            m::trust_explain_key_transparency_only_covers_addresses_published(),
            Vec::new(),
        ),
    ]);
    checks
}

fn server_signature_check(sig: &ServerSignature) -> TrustCheck {
    let rows = filled(sig.key_fingerprint_hex.as_ref())
        .map(|fp| vec![row(m::trust_row_signing_key(), fingerprint_hex(fp))])
        .unwrap_or_default();
    match sig.status {
        ServerSignatureStatus::Verified => check(
            "signature",
            CheckState::Pass,
            m::trust_signed_with_the_key_published_for_this(),
            m::trust_explain_thelemail_checked_the_openpgp_signature_when(),
            rows,
        ),
        ServerSignatureStatus::Unverified => check(
            "signature",
            CheckState::Fail,
            m::trust_the_signature_does_not_match_the_senders(),
            m::trust_explain_the_message_carries_a_signature_from(),
            rows,
        ),
        ServerSignatureStatus::UnknownKey => check(
            "signature",
            CheckState::Absent,
            m::trust_signed_with_a_key_thelemail_could_not(),
            m::trust_explain_the_message_is_signed_but_not(),
            rows,
        ),
        ServerSignatureStatus::WeakKey => check(
            "signature",
            CheckState::Absent,
            m::trust_signed_with_a_key_that_is_too_weak(),
            m::trust_explain_the_message_is_signed_with_a_weak_key(),
            rows,
        ),
        ServerSignatureStatus::Unsigned | ServerSignatureStatus::Encrypted => check(
            "signature",
            CheckState::Absent,
            m::trust_not_signed_by_the_sender(),
            m::trust_explain_the_message_carries_no_openpgp_signature(),
            Vec::new(),
        ),
    }
}

fn external_encrypted_checks(facts: &TrustFacts) -> Vec<TrustCheck> {
    let key = facts.external_key.as_ref();
    let status = key.map(|k| k.status);
    let mut rows = Vec::new();
    if let Some(k) = key {
        if let Some(fp) = filled(k.fingerprint_hex.as_ref()) {
            rows.push(row(m::trust_row_key(), fingerprint_hex(fp)));
        }
        if let Some(source) = filled(k.source.as_ref()) {
            rows.push(row(m::trust_row_found_via(), source));
        }
        if let Some(at) = nonzero(k.first_seen_at_millis) {
            rows.push(row(m::trust_row_first_seen(), day(at)));
        }
        if k.status == ExternalKeyStatus::Changed
            && let Some(fp) = filled(k.previous_fingerprint_hex.as_ref())
        {
            rows.push(row(m::trust_row_key_you_saw(), fingerprint_hex(fp)));
        }
    }

    let continuity = match status {
        Some(ExternalKeyStatus::Pinned) => check(
            "pinned",
            CheckState::Pass,
            m::trust_same_key_this_device_used_before(),
            m::trust_explain_the_key_matches_the_one_pinned(),
            rows,
        ),
        Some(ExternalKeyStatus::Changed) => check(
            "pinned",
            CheckState::Fail,
            m::trust_the_key_changed_since_this_device_last(),
            m::trust_explain_a_different_key_is_now_published(),
            rows,
        ),
        _ => check(
            "pinned",
            CheckState::Absent,
            m::trust_first_time_this_device_has_used_this(),
            m::trust_explain_there_is_no_earlier_key_to(),
            rows,
        ),
    };

    vec![
        check(
            "e2e",
            CheckState::Pass,
            m::trust_encrypted_end_to_end(),
            m::trust_explain_the_message_was_encrypted_to_a(),
            Vec::new(),
        ),
        continuity,
        check(
            "tlog",
            CheckState::Absent,
            m::trust_key_is_not_covered_by_thelemail_transparency(),
            m::trust_explain_this_key_came_from_outside_the(),
            Vec::new(),
        ),
        check(
            "witnesses",
            CheckState::Absent,
            m::trust_no_independent_witnesses_can_confirm_this_key(),
            m::trust_explain_witnesses_cosign_the_thelemail_log_a(),
            Vec::new(),
        ),
    ]
}

fn delegated_checks(facts: &TrustFacts) -> Vec<TrustCheck> {
    let signer = facts.delegated_signer.as_ref();
    let mut checks = vec![
        match signer {
            Some(s) => check(
                "delegation",
                CheckState::Pass,
                m::trust_signer_authorized(&s.label),
                m::trust_explain_the_address_owner_published_a_signed(),
                vec![row(m::trust_row_service(), &s.label)],
            ),
            None => check(
                "delegation",
                CheckState::Fail,
                m::trust_no_authorization_found_for_this_signer(),
                m::trust_explain_the_address_owner_published_a_signed(),
                Vec::new(),
            ),
        },
        check(
            "delegation-scope",
            CheckState::Pass,
            m::trust_the_service_cannot_read_mail_for_this(),
            m::trust_explain_a_delegated_key_can_only_sign(),
            Vec::new(),
        ),
    ];
    checks.extend(external_auth_checks(facts));
    checks
}

fn official_checks(facts: &TrustFacts) -> Vec<TrustCheck> {
    let o = facts.official.unwrap_or_default();
    let fp = facts
        .signature
        .as_ref()
        .and_then(|s| filled(s.key_fingerprint_hex.as_ref()));
    let pass_or_fail = |ok: bool| {
        if ok {
            CheckState::Pass
        } else {
            CheckState::Fail
        }
    };
    let tlog_verified = facts
        .directory
        .as_ref()
        .is_some_and(|d| matches!(d.tlog, TlogOutcome::Verified { .. }));
    vec![
        check(
            "official",
            pass_or_fail(o.signed_by_official),
            if o.signed_by_official {
                m::trust_signed_by_thelemail()
            } else {
                m::trust_not_signed_by_thelemail()
            },
            m::trust_explain_this_message_carries_a_signature_from(),
            fp.map(|fp| vec![row(m::trust_row_signing_key(), fingerprint_hex(fp))])
                .unwrap_or_default(),
        ),
        check(
            "binding",
            pass_or_fail(o.header_bound),
            if o.header_bound {
                m::trust_the_signature_covers_the_sender_and_subject()
            } else {
                m::trust_the_signature_does_not_cover_the_sender()
            },
            m::trust_explain_the_signature_covers_the_sender_address(),
            Vec::new(),
        ),
        check(
            "channel",
            pass_or_fail(o.channel_ok),
            if o.channel_ok {
                m::trust_delivered_inside_thelemail()
            } else {
                m::trust_this_arrived_from_outside_thelemail()
            },
            m::trust_explain_thelemail_sends_its_own_notices_straight(),
            Vec::new(),
        ),
        check(
            "e2e",
            if facts.e2e {
                CheckState::Pass
            } else {
                CheckState::Absent
            },
            m::trust_encrypted_to_your_key_before_it_was(),
            m::trust_explain_official_ciphertext_at_rest(),
            Vec::new(),
        ),
        check(
            "tlog",
            if tlog_verified {
                CheckState::Pass
            } else {
                CheckState::Absent
            },
            m::trust_published_in_the_transparency_log(),
            m::trust_explain_the_same_key_is_published_in(),
            log_rows(facts.directory.as_ref()),
        ),
    ]
}

pub fn derive(facts: &TrustFacts) -> MessageTrust {
    clamp(derive_unclamped(facts))
}

fn clamp(trust: MessageTrust) -> MessageTrust {
    if !trust.tier.green() || !trust.checks.iter().any(|c| c.state == CheckState::Fail) {
        return trust;
    }
    MessageTrust {
        tier: TrustTier::Failed,
        label: m::trust_verification_failed().to_owned(),
        ..trust
    }
}

struct Verdict {
    tier: TrustTier,
    label: String,
    headline: String,
    checks: Vec<TrustCheck>,
    footnote: Option<String>,
    action: Option<TrustAction>,
}

fn verdict(
    tier: TrustTier,
    label: impl Into<String>,
    headline: impl Into<String>,
    checks: Vec<TrustCheck>,
    footnote: Option<String>,
) -> Verdict {
    Verdict {
        tier,
        label: label.into(),
        headline: headline.into(),
        checks,
        footnote,
        action: None,
    }
}

fn derive_unclamped(facts: &TrustFacts) -> MessageTrust {
    if let Some(forged) =
        attested(facts).and_then(|a| attested_mismatch(Some(a), &facts.sender_address))
    {
        return MessageTrust {
            tier: TrustTier::Failed,
            label: m::trust_sender_forged().to_owned(),
            headline: m::trust_this_message_claims_a_sender_it_was_not().to_owned(),
            checks: internal_checks(facts),
            footnote: Some(m::trust_explain_sender_forged().to_owned()),
            action: None,
            address: forged.to_owned(),
        };
    }
    let v = classify(facts);
    MessageTrust {
        tier: v.tier,
        headline: v.headline,
        label: v.label,
        checks: v.checks,
        footnote: v.footnote,
        action: v.action,
        address: facts.sender_address.clone(),
    }
}

fn classify(facts: &TrustFacts) -> Verdict {
    let dir = facts.directory.as_ref();
    let domain = domain_of(&facts.sender_address);

    if let Some(o) = facts.official.filter(|o| o.claimed) {
        if !o.signed_by_official || !o.header_bound || !o.channel_ok {
            return verdict(
                TrustTier::Failed,
                m::trust_not_from_thelemail(),
                m::trust_this_message_is_not_from_thelemail(),
                official_checks(facts),
                Some(m::trust_explain_it_uses_a_thelemail_address_in().to_owned()),
            );
        }
        return verdict(
            TrustTier::Official,
            m::trust_official(),
            m::trust_sent_by_thelemail(),
            official_checks(facts),
            None,
        );
    }

    if tlog_attack(dir) {
        return verdict(
            TrustTier::Failed,
            m::trust_verification_failed(),
            m::trust_the_transparency_log_does_not_vouch_for(),
            internal_checks(facts),
            None,
        );
    }

    if facts
        .signature
        .as_ref()
        .is_some_and(|s| s.state == SignatureState::Invalid)
    {
        return verdict(
            TrustTier::Failed,
            m::trust_signature_invalid(),
            m::trust_the_signature_on_this_message_is_not(),
            internal_checks(facts),
            Some(m::trust_explain_this_message_was_not_signed_by().to_owned()),
        );
    }

    if let Some(d) = dir.filter(|d| !d.ok)
        && let Some(code) = d.code
    {
        let details = d.details.as_ref();
        let current = details.and_then(|x| x.current_version).unwrap_or(0);
        let previous = details.and_then(|x| x.previous_version).unwrap_or(0);
        if code == DirectoryCode::FingerprintChanged && current > previous {
            let footnote = nonzero(details.and_then(|x| x.previous_verified_at_millis))
                .map(|at| m::trust_last_verified(relative(at, facts.now_millis)));
            let mut v = verdict(
                TrustTier::Attention,
                m::trust_key_changed(),
                m::trust_the_senders_key_has_changed_since_you(),
                internal_checks(facts),
                footnote,
            );
            v.action = Some(TrustAction::ConfirmKeyChange);
            return v;
        }
        return verdict(
            TrustTier::Failed,
            if blocking_directory(code) {
                m::trust_verification_failed()
            } else {
                m::trust_could_not_verify()
            },
            failure_headline(code),
            internal_checks(facts),
            None,
        );
    }

    if facts.domain_auth_state == Some(AuthState::Fail) {
        return verdict(
            TrustTier::Failed,
            m::trust_authentication_failed(),
            m::trust_this_message_failed_domain_authentication(),
            external_auth_checks(facts),
            Some(m::trust_footnote_domain_fail(domain)),
        );
    }

    if facts
        .server_signature
        .as_ref()
        .is_some_and(|s| s.status == ServerSignatureStatus::Unverified)
    {
        return verdict(
            TrustTier::Failed,
            m::trust_signature_invalid(),
            m::trust_the_signature_on_this_message_is_not(),
            external_auth_checks(facts),
            Some(m::trust_explain_the_message_was_changed_after_it().to_owned()),
        );
    }

    if let Some(key) = facts
        .external_key
        .as_ref()
        .filter(|k| k.status == ExternalKeyStatus::Changed)
    {
        let footnote =
            filled(key.fingerprint_hex.as_ref()).map(|fp| m::trust_new_key(fingerprint_hex(fp)));
        let mut v = verdict(
            TrustTier::Attention,
            m::trust_key_changed(),
            m::trust_this_senders_encryption_key_has_changed(),
            external_encrypted_checks(facts),
            footnote,
        );
        v.action = Some(TrustAction::ConfirmKeyChange);
        return v;
    }

    let verified_footnote = || {
        nonzero(dir.and_then(|d| d.verified_at_millis))
            .map(|at| m::trust_verified_on_device(relative(at, facts.now_millis)))
    };

    let full_policy = facts.e2e
        && facts
            .signature
            .as_ref()
            .is_some_and(|s| s.state == SignatureState::Valid)
        && dir.is_some_and(|d| d.ok && matches!(d.tlog, TlogOutcome::Verified { .. }))
        && witnesses_met(facts);
    if full_policy {
        return verdict(
            TrustTier::Verified,
            m::trust_encrypted_and_verified(),
            m::trust_encrypted_and_verified(),
            internal_checks(facts),
            verified_footnote(),
        );
    }

    if facts.e2e && facts.channel == Channel::Internal && dir.is_none_or(|d| d.missing) {
        return verdict(
            TrustTier::None,
            m::trust_unverified_sender(),
            m::trust_encrypted_but_the_sender_is_not_verified(),
            internal_checks(facts),
            Some(
                if dir.is_some_and(|d| d.missing) {
                    m::trust_explain_this_address_publishes_no_key_so()
                } else {
                    m::trust_explain_the_directory_could_not_be_reached()
                }
                .to_owned(),
            ),
        );
    }

    if facts.e2e {
        let external = facts.channel != Channel::Internal;
        let footnote = if external {
            Some(
                match facts
                    .external_key
                    .as_ref()
                    .and_then(|k| filled(k.fingerprint_hex.as_ref()))
                {
                    Some(fp) => m::trust_key_remembered(fingerprint_hex(fp)),
                    None => m::trust_key_remembered_on_this_device().to_owned(),
                },
            )
        } else {
            verified_footnote()
        };
        return verdict(
            TrustTier::Encrypted,
            m::trust_end_to_end_encrypted(),
            m::trust_end_to_end_encrypted(),
            if external {
                external_encrypted_checks(facts)
            } else {
                internal_checks(facts)
            },
            footnote,
        );
    }

    if let Some(signer) = &facts.delegated_signer {
        return verdict(
            TrustTier::Delegated,
            m::trust_signed_by_an_authorized_service(),
            m::trust_signed_by_signer(&signer.label),
            delegated_checks(facts),
            Some(m::trust_footnote_delegated(domain, &facts.sender_address)),
        );
    }

    if facts
        .server_signature
        .as_ref()
        .is_some_and(|s| s.status == ServerSignatureStatus::Verified)
    {
        return verdict(
            TrustTier::Authenticated,
            m::trust_signed_by_the_sender(),
            m::trust_signed_by_the_sender(),
            external_auth_checks(facts),
            Some(m::trust_the_signature_proves_the_key_not_the().to_owned()),
        );
    }

    if facts.domain_auth_state == Some(AuthState::Pass) {
        return verdict(
            TrustTier::Authenticated,
            m::trust_sender_domain_authenticated(),
            m::trust_sender_domain_authenticated(),
            external_auth_checks(facts),
            Some(m::trust_protected_in_transit_where_supported().to_owned()),
        );
    }

    verdict(
        TrustTier::None,
        m::trust_not_authenticated(),
        m::trust_sender_domain_not_authenticated(),
        external_auth_checks(facts),
        Some(m::trust_explain_nothing_failed_the_sending_domain_simply().to_owned()),
    )
}
