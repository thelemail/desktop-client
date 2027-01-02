use thelemail_core::passkeys;
use thelemail_i18n::dates::{DateStyle, format_date_long};
use thelemail_i18n::m;
pub use thelemail_webauthn::{Anchor, Attachment, Error, create, get};

pub const KEY_NAME_MAX_LENGTH: usize = 64;

pub fn supported() -> bool {
    thelemail_webauthn::supported()
}

pub fn anchor(window: &gpui_kit::Window) -> Result<Anchor, Error> {
    Anchor::from_window(window)
}

pub fn message(err: &Error) -> Option<&'static str> {
    match err {
        Error::Cancelled => None,
        Error::NotAllowed | Error::Timeout => Some(m::auth_webauthn_err_not_allowed()),
        Error::InvalidState => Some(m::auth_webauthn_err_duplicate()),
        Error::Unsupported => Some(m::auth_webauthn_err_unsupported()),
        Error::Unavailable(detail) => {
            tracing::warn!("webauthn: unavailable: {detail}");
            Some(m::desktop_webauthn_unavailable())
        }
        Error::Platform(detail) => {
            tracing::warn!("webauthn: platform error: {detail}");
            Some(m::auth_webauthn_err_unknown())
        }
    }
}

pub async fn has_passkeys(core: &thelemail_core::Core, account_id: &str) -> bool {
    if !passkeys::supported() {
        return false;
    }
    match passkeys::list(core, account_id).await {
        Ok(list) => list.available && !list.passkeys.is_empty(),
        Err(err) => {
            tracing::warn!("passkeys: the list did not load: {err}");
            false
        }
    }
}

fn device() -> &'static str {
    if cfg!(target_os = "macos") {
        "Mac"
    } else if cfg!(windows) {
        "Windows"
    } else {
        "Linux"
    }
}

fn clamp(name: String) -> String {
    name.chars()
        .take(KEY_NAME_MAX_LENGTH)
        .collect::<String>()
        .trim()
        .to_owned()
}

pub fn default_key_name(security_key: bool, now_ms: i64, style: &DateStyle) -> String {
    let date = format_date_long(now_ms, style);
    clamp(if security_key {
        m::settings_key_name_security_key(date)
    } else {
        m::settings_key_name_device(device(), date)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_prompt_shows_nothing() {
        assert_eq!(message(&Error::Cancelled), None);
        assert!(message(&Error::NotAllowed).is_some());
    }

    #[test]
    fn an_unentitled_build_says_keys_are_unavailable() {
        assert_eq!(
            message(&Error::Unavailable("not associated".into())),
            Some(m::desktop_webauthn_unavailable())
        );
        assert_ne!(
            message(&Error::Unavailable("not associated".into())),
            message(&Error::Platform("boom".into()))
        );
    }

    #[test]
    fn key_names_fit_the_server_limit() {
        let long = "x".repeat(KEY_NAME_MAX_LENGTH + 10);
        assert_eq!(clamp(long).chars().count(), KEY_NAME_MAX_LENGTH);
        assert_eq!(clamp("  Mac · Dec 4  ".to_owned()), "Mac · Dec 4");
    }
}
