use base64::Engine as _;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthScheme {
    SrpV1,
    OpaqueV1,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    pub account_id: String,
    pub email: String,
    pub unlocked: bool,
    pub has_persistent: bool,
    pub auth_scheme: AuthScheme,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusResponse {
    pub accounts: Vec<AccountStatus>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueStartAuthArgs {
    pub password: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub recovery: bool,
}

impl std::fmt::Debug for OpaqueStartAuthArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpaqueStartAuthArgs")
            .field("email", &self.email)
            .field("recovery", &self.recovery)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueStartAuthResponse {
    pub operation_id: String,
    pub ke1: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueFinishAuthArgs {
    pub operation_id: String,
    pub account_id: String,
    pub ke2: String,
    #[serde(default)]
    pub recovery: bool,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum OpaqueFinishAuthResponse {
    Ok { ok: bool, ke3: String },
    Err { ok: bool, code: &'static str },
}

impl OpaqueFinishAuthResponse {
    pub fn ok(ke3: String) -> Self {
        Self::Ok { ok: true, ke3 }
    }
    pub fn err(code: &'static str) -> Self {
        Self::Err { ok: false, code }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueCompleteLoginUnlockArgs {
    pub operation_id: String,
    pub account_id: String,
    pub encrypted_private_key: String,
    pub wrapped_master_key: String,
    pub master_key_id: String,
    pub opaque_params_version: i64,
    pub server_auth_scheme: AuthScheme,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum OpaqueCompleteLoginUnlockResponse {
    Ok {
        ok: bool,
        #[serde(rename = "accountId")]
        account_id: String,
        email: String,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

impl OpaqueCompleteLoginUnlockResponse {
    pub fn ok(account_id: String, email: String) -> Self {
        Self::Ok {
            ok: true,
            account_id,
            email,
        }
    }
    pub fn err(code: &'static str) -> Self {
        Self::Err { ok: false, code }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountScopedArgs {
    pub account_id: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailScope {
    #[default]
    Storage,
    Shared,
    External,
}

impl MailScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Storage => "storage",
            Self::Shared => "shared",
            Self::External => "external",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecryptArgs {
    pub account_id: String,
    #[serde(default)]
    pub scope: MailScope,
    #[serde(default)]
    pub ciphertext_armored: Option<String>,
    #[serde(default)]
    pub ciphertext_binary: Option<Vec<u8>>,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub verification_keys_armored: Option<Vec<String>>,
    #[serde(default)]
    pub key_fingerprint_hex: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostQuantumRule {
    pub since_ms: i64,
    pub received_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureVerdict {
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_fingerprint_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_at_millis: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issuer_fingerprint_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issuer_key_id_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub post_quantum: bool,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum DecryptResponse {
    Text {
        ok: bool,
        plaintext: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        signature: Option<SignatureVerdict>,
    },
    Binary {
        ok: bool,
        #[serde(rename = "plaintextBinary")]
        plaintext_binary: Vec<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        signature: Option<SignatureVerdict>,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

impl DecryptResponse {
    pub fn err(code: &'static str) -> Self {
        Self::Err { ok: false, code }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum GetPublicKeyResponse {
    Ok {
        ok: bool,
        #[serde(rename = "publicKeyArmored")]
        public_key_armored: String,
        fingerprint: Vec<u8>,
        #[serde(rename = "keyVersion", skip_serializing_if = "Option::is_none")]
        key_version: Option<i64>,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Broadcast {
    VaultChanged {
        #[serde(rename = "accountId")]
        account_id: String,
        email: String,
    },
    Locked {
        #[serde(rename = "accountId")]
        account_id: String,
    },
    Cleared {
        #[serde(rename = "accountId")]
        account_id: String,
    },
    ClearedAll,
    AccountKeysChanged {
        #[serde(rename = "accountId")]
        account_id: String,
        fingerprints: Vec<String>,
        #[serde(rename = "currentFingerprintHex")]
        current_fingerprint_hex: String,
        #[serde(rename = "keyVersion")]
        key_version: i64,
        #[serde(rename = "currentChanged")]
        current_changed: bool,
        #[serde(skip)]
        changed: bool,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AbandonArgs {
    pub operation_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TryRestoreArgs {
    pub account_id: String,
    #[serde(default)]
    pub server_half: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

impl RestoreResponse {
    pub fn failed(reason: &'static str) -> Self {
        Self {
            ok: false,
            account_id: None,
            email: None,
            reason: Some(reason),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueStartRegistrationArgs {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueStartRegistrationResponse {
    pub operation_id: String,
    pub registration_request: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueFinishRegistrationArgs {
    pub operation_id: String,
    pub account_id: String,
    pub registration_response: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum OpaqueFinishRegistrationResponse {
    Ok {
        ok: bool,
        #[serde(rename = "opaqueRecord")]
        opaque_record: String,
        #[serde(rename = "wrappedMasterKey")]
        wrapped_master_key: String,
        #[serde(rename = "masterKeyId")]
        master_key_id: String,
        #[serde(rename = "opaqueParamsVersion")]
        opaque_params_version: i64,
        #[serde(rename = "publicKey")]
        public_key: String,
        #[serde(rename = "encryptedPrivateKey")]
        encrypted_private_key: String,
        #[serde(rename = "keyAlgorithm")]
        key_algorithm: &'static str,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueFinalizeRegisterArgs {
    pub operation_id: String,
    pub account_id: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum OpaqueFinalizeRegisterResponse {
    Ok {
        ok: bool,
        #[serde(rename = "accountId")]
        account_id: String,
        email: String,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollPersistentArgs {
    pub account_id: String,
    #[serde(default)]
    pub server_half: Option<String>,
}

fn sign_by_default() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptArgs {
    pub account_id: String,
    pub recipient_public_key_armored: String,
    pub plaintext: Vec<u8>,
    #[serde(default = "sign_by_default")]
    pub sign_with_vault_key: bool,
    #[serde(default)]
    pub alias_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum EncryptResponse {
    Ok { ok: bool, ciphertext: Vec<u8> },
    Err { ok: bool, code: &'static str },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignDetachedArgs {
    pub account_id: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum SignDetachedResponse {
    Ok {
        ok: bool,
        signature: Vec<u8>,
        #[serde(rename = "keyFingerprintHex")]
        key_fingerprint_hex: String,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptToKeysArgs {
    pub account_id: String,
    #[serde(default)]
    pub scope: MailScope,
    pub recipient_public_keys_armored: Vec<String>,
    pub plaintext: Vec<u8>,
    #[serde(default = "sign_by_default")]
    pub sign_with_vault_key: bool,
    #[serde(default)]
    pub alias_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum EncryptToKeysResponse {
    Ok {
        ok: bool,
        armored: String,
    },
    Err {
        ok: bool,
        code: &'static str,
        #[serde(rename = "recipientIndex", skip_serializing_if = "Option::is_none")]
        recipient_index: Option<usize>,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasKeyGrantInput {
    pub alias_id: String,
    pub key_version: i64,
    pub alias_key_fingerprint_hex: String,
    pub wrapped_private_key_armored: String,
    #[serde(default)]
    pub member_key_fingerprint_hex: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadAliasKeysArgs {
    pub account_id: String,
    pub grants: Vec<AliasKeyGrantInput>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedGrant {
    pub alias_id: String,
    pub key_version: i64,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum LoadAliasKeysResponse {
    Ok {
        ok: bool,
        loaded: Vec<String>,
        failed: Vec<FailedGrant>,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueRecoverySetupStartArgs {
    pub account_id: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum OpaqueRecoverySetupStartResponse {
    Ok {
        ok: bool,
        #[serde(rename = "operationId")]
        operation_id: String,
        phrase: String,
        #[serde(rename = "registrationRequest")]
        registration_request: String,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueRecoverySetupFinishArgs {
    pub account_id: String,
    pub operation_id: String,
    pub registration_response: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum RewrapResponse {
    Ok {
        ok: bool,
        #[serde(rename = "opaqueRecord")]
        opaque_record: String,
        #[serde(rename = "wrappedMasterKey")]
        wrapped_master_key: String,
        #[serde(rename = "masterKeyId")]
        master_key_id: String,
        #[serde(rename = "opaqueParamsVersion")]
        opaque_params_version: u32,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

impl RewrapResponse {
    pub fn err(code: &'static str) -> Self {
        Self::Err { ok: false, code }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueCompleteRecoveryUnlockArgs {
    pub operation_id: String,
    pub encrypted_private_key: String,
    pub wrapped_master_key: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum PlainOkResponse {
    Ok { ok: bool },
    Err { ok: bool, code: &'static str },
}

impl PlainOkResponse {
    pub fn ok() -> Self {
        Self::Ok { ok: true }
    }

    pub fn err(code: &'static str) -> Self {
        Self::Err { ok: false, code }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaquePrepareCredentialResetArgs {
    pub operation_id: String,
    pub new_password: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum RegistrationRequestResponse {
    Ok {
        ok: bool,
        #[serde(rename = "registrationRequest")]
        registration_request: String,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueFinishCredentialResetArgs {
    pub operation_id: String,
    pub registration_response: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaquePasswordChangeStartArgs {
    pub account_id: String,
    pub new_password: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum OperationStartResponse {
    Ok {
        ok: bool,
        #[serde(rename = "operationId")]
        operation_id: String,
        #[serde(rename = "registrationRequest")]
        registration_request: String,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaquePasswordChangeFinishArgs {
    pub account_id: String,
    pub operation_id: String,
    pub registration_response: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaquePasswordChangeCommitArgs {
    pub account_id: String,
    pub operation_id: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum OpaquePasswordChangeCommitResponse {
    Ok { ok: bool, persisted: bool },
    Err { ok: bool, code: &'static str },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAliasKeyRecipient {
    pub account_id: String,
    pub public_key_armored: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAliasKeyArgs {
    pub account_id: String,
    pub email: String,
    pub display_name: String,
    pub recipients: Vec<CreateAliasKeyRecipient>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedAliasKeyGrant {
    pub account_id: String,
    pub wrapped_private_key_armored: String,
    pub member_key_fingerprint_hex: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum CreateAliasKeyResponse {
    Ok {
        ok: bool,
        #[serde(rename = "publicKeyArmored")]
        public_key_armored: String,
        #[serde(rename = "keyFingerprintHex")]
        key_fingerprint_hex: String,
        grants: Vec<CreatedAliasKeyGrant>,
        #[serde(rename = "classicUntilAllPostQuantum")]
        classic_until_all_post_quantum: bool,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

impl CreateAliasKeyResponse {
    pub fn err(code: &'static str) -> Self {
        Self::Err { ok: false, code }
    }
}

#[derive(Debug, Clone)]
pub struct CreateSigningDelegationKeyArgs {
    pub account_id: String,
    pub email: String,
    pub valid_for_days: u32,
}

#[derive(Debug, Clone)]
pub struct GenerateForwardingKeyArgs {
    pub account_id: String,
    pub email: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct DelegateKey {
    pub public_key_armored: String,
    pub private_key_armored: Zeroizing<String>,
    pub key_fingerprint_hex: String,
}

impl std::fmt::Debug for DelegateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DelegateKey")
            .field("key_fingerprint_hex", &self.key_fingerprint_hex)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateSigningDelegationKeyResponse {
    Ok {
        key: DelegateKey,
        revoked_public_key_armored: String,
        not_after: String,
    },
    Err(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerateForwardingKeyResponse {
    Ok(DelegateKey),
    Err(&'static str),
}

#[derive(Debug, Clone)]
pub struct ReformatKeyWithUidsArgs {
    pub account_id: String,
    pub scope: String,
    pub emails: Vec<String>,
    pub history_events: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReformatKeyWithUidsResponse {
    Unchanged,
    Rebuilt {
        public_key_armored: String,
        encrypted_private_key: String,
    },
    Err(&'static str),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedAccountKey {
    pub key_version: i64,
    pub secret_key_armored: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_private_key_armored: Option<String>,
    #[serde(default)]
    pub fixed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredAccountKey {
    pub key_version: i64,
    pub fingerprint_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_private_key_armored: Option<String>,
    #[serde(default)]
    pub fixed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedVault {
    pub email: String,
    pub auth_scheme: AuthScheme,
    pub secret_key_armored: String,
    pub amk: String,
    #[serde(default)]
    pub key_version: i64,
    #[serde(default)]
    pub history: Vec<PersistedAccountKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted_private_key_armored: Option<String>,
    #[serde(default)]
    pub key_fixed: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountKeyTransitionInput {
    pub previous_key_fingerprint_hex: String,
    pub signature: Vec<u8>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountKeyInput {
    #[serde(default = "external_scope")]
    pub scope: String,
    pub key_version: i64,
    pub fingerprint_hex: String,
    #[serde(default)]
    pub public_key_armored: String,
    #[serde(default)]
    pub encrypted_private_key_armored: String,
    #[serde(default)]
    pub private_state: String,
    #[serde(default)]
    pub is_current: bool,
    #[serde(default)]
    pub transitions: Vec<AccountKeyTransitionInput>,
}

fn external_scope() -> String {
    crate::store::SCOPE_EXTERNAL.to_owned()
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadAccountKeysArgs {
    pub account_id: String,
    #[serde(default)]
    pub current_version: i64,
    #[serde(default)]
    pub current_pq_version: Option<i64>,
    pub keys: Vec<AccountKeyInput>,
}

impl LoadAccountKeysArgs {
    pub fn current_version_of(&self, scope: &str) -> i64 {
        match self.current_pq_version {
            Some(version) if scope == crate::store::SCOPE_INTERNAL_PQ => version,
            _ => self.current_version,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum LoadAccountKeysResponse {
    Ok {
        ok: bool,
        loaded: Vec<String>,
        failed: Vec<i64>,
        unverified: Vec<i64>,
        released: Vec<i64>,
        #[serde(rename = "currentFingerprintHex")]
        current_fingerprint_hex: String,
        #[serde(rename = "keyVersion")]
        key_version: i64,
        #[serde(rename = "pqFingerprintHex", skip_serializing_if = "Option::is_none")]
        pq_fingerprint_hex: Option<String>,
        #[serde(rename = "currentChanged")]
        current_changed: bool,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

impl LoadAccountKeysResponse {
    pub fn err(code: &'static str) -> Self {
        Self::Err { ok: false, code }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountKeySummary {
    pub fingerprint_hex: String,
    pub key_version: i64,
    pub is_current: bool,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ListAccountKeysResponse {
    Ok {
        ok: bool,
        keys: Vec<AccountKeySummary>,
        #[serde(rename = "keyVersion")]
        key_version: i64,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareKeyRotationArgs {
    pub account_id: String,
    pub emails: Vec<String>,
    pub expected_key_version: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedKeyTransition {
    pub previous_key_fingerprint_hex: String,
    pub signature: Vec<u8>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum PrepareKeyRotationResponse {
    Ok {
        ok: bool,
        #[serde(rename = "publicKeyArmored")]
        public_key_armored: String,
        #[serde(rename = "encryptedPrivateKey")]
        encrypted_private_key: String,
        #[serde(rename = "fingerprintHex")]
        fingerprint_hex: String,
        #[serde(rename = "keyVersion")]
        key_version: i64,
        transitions: Vec<PreparedKeyTransition>,
        #[serde(rename = "pqEndorsement", skip_serializing_if = "Option::is_none")]
        pq_endorsement: Option<PreparedKeyTransition>,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

impl PrepareKeyRotationResponse {
    pub fn err(code: &'static str) -> Self {
        Self::Err { ok: false, code }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitKeyRotationArgs {
    pub account_id: String,
    pub fingerprint_hex: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum CommitKeyRotationResponse {
    Ok {
        ok: bool,
        #[serde(rename = "keyVersion")]
        key_version: i64,
    },
    Err {
        ok: bool,
        code: &'static str,
    },
}

impl CommitKeyRotationResponse {
    pub fn err(code: &'static str) -> Self {
        Self::Err { ok: false, code }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductKeysRead {
    #[serde(default)]
    pub refused: Option<String>,
    #[serde(default)]
    pub authority_key_id: Option<String>,
    #[serde(default)]
    pub state_revision: Option<i64>,
    #[serde(default)]
    pub head_mark: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedTransition {
    pub previous_key_fingerprint: String,
    pub signature: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedKey {
    #[serde(default = "external_scope")]
    pub scope: String,
    pub key_version: i64,
    pub key_fingerprint: String,
    #[serde(default)]
    pub public_key_armored: String,
    pub encrypted_private_key: Option<String>,
    #[serde(default)]
    pub private_state: String,
    #[serde(default)]
    pub is_current: bool,
    #[serde(default)]
    pub transitions: Vec<ListedTransition>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountKeyList {
    pub current_version: i64,
    #[serde(default)]
    pub current_pq_version: Option<i64>,
    pub keys: Vec<ListedKey>,
}

impl LoadAccountKeysArgs {
    pub fn from_list(account_id: &str, list: AccountKeyList) -> Self {
        let b64 = base64::engine::general_purpose::STANDARD;
        Self {
            account_id: account_id.to_owned(),
            current_version: list.current_version,
            current_pq_version: list.current_pq_version,
            keys: list
                .keys
                .into_iter()
                .map(|k| AccountKeyInput {
                    scope: k.scope,
                    key_version: k.key_version,
                    fingerprint_hex: k.key_fingerprint,
                    public_key_armored: k.public_key_armored,
                    encrypted_private_key_armored: k.encrypted_private_key.unwrap_or_default(),
                    private_state: k.private_state,
                    is_current: k.is_current,
                    transitions: k
                        .transitions
                        .into_iter()
                        .filter_map(|t| {
                            Some(AccountKeyTransitionInput {
                                previous_key_fingerprint_hex: t.previous_key_fingerprint,
                                signature: b64.decode(t.signature).ok()?,
                            })
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedPostQuantumKey {
    pub public_key_armored: String,
    pub encrypted_private_key: String,
    pub fingerprint_hex: String,
    pub introduction_key_fingerprint_hex: String,
    pub introduction_signature_b64: String,
    pub proof_of_possession_b64: String,
}
