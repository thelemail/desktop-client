use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Window,
};
use thelemail_core::confirmations::{self, Kind, Outcome};
use thelemail_i18n::m;
use thelemail_ui::auth::AuthCard;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::state::Latest;
use thelemail_ui::theme::{ActiveTokens, Theme};

use crate::nav::navigator;
use crate::router::Route;
use crate::services::Services;

struct Texts {
    eyebrow: &'static str,
    title: &'static str,
    body: &'static str,
    button: &'static str,
    working: &'static str,
    missing: (&'static str, &'static str),
    error: (&'static str, &'static str),
    done: (&'static str, &'static str),
    already: (&'static str, &'static str),
    expired: (&'static str, &'static str),
    invalid: (&'static str, &'static str),
    unavailable: (&'static str, &'static str),
}

fn texts(kind: Kind) -> Texts {
    match kind {
        Kind::Forwarding => Texts {
            eyebrow: m::auth_forwarding_confirm_eyebrow(),
            title: m::auth_forwarding_confirm_title(),
            body: m::auth_forwarding_confirm_body(),
            button: m::auth_forwarding_confirm_button(),
            working: m::auth_forwarding_confirm_working(),
            missing: (
                m::auth_forwarding_confirm_missing_title(),
                m::auth_forwarding_confirm_missing_body(),
            ),
            error: (
                m::auth_forwarding_confirm_error_title(),
                m::auth_forwarding_confirm_error_body(),
            ),
            done: (
                m::auth_forwarding_confirm_done_title(),
                m::auth_forwarding_confirm_done_body(),
            ),
            already: (
                m::auth_forwarding_confirm_already_title(),
                m::auth_forwarding_confirm_already_body(),
            ),
            expired: (
                m::auth_forwarding_confirm_expired_title(),
                m::auth_forwarding_confirm_expired_body(),
            ),
            invalid: (
                m::auth_forwarding_confirm_invalid_title(),
                m::auth_forwarding_confirm_invalid_body(),
            ),
            unavailable: (
                m::auth_forwarding_confirm_unavailable_title(),
                m::auth_forwarding_confirm_unavailable_body(),
            ),
        },
        Kind::NotificationEmail => Texts {
            eyebrow: m::auth_notification_confirm_eyebrow(),
            title: m::auth_notification_confirm_title(),
            body: m::auth_notification_confirm_body(),
            button: m::auth_notification_confirm_button(),
            working: m::auth_notification_confirm_working(),
            missing: (
                m::auth_notification_confirm_missing_title(),
                m::auth_notification_confirm_missing_body(),
            ),
            error: (
                m::auth_notification_confirm_error_title(),
                m::auth_notification_confirm_error_body(),
            ),
            done: (
                m::auth_notification_confirm_done_title(),
                m::auth_notification_confirm_done_body(),
            ),
            already: (
                m::auth_notification_confirm_already_title(),
                m::auth_notification_confirm_already_body(),
            ),
            expired: (
                m::auth_notification_confirm_expired_title(),
                m::auth_notification_confirm_expired_body(),
            ),
            invalid: (
                m::auth_notification_confirm_invalid_title(),
                m::auth_notification_confirm_invalid_body(),
            ),
            unavailable: (
                m::auth_notification_confirm_invalid_title(),
                m::auth_notification_confirm_invalid_body(),
            ),
        },
    }
}

pub struct Confirm {
    kind: Kind,
    token: Option<String>,
    working: bool,
    outcome: Option<Outcome>,
    attempt: Latest,
}

pub fn new(kind: Kind, token: Option<String>, cx: &mut App) -> Entity<Confirm> {
    let token = token.filter(|t| thelemail_core::links::usable(t));
    cx.new(|_| Confirm {
        kind,
        token,
        working: false,
        outcome: None,
        attempt: Latest::new(),
    })
}

impl Confirm {
    pub fn is_for(&self, kind: Kind, token: &Option<String>) -> bool {
        self.kind == kind && &self.token == token
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(token) = self.token.clone() else {
            return;
        };
        if self.working {
            return;
        }
        self.working = true;
        cx.notify();
        let attempt = self.attempt.begin();
        let kind = self.kind;
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let outcome = confirmations::confirm(&core, kind, &token).await;
            let _ = done_tx.send(outcome).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = done_rx.recv().await.unwrap_or(Outcome::Failed);
            let _ = this.update(cx, |this, cx| {
                if !this.attempt.is_current(attempt) {
                    return;
                }
                this.working = false;
                this.outcome = Some(outcome);
                cx.notify();
            });
        })
        .detach();
    }

    fn card(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let copy = texts(self.kind);
        let id = match self.kind {
            Kind::Forwarding => "forwarding-confirm",
            Kind::NotificationEmail => "notification-confirm",
        };
        if self.token.is_none() {
            let (title, body) = copy.missing;
            return AuthCard::new((id, 0usize), title)
                .eyebrow(copy.eyebrow)
                .lede(body)
                .theme(theme)
                .into_any_element();
        }
        let terminal = match self.outcome {
            Some(Outcome::Done) => Some(copy.done),
            Some(Outcome::Already) => Some(copy.already),
            Some(Outcome::Expired) => Some(copy.expired),
            Some(Outcome::Invalid) => Some(copy.invalid),
            Some(Outcome::Unavailable) => Some(copy.unavailable),
            Some(Outcome::Failed) | None => None,
        };
        if let Some((title, body)) = terminal {
            let open = self.kind == Kind::NotificationEmail;
            return AuthCard::new((id, 1usize), title)
                .eyebrow(copy.eyebrow)
                .lede(body)
                .theme(theme)
                .when(open, |card| {
                    card.child(
                        Button::new("confirm-open-app")
                            .primary()
                            .size(Size::Lg)
                            .block()
                            .label(m::auth_notification_confirm_open_app())
                            .theme(theme)
                            .on_click(|_, _, cx| {
                                navigator(cx).update(cx, |nav, cx| nav.reset(Route::chooser(), cx));
                            }),
                    )
                })
                .into_any_element();
        }
        let failed = self.outcome == Some(Outcome::Failed);
        let (title, body) = if failed {
            copy.error
        } else {
            (copy.title, copy.body)
        };
        let this = cx.entity().downgrade();
        AuthCard::new((id, 2usize), title)
            .eyebrow(copy.eyebrow)
            .lede(body)
            .theme(theme)
            .child(
                Button::new("confirm-submit")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(if failed {
                        m::common_retry()
                    } else {
                        copy.button
                    })
                    .busy(self.working)
                    .busy_label(copy.working)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.confirm(window, cx)).ok();
                    }),
            )
            .into_any_element()
    }
}

impl Render for Confirm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let view = match (&self.token, self.outcome) {
            (None, _) => "missing",
            (Some(_), Some(outcome)) if outcome.terminal() => "result",
            _ => "confirm",
        };
        let card = self.card(theme, cx);
        crate::auth_shell::bare(theme, cx).view(view).child(card)
    }
}
