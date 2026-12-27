use gpui_kit::{
    AnyElement, Context, IntoElement, ParentElement, Render, SharedString, Styled, WeakEntity,
    Window, div,
};
use thelemail_core::send::guards::SendGuard;
use thelemail_core::send::view::{SendErrorView, send_error_view};
use thelemail_core::send::{EncryptStage, Refusal, SendError};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, RADIUS_CONTROL};
use thelemail_ui::zoom::px;

use crate::gallery::{caption, frame, section};
use crate::language::Language;
use crate::mail::send::{InlineSendError, SendGuardDialog, SendingVeil};
use crate::router::GalleryTab;

const RECIPIENT: &str = "ana@proton.me";

fn guard_sets() -> Vec<(&'static str, Vec<SendGuard>)> {
    vec![
        ("unencrypted", vec![SendGuard::Unencrypted]),
        ("external", vec![SendGuard::External]),
        ("subject", vec![SendGuard::Subject]),
        (
            "unencrypted + external + subject",
            vec![
                SendGuard::Unencrypted,
                SendGuard::External,
                SendGuard::Subject,
            ],
        ),
    ]
}

fn errors() -> Vec<(&'static str, SendError, u32)> {
    let address = || RECIPIENT.to_owned();
    vec![
        (
            "recipient unknown",
            SendError::RecipientUnknown { address: address() },
            0,
        ),
        ("locked", SendError::Locked { alias: false }, 0),
        ("signed out", SendError::NotSignedIn, 0),
        ("encrypt", SendError::Encrypt(EncryptStage::Keystore), 1),
        (
            "encrypt again",
            SendError::Encrypt(EncryptStage::Keystore),
            2,
        ),
        (
            "downgrade",
            SendError::EncryptionDowngrade { address: address() },
            0,
        ),
        (
            "unsupported key",
            SendError::EncryptionUnsupported { address: address() },
            0,
        ),
        ("key invalid", SendError::RecipientKeyInvalid, 0),
        (
            "rate limited",
            SendError::RateLimited {
                retry_after_seconds: 420,
                message: None,
            },
            0,
        ),
        ("mixed schedule", SendError::ScheduleUnsupported, 0),
        (
            "malware",
            SendError::MalwareBlocked {
                message: Some("Eicar-Signature found in invoice.pdf".into()),
            },
            0,
        ),
        (
            "rejected",
            SendError::Rejected {
                refusal: Some(Refusal::TooLarge),
                message: None,
            },
            0,
        ),
        (
            "server",
            SendError::ServerError {
                scanner_retry_after_seconds: None,
                message: None,
            },
            0,
        ),
        ("network", SendError::Network, 0),
        ("alias key", SendError::AliasKeyStale, 0),
    ]
}

pub struct SendGallery {
    guards: Vec<SendGuard>,
}

impl SendGallery {
    pub fn new() -> Self {
        Self { guards: Vec::new() }
    }

    fn launchers(&self, theme: &Theme, this: &WeakEntity<Self>) -> AnyElement {
        let side = format!("{:?}", theme.appearance);
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .children(
                guard_sets()
                    .into_iter()
                    .enumerate()
                    .map(|(i, (name, set))| {
                        let this = this.clone();
                        Button::new(SharedString::from(format!("{side}-guard-{i}")))
                            .size(Size::Sm)
                            .label(name)
                            .theme(*theme)
                            .on_click(move |_, _, cx| {
                                let set = set.clone();
                                this.update(cx, |g, cx| {
                                    g.guards = set;
                                    cx.notify();
                                })
                                .ok();
                            })
                    }),
            )
            .into_any_element()
    }

    fn veil(theme: &Theme) -> AnyElement {
        div()
            .relative()
            .w(px(420.0))
            .h(px(240.0))
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(theme.color(ColorToken::Border))
            .bg(theme.color(ColorToken::Surface))
            .overflow_hidden()
            .child(SendingVeil::new().theme(*theme))
            .into_any_element()
    }

    fn inline_errors(theme: &Theme) -> AnyElement {
        let side = format!("{:?}", theme.appearance);
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .children(
                errors()
                    .into_iter()
                    .enumerate()
                    .map(|(i, (name, err, attempts))| {
                        let shown = match send_error_view(&err, attempts, RECIPIENT) {
                            SendErrorView::Inline(view) => {
                                InlineSendError::new(format!("{side}-send-error-{i}"), view)
                                    .theme(*theme)
                                    .on_action(|_, _, _| {})
                                    .on_dismiss(|_, _| {})
                                    .into_any_element()
                            }
                            SendErrorView::Warning(text) => div()
                                .px(px(16.0))
                                .py(px(8.0))
                                .text_color(theme.color(ColorToken::Warning700))
                                .child(text)
                                .into_any_element(),
                            _ => div().into_any_element(),
                        };
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .w(px(560.0))
                            .child(caption(format!("{name} · {}", err.code()), theme))
                            .child(
                                div()
                                    .rounded(px(RADIUS_CONTROL))
                                    .overflow_hidden()
                                    .border_1()
                                    .border_color(theme.color(ColorToken::Border))
                                    .child(shown),
                            )
                    }),
            )
            .into_any_element()
    }
}

impl Render for SendGallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = *cx.tokens();
        let language = *cx.global::<Language>();
        let this = cx.entity().downgrade();
        let close = {
            let this = this.clone();
            move |_: &mut Window, cx: &mut gpui_kit::App| {
                this.update(cx, |g, cx| {
                    g.guards.clear();
                    cx.notify();
                })
                .ok();
            }
        };
        let dialog = SendGuardDialog::new("send-gallery-guard", self.guards.clone())
            .theme(current)
            .on_confirm(close.clone())
            .on_cancel(close);
        frame(GalleryTab::Send, &current, language, |theme| {
            div()
                .flex()
                .flex_col()
                .gap(px(28.0))
                .child(section("Send guards", self.launchers(theme, &this), theme))
                .child(section("Sending", Self::veil(theme), theme))
                .child(section(
                    "Inline send errors",
                    Self::inline_errors(theme),
                    theme,
                ))
                .into_any_element()
        })
        .child(dialog)
    }
}
