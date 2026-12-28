use thelemail_i18n::{Rich, m};

use super::error::{Refusal, SendError};
use crate::trust::RecipientBlock;
use crate::trust::send_block::{DirectoryFail, ExternalKeyChange, KeyChange};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Pine,
    Warn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineAction {
    EditRecipient,
    Unlock,
    SignIn,
    Retry,
    Reload,
    BackToDraft,
    GotIt,
    Update,
}

impl InlineAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::EditRecipient => m::mail_send_err_edit_recipient(),
            Self::Unlock => m::mail_send_err_unlock(),
            Self::SignIn => m::mail_send_err_sign_in(),
            Self::Retry => m::common_retry(),
            Self::Reload => m::mail_send_err_reload(),
            Self::BackToDraft => m::mail_send_err_back_to_draft(),
            Self::GotIt => m::mail_send_err_got_it(),
            Self::Update => m::desktop_update_download(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineKind {
    RecipientUnknown,
    Locked,
    SignedOut,
    Encrypt,
    EncryptAgain,
    Downgrade,
    Unsupported,
    KeyInvalid,
    RateLimited,
    ScheduleUnsupported,
    Malware,
    Rejected,
    Server,
    Network,
    UpdateRequired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineError {
    pub kind: InlineKind,
    pub tone: Tone,
    pub title: &'static str,
    pub text: Rich,
    pub action: InlineAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendErrorView {
    Inline(InlineError),
    KeyChange(KeyChange),
    ExternalKeyChange(ExternalKeyChange),
    Directory(DirectoryFail),
    Warning(String),
}

pub fn wait_text(seconds: u64) -> String {
    if seconds == 0 {
        return m::mail_send_err_wait_little().to_owned();
    }
    if seconds < 60 {
        return m::mail_send_err_wait_under_minute().to_owned();
    }
    if seconds < 3600 {
        return m::mail_send_err_wait_minutes(seconds.div_ceil(60));
    }
    m::mail_send_err_wait_hours(seconds.div_ceil(3600))
}

pub fn server_text(message: Option<&str>) -> String {
    let trimmed = message
        .map(crate::collections::rules::js_trim)
        .unwrap_or("");
    if trimmed.is_empty() {
        return m::mail_send_err_server_default().to_owned();
    }
    if trimmed.ends_with(['.', '!', '?']) {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.")
    }
}

fn refusal_text(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::SenderSuspended => m::send_error_sender_suspended(),
        Refusal::SendingNotVerified => m::send_error_sending_not_verified(),
        Refusal::DomainPaused => m::send_error_domain_paused(),
        Refusal::TooLarge => m::send_error_message_too_large(),
        Refusal::MessageRefused => m::send_error_message_refused(),
        Refusal::UploadExpired => m::send_error_upload_expired(),
        Refusal::BadSendTime => m::send_error_bad_send_time(),
    }
}

pub fn server_message(err: &SendError) -> Option<String> {
    match err {
        SendError::Rejected {
            refusal: Some(r), ..
        } => Some(refusal_text(*r).to_owned()),
        SendError::Rejected { message, .. }
        | SendError::MalwareBlocked { message }
        | SendError::Unknown { message } => message.clone(),
        SendError::ServerError {
            scanner_retry_after_seconds: Some(_),
            ..
        } => Some(m::send_error_scanner_unavailable().to_owned()),
        SendError::ServerError { message, .. } => message.clone(),
        SendError::ScheduleUnsupported => Some(m::send_error_mixed_schedule().to_owned()),
        _ => None,
    }
}

fn plain(text: impl std::fmt::Display) -> Rich {
    Rich::template("{text}", &[("text", &text)])
}

fn inline(
    kind: InlineKind,
    tone: Tone,
    title: &'static str,
    text: Rich,
    action: InlineAction,
) -> SendErrorView {
    SendErrorView::Inline(InlineError {
        kind,
        tone,
        title,
        text,
        action,
    })
}

pub fn send_error_view(err: &SendError, attempts: u32, recipient_email: &str) -> SendErrorView {
    let server = || server_text(server_message(err).as_deref());
    let network = || {
        inline(
            InlineKind::Network,
            Tone::Warn,
            m::mail_send_err_network_title(),
            plain(m::mail_send_err_network_text()),
            InlineAction::Retry,
        )
    };
    match err {
        SendError::Tofu(block) => match block.as_ref() {
            RecipientBlock::KeyChange(k) => SendErrorView::KeyChange(k.clone()),
            _ => network(),
        },
        SendError::ExternalKeyChange(block) => match block.as_ref() {
            RecipientBlock::ExternalKeyChange(k) => SendErrorView::ExternalKeyChange(k.clone()),
            _ => network(),
        },
        SendError::DirectoryVerificationFailed { block, .. } => match block.as_ref() {
            RecipientBlock::Directory(d) => SendErrorView::Directory(d.clone()),
            _ => network(),
        },
        SendError::RecipientUnknown { .. } => inline(
            InlineKind::RecipientUnknown,
            Tone::Info,
            m::mail_send_err_unknown_title(),
            m::mail_send_err_unknown_text(recipient_email),
            InlineAction::EditRecipient,
        ),
        SendError::Locked { .. } => inline(
            InlineKind::Locked,
            Tone::Pine,
            m::mail_send_err_locked_title(),
            plain(m::mail_send_err_locked_text()),
            InlineAction::Unlock,
        ),
        SendError::NotSignedIn | SendError::NoRecipients => inline(
            InlineKind::SignedOut,
            Tone::Pine,
            m::mail_send_err_signed_out_title(),
            plain(m::mail_send_err_signed_out_text()),
            InlineAction::SignIn,
        ),
        SendError::Encrypt(_) if attempts >= 2 => inline(
            InlineKind::EncryptAgain,
            Tone::Warn,
            m::mail_send_err_encrypt_title(),
            plain(m::mail_send_err_encrypt_again_text()),
            InlineAction::Reload,
        ),
        SendError::Encrypt(_) => inline(
            InlineKind::Encrypt,
            Tone::Warn,
            m::mail_send_err_encrypt_title(),
            plain(m::mail_send_err_encrypt_text()),
            InlineAction::Retry,
        ),
        SendError::EncryptionDowngrade { .. } => inline(
            InlineKind::Downgrade,
            Tone::Warn,
            m::mail_send_err_downgrade_title(),
            m::mail_send_err_downgrade_text(recipient_email),
            InlineAction::BackToDraft,
        ),
        SendError::EncryptionUnsupported { .. } => inline(
            InlineKind::Unsupported,
            Tone::Warn,
            m::mail_send_err_unsupported_title(),
            m::mail_send_err_unsupported_text(recipient_email),
            InlineAction::EditRecipient,
        ),
        SendError::RecipientKeyInvalid => inline(
            InlineKind::KeyInvalid,
            Tone::Warn,
            m::mail_send_err_key_invalid_title(),
            plain(m::mail_send_err_key_invalid_text()),
            InlineAction::Retry,
        ),
        SendError::RateLimited {
            retry_after_seconds,
            ..
        } => inline(
            InlineKind::RateLimited,
            Tone::Warn,
            m::mail_send_err_rate_title(),
            plain(m::mail_send_err_rate_text(wait_text(*retry_after_seconds))),
            InlineAction::GotIt,
        ),
        SendError::ScheduleUnsupported => inline(
            InlineKind::ScheduleUnsupported,
            Tone::Info,
            m::mail_send_err_schedule_title(),
            plain(m::mail_send_err_not_sent_text(server())),
            InlineAction::BackToDraft,
        ),
        SendError::MalwareBlocked { .. } => inline(
            InlineKind::Malware,
            Tone::Warn,
            m::mail_send_err_malware_title(),
            plain(m::mail_send_err_malware_text(server())),
            InlineAction::BackToDraft,
        ),
        SendError::Rejected { .. } => inline(
            InlineKind::Rejected,
            Tone::Warn,
            m::mail_send_err_rejected_title(),
            plain(m::mail_send_err_not_sent_text(server())),
            InlineAction::BackToDraft,
        ),
        SendError::ServerError { .. } => inline(
            InlineKind::Server,
            Tone::Warn,
            m::mail_send_err_server_title(),
            plain(m::mail_send_err_server_text(server())),
            InlineAction::Retry,
        ),
        SendError::NewestKeyUnconfirmed { address } => inline(
            InlineKind::Server,
            Tone::Warn,
            m::mail_send_err_server_title(),
            plain(m::send_error_newest_key_unconfirmed(address)),
            InlineAction::Retry,
        ),
        SendError::ClockBehind => inline(
            InlineKind::Server,
            Tone::Warn,
            m::mail_send_err_server_title(),
            plain(m::send_error_clock_behind()),
            InlineAction::Retry,
        ),
        SendError::UpdateRequired => inline(
            InlineKind::UpdateRequired,
            Tone::Warn,
            m::desktop_update_send_title(),
            plain(m::desktop_update_send_text()),
            InlineAction::Update,
        ),
        SendError::PolicyPaused => inline(
            InlineKind::Server,
            Tone::Warn,
            m::desktop_policy_sends_paused_title(),
            plain(m::desktop_policy_sends_paused_text()),
            InlineAction::Retry,
        ),
        SendError::ProfileStopped => inline(
            InlineKind::UpdateRequired,
            Tone::Warn,
            m::desktop_update_send_title(),
            plain(m::desktop_policy_profile_stopped()),
            InlineAction::Update,
        ),
        SendError::AccountKeyStale
        | SendError::AccountKeyUnverified
        | SendError::AccountKeyUnchecked
        | SendError::Network => network(),
        SendError::AliasKeyStale => {
            SendErrorView::Warning(m::send_error_alias_key_changed().to_owned())
        }
        SendError::Unknown { message } => SendErrorView::Warning(
            message
                .clone()
                .unwrap_or_else(|| m::mail_compose_send_failed().to_owned()),
        ),
    }
}
