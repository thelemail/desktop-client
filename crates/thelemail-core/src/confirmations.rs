use std::sync::Arc;

use crate::Core;
use crate::api::lifecycle::{self, Confirmation};
use crate::api::{ApiError, ErrorCode, read_delegations};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Forwarding,
    NotificationEmail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Already,
    Expired,
    Invalid,
    Unavailable,
    Failed,
}

impl Outcome {
    pub fn terminal(self) -> bool {
        self != Outcome::Failed
    }
}

pub fn outcome(kind: Kind, result: Result<Confirmation, ApiError>) -> Outcome {
    match result {
        Ok(c) if c.already_confirmed => Outcome::Already,
        Ok(_) => Outcome::Done,
        Err(err) => match err.code() {
            Some(ErrorCode::ConfirmationLinkExpired) => Outcome::Expired,
            Some(ErrorCode::ConfirmationLinkInvalid | ErrorCode::InvalidRequest) => {
                Outcome::Invalid
            }
            Some(ErrorCode::ForwardingSourceUnavailable) if kind == Kind::Forwarding => {
                Outcome::Unavailable
            }
            _ => Outcome::Failed,
        },
    }
}

pub async fn confirm(core: &Arc<Core>, kind: Kind, token: &str) -> Outcome {
    let result = match kind {
        Kind::Forwarding => read_delegations::confirm(core.api(), token).await,
        Kind::NotificationEmail => lifecycle::confirm_notification_email(core.api(), token).await,
    };
    outcome(kind, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ErrorBody;

    fn refused(code: &str) -> Result<Confirmation, ApiError> {
        Err(ApiError::Validation {
            status: 400,
            body: Some(ErrorBody {
                code: ErrorCode::from(code.to_owned()),
                message: String::new(),
                request_id: None,
                retry_after_seconds: None,
            }),
        })
    }

    #[test]
    fn confirmations_read_like_the_web_pages() {
        let ok = |already| {
            Ok(Confirmation {
                already_confirmed: already,
            })
        };
        for kind in [Kind::Forwarding, Kind::NotificationEmail] {
            assert_eq!(outcome(kind, ok(false)), Outcome::Done);
            assert_eq!(outcome(kind, ok(true)), Outcome::Already);
            assert_eq!(
                outcome(kind, refused("confirmation_link_expired")),
                Outcome::Expired
            );
            assert_eq!(
                outcome(kind, refused("confirmation_link_invalid")),
                Outcome::Invalid
            );
            assert_eq!(outcome(kind, refused("invalid_request")), Outcome::Invalid);
            assert_eq!(outcome(kind, refused("rate_limited")), Outcome::Failed);
            assert_eq!(outcome(kind, Err(ApiError::Network)), Outcome::Failed);
        }
        assert_eq!(
            outcome(Kind::Forwarding, refused("forwarding_source_unavailable")),
            Outcome::Unavailable
        );
        assert_eq!(
            outcome(
                Kind::NotificationEmail,
                refused("forwarding_source_unavailable")
            ),
            Outcome::Failed
        );
        assert!(!Outcome::Failed.terminal());
        assert!(Outcome::Unavailable.terminal());
    }
}
