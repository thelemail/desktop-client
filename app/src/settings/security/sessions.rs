use std::time::{SystemTime, UNIX_EPOCH};
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled,
    Task, Text, Window, div,
};
use thelemail_core::api::sessions::{self, Client, Session};
use thelemail_core::trust::format::relative;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::IconName;
use thelemail_ui::load_state::LoadState;
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO};

use super::{action_error, date_style, declined, fmt_date, millis};
use crate::services::Services;
use crate::settings::task;

pub fn client_icon(client: &Client) -> IconName {
    match client {
        Client::Mobile => IconName::Mobile,
        Client::Desktop => IconName::Display,
        Client::Migrator => IconName::ArrowRightArrowLeft,
        _ => IconName::Globe,
    }
}

pub fn client_name(client: &Client) -> &'static str {
    match client {
        Client::Mobile => m::settings_security_client_mobile(),
        Client::Desktop => m::settings_security_client_desktop(),
        Client::Migrator => m::settings_security_client_migrator(),
        _ => m::settings_security_client_web(),
    }
}

pub fn client_name_of(client: &str) -> SharedString {
    match client {
        "web" => m::settings_security_client_web().into(),
        "mobile" => m::settings_security_client_mobile().into(),
        "desktop" => m::settings_security_client_desktop().into(),
        "migrator" => m::settings_security_client_migrator().into(),
        other => SharedString::from(other.to_owned()),
    }
}

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

pub struct Sessions {
    account_id: String,
    sessions: Option<Vec<Session>>,
    loading: bool,
    load_failed: bool,
    busy: bool,
    error: Option<&'static str>,
    confirm_all: bool,
    _load: Option<Task<()>>,
}

impl Sessions {
    pub fn new(account_id: String, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            account_id,
            sessions: None,
            loading: false,
            load_failed: false,
            busy: false,
            error: None,
            confirm_all: false,
            _load: None,
        };
        this.load(cx);
        this
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        self.loading = true;
        cx.notify();
        self._load = Some(task::run(
            cx,
            async move { sessions::list(core.api(), &account_id).await },
            |this, result, cx| {
                this.loading = false;
                match result {
                    Ok(list) => {
                        this.sessions = Some(list);
                        this.load_failed = false;
                    }
                    Err(err) => {
                        tracing::warn!("sessions: loading failed: {err}");
                        this.load_failed = true;
                    }
                }
                cx.notify();
            },
        ));
    }

    fn revoke(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let all = id.is_none();
        self.busy = true;
        self.error = None;
        cx.notify();
        task::run(
            cx,
            async move {
                match id {
                    Some(id) => sessions::revoke(core.api(), &account_id, &id).await,
                    None => sessions::revoke_others(core.api(), &account_id).await,
                }
            },
            move |this, result, cx| {
                this.busy = false;
                this.confirm_all = false;
                match result {
                    Ok(()) => this.load(cx),
                    Err(err) if declined(&err) => {}
                    Err(err) => {
                        tracing::warn!("sessions: sign-out failed: {err}");
                        this.error = Some(action_error(
                            &err,
                            if all {
                                m::settings_security_revoke_all_failed()
                            } else {
                                m::settings_security_session_revoke_failed()
                            },
                        ));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn meta(&self, session: &Session, cx: &Context<Self>) -> String {
        let style = date_style(&self.account_id, cx);
        let mut parts = vec![m::settings_security_session_signed_in(fmt_date(
            Some(&session.created_at),
            &style,
        ))];
        if session.current {
            parts.push(m::settings_security_session_current().to_owned());
        } else if let Some(at) = session.last_used_at.as_deref().and_then(millis) {
            parts.push(m::settings_security_session_last_active(relative(
                at,
                now_millis(),
            )));
        }
        parts.join(" · ")
    }

    fn row(&self, session: &Session, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let id = session.id.clone();
        SettingsRow::new(SharedString::from(format!("session-{}", session.id)))
            .icon(client_icon(&session.client))
            .title_content(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Text::new(
                        "client".into(),
                        client_name(&session.client).into(),
                    ))
                    .when(session.current, |el| {
                        el.child(
                            div()
                                .font_family(FONT_MONO.name)
                                .text_size(px(10.5 * FONT_MONO.size_adjust))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.color(ColorToken::Success700))
                                .child(Text::new(
                                    "this-device".into(),
                                    m::settings_security_this_device().into(),
                                )),
                        )
                    }),
            )
            .description(self.meta(session, cx))
            .when(!session.current, |row| {
                row.control(
                    Button::new(SharedString::from(format!("session-out-{}", session.id)))
                        .variant(Variant::Ghost)
                        .size(Size::Sm)
                        .label(m::settings_security_sign_out())
                        .disabled(self.busy)
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let id = id.clone();
                            let _ = this.update(cx, |this, cx| this.revoke(Some(id), cx));
                        }),
                )
            })
            .theme(theme)
            .into_any_element()
    }
}

impl Render for Sessions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.weak_entity();
        let mut card = SettingsCard::new("sessions-card")
            .title(m::settings_security_sessions())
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
        let Some(list) = self.sessions.clone() else {
            card = if self.load_failed {
                card.child(retry(
                    m::settings_security_sessions_load_failed(),
                    "sessions-failed",
                ))
            } else {
                card.child(
                    LoadState::loading("sessions-loading", m::settings_security_sessions_loading())
                        .rows(2)
                        .theme(theme),
                )
            };
            return div().child(card);
        };
        if self.load_failed {
            card = card.child(retry(
                m::settings_security_sessions_refresh_failed(),
                "sessions-refresh-failed",
            ));
        }
        if let Some(error) = self.error {
            card = card.child(LoadState::error("sessions-error", error).theme(theme));
        }
        for session in &list {
            card = card.child(self.row(session, theme, cx));
        }
        if list.iter().any(|s| !s.current) {
            let open = this.clone();
            card = card.child(
                SettingsRow::new("sessions-others")
                    .title_content(div().text_color(theme.color(ColorToken::Danger700)).child(
                        Text::new(
                            "label".into(),
                            m::settings_security_sign_out_others().into(),
                        ),
                    ))
                    .control(
                        Button::new("sessions-others-go")
                            .variant(Variant::Danger)
                            .size(Size::Sm)
                            .icon(IconName::ArrowRightFromBracket)
                            .label(m::settings_security_revoke_all())
                            .disabled(self.busy)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = open.update(cx, |this, cx| {
                                    this.confirm_all = true;
                                    cx.notify();
                                });
                            }),
                    )
                    .theme(theme),
            );
        }
        let confirm = this.clone();
        let close = this.clone();
        div().child(card).when(self.confirm_all, |el| {
            el.child(
                ConfirmDialog::new(
                    "sessions-revoke-all",
                    m::settings_security_revoke_all_title(),
                    m::settings_security_revoke_all_confirm(),
                )
                .open(true)
                .danger()
                .icon(IconName::ArrowRightFromBracket)
                .busy(self.busy)
                .theme(theme)
                .child(div().child(Text::new(
                    "desc".into(),
                    m::settings_security_revoke_all_desc().into(),
                )))
                .on_confirm(move |_, cx| {
                    let _ = confirm.update(cx, |this, cx| this.revoke(None, cx));
                })
                .on_close(move |_, cx| {
                    let _ = close.update(cx, |this, cx| {
                        if !this.busy {
                            this.confirm_all = false;
                            cx.notify();
                        }
                    });
                }),
            )
        })
    }
}
