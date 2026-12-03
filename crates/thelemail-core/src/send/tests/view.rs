use std::collections::HashMap;

use thelemail_i18n::m;

use crate::account::settings::Composing;
use crate::send::dispatch::Sent;
use crate::send::error::{EncryptStage, Refusal, SendError};
use crate::send::guards::SendGuard;
use crate::send::session::{GuardStep, SendSession};
use crate::send::view::{
    InlineAction, InlineKind, SendErrorView, Tone, send_error_view, server_text, wait_text,
};
use crate::trust::RecipientBlock;
use crate::trust::enc::{Approved, EncStatus};
use crate::trust::send_block::{ExternalKeyChange, KeyChange};

fn inline(err: &SendError, attempts: u32) -> (InlineKind, Tone, InlineAction, String) {
    match send_error_view(err, attempts, "bo@example.org") {
        SendErrorView::Inline(i) => (i.kind, i.tone, i.action, i.text.plain()),
        other => panic!("{err:?} is not inline: {other:?}"),
    }
}

#[test]
fn each_send_error_lands_where_the_web_compose_puts_it() {
    let cases = [
        (
            SendError::RecipientUnknown {
                address: "x".into(),
            },
            InlineKind::RecipientUnknown,
            Tone::Info,
            InlineAction::EditRecipient,
        ),
        (
            SendError::Locked { alias: true },
            InlineKind::Locked,
            Tone::Pine,
            InlineAction::Unlock,
        ),
        (
            SendError::NoRecipients,
            InlineKind::SignedOut,
            Tone::Pine,
            InlineAction::SignIn,
        ),
        (
            SendError::EncryptionDowngrade {
                address: "x".into(),
            },
            InlineKind::Downgrade,
            Tone::Warn,
            InlineAction::BackToDraft,
        ),
        (
            SendError::EncryptionUnsupported {
                address: "x".into(),
            },
            InlineKind::Unsupported,
            Tone::Warn,
            InlineAction::EditRecipient,
        ),
        (
            SendError::RecipientKeyInvalid,
            InlineKind::KeyInvalid,
            Tone::Warn,
            InlineAction::Retry,
        ),
        (
            SendError::ScheduleUnsupported,
            InlineKind::ScheduleUnsupported,
            Tone::Info,
            InlineAction::BackToDraft,
        ),
        (
            SendError::MalwareBlocked { message: None },
            InlineKind::Malware,
            Tone::Warn,
            InlineAction::BackToDraft,
        ),
        (
            SendError::Rejected {
                refusal: None,
                message: None,
            },
            InlineKind::Rejected,
            Tone::Warn,
            InlineAction::BackToDraft,
        ),
        (
            SendError::ServerError {
                scanner_retry_after_seconds: None,
                message: None,
            },
            InlineKind::Server,
            Tone::Warn,
            InlineAction::Retry,
        ),
        (
            SendError::AccountKeyUnverified,
            InlineKind::Network,
            Tone::Warn,
            InlineAction::Retry,
        ),
        (
            SendError::Network,
            InlineKind::Network,
            Tone::Warn,
            InlineAction::Retry,
        ),
    ];
    for (err, kind, tone, action) in cases {
        let (k, t, a, _) = inline(&err, 0);
        assert_eq!((k, t, a), (kind, tone, action), "{err:?}");
    }
    assert!(
        inline(
            &SendError::EncryptionDowngrade {
                address: "x".into()
            },
            0
        )
        .3
        .contains("bo@example.org")
    );
    assert_eq!(
        inline(&SendError::UpdateRequired, 0),
        (
            InlineKind::UpdateRequired,
            Tone::Warn,
            InlineAction::Update,
            m::desktop_update_send_text().to_owned()
        )
    );
    assert_eq!(
        send_error_view(&SendError::AliasKeyStale, 0, ""),
        SendErrorView::Warning(m::send_error_alias_key_changed().to_owned())
    );
    assert_eq!(
        send_error_view(&SendError::Unknown { message: None }, 0, ""),
        SendErrorView::Warning(m::mail_compose_send_failed().to_owned())
    );
}

#[test]
fn a_second_encrypt_failure_offers_a_reload_instead_of_a_retry() {
    let err = SendError::Encrypt(EncryptStage::Keystore);
    assert_eq!(inline(&err, 1).0, InlineKind::Encrypt);
    assert_eq!(inline(&err, 1).2, InlineAction::Retry);
    assert_eq!(inline(&err, 2).0, InlineKind::EncryptAgain);
    assert_eq!(inline(&err, 2).2, InlineAction::Reload);
}

