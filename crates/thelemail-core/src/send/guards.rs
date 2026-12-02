use thelemail_i18n::m;

use crate::account::settings::Composing;
use crate::trust::enc::EncStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SendGuard {
    Unencrypted,
    External,
    Subject,
}

impl SendGuard {
    pub fn title(self) -> &'static str {
        match self {
            Self::Unencrypted => m::send_guard_title_unencrypted(),
            Self::External => m::send_guard_title_external(),
            Self::Subject => m::send_guard_title_subject(),
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::Unencrypted => m::send_guard_reason_unencrypted(),
            Self::External => m::send_guard_reason_external(),
            Self::Subject => m::send_guard_reason_subject(),
        }
    }

    pub fn confirm_label(self) -> &'static str {
        match self {
            Self::Unencrypted => m::send_guard_confirm_unencrypted(),
            Self::External => m::common_send(),
            Self::Subject => m::send_guard_confirm_subject(),
        }
    }
}

pub fn pending_send_guards(
    settings: &Composing,
    statuses: &[Option<EncStatus>],
    subject: Option<&str>,
) -> Vec<SendGuard> {
    let mut guards = Vec::new();
    if settings.confirm_unencrypted && statuses.contains(&Some(EncStatus::Cleartext)) {
        guards.push(SendGuard::Unencrypted);
    }
    if settings.confirm_external
        && statuses
            .iter()
            .any(|s| matches!(s, Some(EncStatus::Cleartext | EncStatus::Encrypted)))
    {
        guards.push(SendGuard::External);
    }
    if settings.confirm_subject
        && subject.is_some_and(|s| crate::collections::rules::js_trim(s).is_empty())
    {
        guards.push(SendGuard::Subject);
    }
    guards
}

pub fn send_guard_title(guards: &[SendGuard]) -> &'static str {
    guards.first().map_or("", |g| g.title())
}

pub fn send_guard_confirm_label(guards: &[SendGuard]) -> &'static str {
    guards
        .first()
        .map_or(m::common_send(), |g| g.confirm_label())
}

pub fn send_guard_reasons(guards: &[SendGuard]) -> Vec<&'static str> {
    guards.iter().map(|g| g.reason()).collect()
}
