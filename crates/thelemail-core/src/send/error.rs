use crate::api::{ApiError, ErrorCode};
use crate::directory::codes::DirectoryCode;
use crate::trust::RecipientBlock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    SenderSuspended,
    SendingNotVerified,
    DomainPaused,
    TooLarge,
    MessageRefused,
    UploadExpired,
    BadSendTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptStage {
    Keystore,
    AttachmentsUploading,
    AttachmentsUploadingRecipient,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    #[error("not signed in")]
    NotSignedIn,
    #[error("no recipients")]
    NoRecipients,
    #[error("vault locked")]
    Locked { alias: bool },
    #[error("no account at {address}")]
    RecipientUnknown { address: String },
    #[error("recipient key invalid")]
    RecipientKeyInvalid,
    #[error("directory verification failed for {address}")]
    DirectoryVerificationFailed {
        address: String,
        inner: Option<DirectoryCode>,
        block: Box<RecipientBlock>,
    },
    #[error("newest key for {address} could not be confirmed")]
    NewestKeyUnconfirmed { address: String },
    #[error("device clock is behind")]
    ClockBehind,
    #[error("recipient key changed")]
    Tofu(Box<RecipientBlock>),
    #[error("external key changed")]
    ExternalKeyChange(Box<RecipientBlock>),
    #[error("encryption downgrade for {address}")]
    EncryptionDowngrade { address: String },
    #[error("encryption unsupported for {address}")]
    EncryptionUnsupported { address: String },
    #[error("encrypt failed")]
    Encrypt(EncryptStage),
    #[error("rate limited")]
    RateLimited {
        retry_after_seconds: u64,
        message: Option<String>,
    },
    #[error("alias key stale")]
    AliasKeyStale,
    #[error("account key stale")]
    AccountKeyStale,
    #[error("account key unverified")]
    AccountKeyUnverified,
    #[error("account key unchecked")]
    AccountKeyUnchecked,
    #[error("scheduled mixed send unsupported")]
    ScheduleUnsupported,
    #[error("blocked by the malware scanner")]
    MalwareBlocked { message: Option<String> },
    #[error("rejected")]
    Rejected {
        refusal: Option<Refusal>,
        message: Option<String>,
    },
    #[error("server error")]
    ServerError {
        scanner_retry_after_seconds: Option<u64>,
        message: Option<String>,
    },
    #[error("client update required")]
    UpdateRequired,
    #[error("sending is paused")]
    PolicyPaused,
    #[error("message protection was stopped")]
    ProfileStopped,
    #[error("network unavailable")]
    Network,
    #[error("unknown failure")]
    Unknown { message: Option<String> },
}

impl SendError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotSignedIn | Self::NoRecipients => "no_account",
            Self::Locked { .. } => "locked",
            Self::RecipientUnknown { .. } => "recipient_unknown",
            Self::RecipientKeyInvalid => "recipient_key_invalid",
            Self::DirectoryVerificationFailed { .. } => "directory_verification_failed",
            Self::NewestKeyUnconfirmed { .. } => "newest_key_unconfirmed",
            Self::ClockBehind => "clock_behind",
            Self::Tofu(_) => "tofu",
            Self::ExternalKeyChange(_) => "external_key_change",
            Self::EncryptionDowngrade { .. } => "encryption_downgrade",
            Self::EncryptionUnsupported { .. } => "encryption_unsupported",
            Self::Encrypt(_) => "encrypt",
            Self::RateLimited { .. } => "rate_limited",
            Self::AliasKeyStale => "alias_key_stale",
            Self::AccountKeyStale => "account_key_stale",
            Self::AccountKeyUnverified => "account_key_unverified",
            Self::AccountKeyUnchecked => "account_key_unchecked",
            Self::ScheduleUnsupported => "schedule_unsupported",
            Self::MalwareBlocked { .. } => "malware_blocked",
            Self::Rejected { .. } => "rejected",
            Self::ServerError { .. } => "server_error",
            Self::UpdateRequired => "update_required",
            Self::PolicyPaused => "policy_paused",
            Self::ProfileStopped => "profile_stopped",
            Self::Network => "network",
            Self::Unknown { .. } => "unknown",
        }
    }

    pub fn from_api(err: &ApiError) -> Self {
        let body = err.body();
        let code = err.code();
        let message = body.map(|b| b.message.clone()).filter(|m| !m.is_empty());
        match code {
            Some(ErrorCode::SharedAliasKeyStale) => return Self::AliasKeyStale,
            Some(ErrorCode::AccountKeyStale | ErrorCode::CryptoGenerationStale) => {
                return Self::AccountKeyStale;
            }
            Some(ErrorCode::ClientUpdateRequired) => return Self::UpdateRequired,
            Some(ErrorCode::CryptoProfileStopped) => return Self::ProfileStopped,
            _ => {}
        }
        let refusal = match code {
            Some(ErrorCode::SenderAddressSuspended) => Some(Refusal::SenderSuspended),
            Some(ErrorCode::SendingNotVerified) => Some(Refusal::SendingNotVerified),
            Some(ErrorCode::DomainPaused) => Some(Refusal::DomainPaused),
            Some(ErrorCode::PayloadTooLarge) => Some(Refusal::TooLarge),
            Some(ErrorCode::InvalidMessage) => Some(Refusal::MessageRefused),
            Some(ErrorCode::IntentNotFound) => Some(Refusal::UploadExpired),
            _ => None,
        };
        if refusal.is_some() {
            return Self::Rejected {
                refusal,
                message: None,
            };
        }
        let Some(status) = err.status() else {
            return match err {
                ApiError::SessionLost => Self::Locked { alias: false },
                ApiError::Decode(_) => Self::Unknown { message: None },
                _ => Self::Network,
            };
        };
        if status == 429 {
            return Self::RateLimited {
                retry_after_seconds: match err {
                    ApiError::RateLimited { retry_after, .. } => {
                        retry_after.or_else(|| body.and_then(|b| b.retry_after_seconds))
                    }
                    _ => None,
                }
                .unwrap_or(0),
                message,
            };
        }
        if code == Some(&ErrorCode::ScannerUnavailable) {
            return Self::ServerError {
                scanner_retry_after_seconds: Some(
                    body.and_then(|b| b.retry_after_seconds).unwrap_or(0),
                ),
                message: None,
            };
        }
        if status == 401 {
            return Self::Locked { alias: false };
        }
        if code == Some(&ErrorCode::ContentRejected) {
            return Self::MalwareBlocked { message };
        }
        if status >= 500 {
            return Self::ServerError {
                scanner_retry_after_seconds: None,
                message,
            };
        }
        if status >= 400 {
            return Self::Rejected {
                refusal: None,
                message,
            };
        }
        Self::Unknown { message }
    }
}