#[test]
fn key_changes_and_directory_failures_open_their_dialogs() {
    let tofu = SendError::Tofu(Box::new(RecipientBlock::KeyChange(KeyChange {
        address: "nora@thelemail.test".into(),
        previous_fingerprint: None,
        previous_last_seen: None,
        current_fingerprint: "AB".into(),
        current_fingerprint_hex: "ab".into(),
        shared: false,
        post_quantum_lost: false,
    })));
    assert!(matches!(
        send_error_view(&tofu, 0, ""),
        SendErrorView::KeyChange(_)
    ));
    let external = SendError::ExternalKeyChange(Box::new(RecipientBlock::ExternalKeyChange(
        ExternalKeyChange {
            address: "bo@example.org".into(),
            previous_fingerprint: None,
            previous_first_seen: None,
            current_fingerprint: "AB".into(),
            current_fingerprint_b64: "qw==".into(),
        },
    )));
    assert!(matches!(
        send_error_view(&external, 0, ""),
        SendErrorView::ExternalKeyChange(_)
    ));
    let directory = SendError::DirectoryVerificationFailed {
        address: "x".into(),
        inner: None,
        block: Box::new(RecipientBlock::unverified("x", "ab")),
    };
    assert!(matches!(
        send_error_view(&directory, 0, ""),
        SendErrorView::Directory(_)
    ));
}

#[test]
fn server_text_and_waits_read_like_the_web() {
    assert_eq!(server_text(None), m::mail_send_err_server_default());
    assert_eq!(server_text(Some("  ")), m::mail_send_err_server_default());
    assert_eq!(server_text(Some(" Mailbox full ")), "Mailbox full.");
    assert_eq!(server_text(Some("Try later!")), "Try later!");
    assert_eq!(wait_text(0), m::mail_send_err_wait_little());
    assert_eq!(wait_text(59), m::mail_send_err_wait_under_minute());
    assert_eq!(wait_text(61), m::mail_send_err_wait_minutes(2));
    assert_eq!(wait_text(3600), m::mail_send_err_wait_hours(1));
    assert_eq!(wait_text(3601), m::mail_send_err_wait_hours(2));
    let refused = inline(
        &SendError::Rejected {
            refusal: Some(Refusal::TooLarge),
            message: None,
        },
        0,
    )
    .3;
    assert!(refused.contains(m::send_error_message_too_large()));
    let scanner = inline(
        &SendError::ServerError {
            scanner_retry_after_seconds: Some(5),
            message: None,
        },
        0,
    )
    .3;
    assert!(scanner.contains(m::send_error_scanner_unavailable()));
}

#[test]
fn the_session_settles_then_asks_then_counts_encrypt_failures() {
    let mut session = SendSession::new();
    let settings = Composing::default();
    let approvals = HashMap::from([("bo@example.org".to_owned(), Approved::Cleartext)]);
    assert_eq!(
        session.guard_step(
            false,
            approvals.clone(),
            &settings,
            &[Some(EncStatus::Checking)],
            Some("Hi")
        ),
        GuardStep::Settle
    );
    assert_eq!(
        session.guard_step(
            true,
            approvals.clone(),
            &settings,
            &[Some(EncStatus::Cleartext)],
            Some("")
        ),
        GuardStep::Confirm(vec![
            SendGuard::Unencrypted,
            SendGuard::External,
            SendGuard::Subject
        ])
    );
    assert_eq!(session.options().approved, Some(approvals));
    assert_eq!(
        session.guard_step(
            false,
            HashMap::new(),
            &settings,
            &[Some(EncStatus::Internal)],
            None
        ),
        GuardStep::Send
    );

    assert_eq!(
        session.begin(Some(Some("2026-12-24T09:00:00Z".into()))),
        Some("2026-12-24T09:00:00Z".into())
    );
    let encrypt = SendError::Encrypt(EncryptStage::Keystore);
    let _ = session.finish(Err(encrypt.clone()));
    let _ = session.finish(Err(encrypt));
    assert_eq!(session.attempts(), 2);
    assert_eq!(session.begin(None), Some("2026-12-24T09:00:00Z".into()));
    let _ = session.finish(Err(SendError::EncryptionDowngrade {
        address: "bo@example.org".into(),
    }));
    assert_eq!(session.attempts(), 0);
    assert!(session.wants_recheck());

    session.trust_key_change(&KeyChange {
        address: "nora@thelemail.test".into(),
        previous_fingerprint: None,
        previous_last_seen: None,
        current_fingerprint: "AB".into(),
        current_fingerprint_hex: "ab".into(),
        shared: false,
        post_quantum_lost: false,
    });
    assert_eq!(
        session
            .options()
            .accepted_keys
            .get("nora@thelemail.test")
            .map(String::as_str),
        Some("ab")
    );

    let _ = session.finish(Ok(Sent {
        message_id: "m-1".into(),
        scheduled_at: None,
        scheduled_send_id: None,
    }));
    assert_eq!(session.pending_scheduled_at(), None);
    assert!(session.error().is_none());
}
