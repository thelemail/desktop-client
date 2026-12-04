use thelemail_i18n::m;
use thelemail_i18n::relative::time_until;

use crate::api::{ApiError, ErrorCode};

const DEFAULT_RETRY_SECONDS: u64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainError {
    Upgrade,
    ReadOnly,
    NotAllowed,
    Exists,
    Limit,
    RateLimited(u64),
    Conflict,
    Other,
}

fn upgrade(err: &ApiError) -> bool {
    matches!(
        err.code(),
        Some(ErrorCode::UpgradeRequired | ErrorCode::PaymentRequired)
    )
}

fn read_only(err: &ApiError) -> bool {
    err.status() == Some(403) && err.code() == Some(&ErrorCode::ReadOnly)
}

fn retry_seconds(err: &ApiError) -> u64 {
    match err {
        ApiError::RateLimited {
            retry_after: Some(s),
            ..
        } => *s,
        _ => err
            .body()
            .and_then(|b| b.retry_after_seconds)
            .unwrap_or(DEFAULT_RETRY_SECONDS),
    }
}

pub fn create_error(err: &ApiError) -> DomainError {
    if upgrade(err) {
        return DomainError::Upgrade;
    }
    if read_only(err) {
        return DomainError::ReadOnly;
    }
    match err.status() {
        Some(400) => DomainError::NotAllowed,
        Some(409) => DomainError::Exists,
        Some(422) => DomainError::Limit,
        Some(429) => DomainError::RateLimited(retry_seconds(err)),
        _ => DomainError::Other,
    }
}

pub fn check_error(err: &ApiError) -> DomainError {
    if err.status() == Some(409) {
        return DomainError::Conflict;
    }
    if upgrade(err) {
        return DomainError::Upgrade;
    }
    if read_only(err) {
        return DomainError::ReadOnly;
    }
    if err.status() == Some(429) {
        return DomainError::RateLimited(retry_seconds(err));
    }
    DomainError::Other
}

fn when(seconds: u64, now_ms: i64) -> String {
    let wait = i64::try_from(seconds.saturating_mul(1000)).unwrap_or(i64::MAX);
    time_until(now_ms.saturating_add(wait), now_ms)
}

pub fn create_message(err: &DomainError, now_ms: i64) -> String {
    match err {
        DomainError::Upgrade => m::settings_domains_nudge_title().into(),
        DomainError::ReadOnly => m::lc_error_read_only().into(),
        DomainError::NotAllowed => m::settings_domains_new_not_allowed().into(),
        DomainError::Exists => m::settings_domains_new_exists().into(),
        DomainError::Limit => m::settings_domains_new_limit().into(),
        DomainError::RateLimited(s) => m::settings_domains_new_rate_limited(when(*s, now_ms)),
        DomainError::Conflict | DomainError::Other => m::settings_domains_add_failed().into(),
    }
}

pub fn check_message(err: &DomainError, now_ms: i64) -> Option<String> {
    Some(match err {
        DomainError::Conflict => return None,
        DomainError::Upgrade => m::settings_domains_nudge_title().into(),
        DomainError::ReadOnly => m::lc_error_read_only().into(),
        DomainError::RateLimited(s) => m::settings_domains_check_rate_limited(when(*s, now_ms)),
        _ => m::settings_domains_wizard_check_failed().into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(status: u16, code: &str) -> ApiError {
        let body = format!(r#"{{"error":{{"code":"{code}","message":"x"}}}}"#);
        ApiError::from_status(status, None, Some(body.as_bytes()))
    }

    #[test]
    fn adding_a_domain_maps_each_refusal_like_the_web() {
        assert_eq!(create_error(&refused(400, "bad")), DomainError::NotAllowed);
        assert_eq!(create_error(&refused(409, "exists")), DomainError::Exists);
        assert_eq!(create_error(&refused(422, "limit")), DomainError::Limit);
        assert_eq!(
            create_error(&refused(402, "payment_required")),
            DomainError::Upgrade
        );
        assert_eq!(
            create_error(&refused(403, "upgrade_required")),
            DomainError::Upgrade
        );
        assert_eq!(
            create_error(&refused(403, "read_only")),
            DomainError::ReadOnly
        );
        assert_eq!(create_error(&ApiError::Network), DomainError::Other);
    }

    #[test]
    fn a_rate_limit_waits_as_long_as_the_server_asks_or_a_minute() {
        let header = ApiError::from_status(429, Some("120"), None);
        assert_eq!(create_error(&header), DomainError::RateLimited(120));
        let body = ApiError::from_status(
            429,
            None,
            Some(br#"{"error":{"code":"rate_limited","message":"x","retryAfterSeconds":30}}"#),
        );
        assert_eq!(check_error(&body), DomainError::RateLimited(30));
        let bare = ApiError::from_status(429, None, None);
        assert_eq!(check_error(&bare), DomainError::RateLimited(60));
    }

    #[test]
    fn a_refused_check_says_nothing_because_the_domain_is_refetched() {
        let err = check_error(&refused(409, "check_running"));
        assert_eq!(err, DomainError::Conflict);
        assert_eq!(check_message(&err, 0), None);
        assert_eq!(
            check_message(&check_error(&ApiError::Network), 0).as_deref(),
            Some(m::settings_domains_wizard_check_failed())
        );
    }

    #[test]
    fn a_rate_limited_add_names_when_to_try_again() {
        let text = create_message(&DomainError::RateLimited(120), 0);
        assert_eq!(
            text,
            m::settings_domains_new_rate_limited(time_until(120_000, 0))
        );
    }
}
