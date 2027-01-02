use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, IntoElement, ParentElement, Render, SharedString, Styled, Task, Text,
    Window, div,
};
use thelemail_core::api::security_events::{self, Event};
use thelemail_core::trust::format::relative;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::icons::IconName;
use thelemail_ui::load_state::LoadState;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::text::TextTokens as _;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::sessions::{client_name_of, now_millis};
use super::{action_error, date_style, declined, fmt_date, millis};
use crate::services::Services;
use crate::settings::task;

const RECENT_MS: i64 = 7 * 24 * 60 * 60 * 1000;

pub fn action(action: &str) -> (IconName, SharedString) {
    let (icon, label) = match action {
        "signed_in" => (IconName::SignIn, m::settings_security_log_signed_in()),
        "signed_out" => (IconName::SignOut, m::settings_security_log_signed_out()),
        "session_revoked" => (
            IconName::SignOut,
            m::settings_security_log_session_revoked(),
        ),
        "other_sessions_revoked" => (
            IconName::SignOut,
            m::settings_security_log_other_sessions_revoked(),
        ),
        "session_reuse_detected" => (
            IconName::Warning,
            m::settings_security_log_session_reuse_detected(),
        ),
        "password_changed" => (
            IconName::Passkey,
            m::settings_security_log_password_changed(),
        ),
        "recovery_phrase_set" => (
            IconName::Support,
            m::settings_security_log_recovery_phrase_set(),
        ),
        "recovery_kit_created" => (
            IconName::Archive,
            m::settings_security_log_recovery_kit_created(),
        ),
        "recovery_kit_checked" => (
            IconName::Archive,
            m::settings_security_log_recovery_kit_checked(),
        ),
        "recovery_kit_removed" => (
            IconName::Trash,
            m::settings_security_log_recovery_kit_removed(),
        ),
        "account_recovered" => (
            IconName::Support,
            m::settings_security_log_account_recovered(),
        ),
        "totp_enabled" => (IconName::Privacy, m::settings_security_log_totp_enabled()),
        "totp_disabled" => (
            IconName::ShieldOff,
            m::settings_security_log_totp_disabled(),
        ),
        "passkey_added" => (IconName::Passkey, m::settings_security_log_passkey_added()),
        "passkey_removed" => (IconName::Trash, m::settings_security_log_passkey_removed()),
        "webauthn_added" => (IconName::Usb, m::settings_security_log_webauthn_added()),
        "webauthn_removed" => (IconName::Usb, m::settings_security_log_webauthn_removed()),
        "backup_codes_regenerated" => (
            IconName::Sync,
            m::settings_security_log_backup_codes_regenerated(),
        ),
        "credential_migration_started" => (
            IconName::Passkey,
            m::settings_security_log_credential_migration_started(),
        ),
        "credential_migration_proved" => (
            IconName::Passkey,
            m::settings_security_log_credential_migration_proved(),
        ),
        "credential_migration_activated" => (
            IconName::Passkey,
            m::settings_security_log_credential_migration_activated(),
        ),
        "credential_migration_abandoned" => (
            IconName::Passkey,
            m::settings_security_log_credential_migration_abandoned(),
        ),
        "account_deletion_requested" => (
            IconName::Warning,
            m::settings_security_log_account_deletion_requested(),
        ),
        "account_deletion_canceled" => (
            IconName::Privacy,
            m::settings_security_log_account_deletion_canceled(),
        ),
        other => return (IconName::Scroll, other.replace('_', " ").into()),
    };
    (icon, label.into())
}

pub struct Log {
    account_id: String,
    events: Option<Vec<Event>>,
    next: Option<String>,
    loading: bool,
    load_failed: bool,
    more_busy: bool,
    more_error: Option<&'static str>,
    seq: u64,
    _load: Option<Task<()>>,
}

impl Log {
    pub fn new(account_id: String, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            account_id,
            events: None,
            next: None,
            loading: false,
            load_failed: false,
            more_busy: false,
            more_error: None,
            seq: 0,
            _load: None,
        };
        this.load(cx);
        this
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.seq += 1;
        let seq = self.seq;
        self.loading = true;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        self._load = Some(task::run(
            cx,
            async move { security_events::list(core.api(), &account_id, None).await },
            move |this, result, cx| {
                if this.seq != seq {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(page) => {
                        this.events = Some(page.events);
                        this.next = page.next_cursor;
                        this.load_failed = false;
                        this.more_error = None;
                    }
                    Err(err) => {
                        tracing::warn!("security log: loading failed: {err}");
                        this.load_failed = true;
                    }
                }
                cx.notify();
            },
        ));
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        let Some(cursor) = self.next.clone() else {
            return;
        };
        if self.more_busy {
            return;
        }
        let seq = self.seq;
        self.more_busy = true;
        self.more_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run(
            cx,
            async move { security_events::list(core.api(), &account_id, Some(&cursor)).await },
            move |this, result, cx| {
                this.more_busy = false;
                if this.seq != seq {
                    return;
                }
                match result {
                    Ok(page) => {
                        this.events.get_or_insert_with(Vec::new).extend(page.events);
                        this.next = page.next_cursor;
                    }
                    Err(err) if declined(&err) => {}
                    Err(err) => {
                        tracing::warn!("security log: next page failed: {err}");
                        this.more_error =
                            Some(action_error(&err, m::settings_security_log_more_failed()));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn when(&self, event: &Event, cx: &Context<Self>) -> String {
        let Some(at) = millis(&event.occurred_at) else {
            return String::new();
        };
        let now = now_millis();
        if now - at < RECENT_MS {
            relative(at, now)
        } else {
            fmt_date(Some(&event.occurred_at), &date_style(&self.account_id, cx))
        }
    }

    fn row(&self, event: &Event, theme: Theme, cx: &Context<Self>) -> AnyElement {
        let (icon, label) = action(&event.action);
        SettingsRow::new(SharedString::from(format!("log-{}", event.id)))
            .icon(icon)
            .title(label)
            .description(client_name_of(&event.client))
            .control(
                div()
                    .figures(11.5)
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(Text::new("when".into(), self.when(event, cx).into())),
            )
            .theme(theme)
            .into_any_element()
    }
}

impl Render for Log {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.weak_entity();
        let mut card = SettingsCard::new("log-card")
            .title(m::settings_security_log())
            .theme(theme);
        let retry = |label: &'static str, id: &'static str| {
            let this = this.clone();
            LoadState::error(id, label)
                .retrying(self.loading)
                .on_retry(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.load(cx));
                })
                .theme(theme)
        };
        let Some(events) = self.events.clone() else {
            card = if self.load_failed {
                card.child(retry(m::settings_security_log_load_failed(), "log-failed"))
            } else {
                card.child(
                    LoadState::loading("log-loading", m::settings_security_log_loading())
                        .rows(3)
                        .theme(theme),
                )
            };
            return div().child(card);
        };
        if self.load_failed {
            card = card.child(retry(
                m::settings_security_log_refresh_failed(),
                "log-refresh-failed",
            ));
        }
        if events.is_empty() {
            card = card.child(
                SettingsRow::new("log-empty")
                    .icon(IconName::Scroll)
                    .title(m::settings_security_log_empty())
                    .description(m::settings_security_log_empty_desc())
                    .theme(theme),
            );
        }
        for event in &events {
            card = card.child(self.row(event, theme, cx));
        }
        if let Some(error) = self.more_error {
            card = card.child(LoadState::error("log-more-error", error).theme(theme));
        }
        let more = this.clone();
        div().child(card.when(self.next.is_some(), |card| {
            card.child(
                div().flex().justify_center().py(px(8.0)).child(
                    Button::new("log-more")
                        .ghost()
                        .size(Size::Sm)
                        .label(m::settings_security_show_more())
                        .disabled(self.more_busy)
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let _ = more.update(cx, |this, cx| this.more(cx));
                        }),
                ),
            )
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_actions_read_as_words() {
        assert_eq!(action("vault_exported").1.as_ref(), "vault exported");
        assert_eq!(action("signed_in").0, IconName::SignIn);
    }
}
