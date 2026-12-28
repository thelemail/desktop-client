use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::addresses::delegates::{self, DelegateError};
use thelemail_core::api::ApiError;
use thelemail_core::keystore::OwnKeyBlock;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::choice::{SegmentOption, Segmented};
use thelemail_ui::field::{FieldLabel, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::key_reveal::{self, KeyReveal};
use super::text;
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, error_line, pane, shell};
use crate::settings::task;

const LABEL_MAX: usize = 60;
const DEFAULT_DAYS: u32 = 365;

pub struct DelegationCeremony {
    account_id: String,
    address_id: String,
    email: String,
    label: Entity<InputState>,
    days: u32,
    busy: bool,
    error: Option<SharedString>,
    reveal: Option<Entity<KeyReveal>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for DelegationCeremony {}

pub(super) fn error_text(err: &DelegateError, fallback: &'static str) -> SharedString {
    match err {
        DelegateError::Locked => m::settings_forwarding_err_unlock().into(),
        DelegateError::Paused => m::desktop_policy_keys_paused().into(),
        DelegateError::Sign => m::settings_forwarding_err_sign().into(),
        DelegateError::Unconfirmed(OwnKeyBlock::Unverified) => m::account_key_unverified().into(),
        DelegateError::Unconfirmed(OwnKeyBlock::Unreachable) => m::account_key_unchecked().into(),
        DelegateError::Api(api)
            if api.is_refusal() || matches!(api, ApiError::RateLimited { .. }) =>
        {
            api.body()
                .map(|b| b.message.trim())
                .filter(|t| !t.is_empty())
                .map_or_else(|| fallback.into(), |t| t.to_owned().into())
        }
        _ => fallback.into(),
    }
}

impl DelegationCeremony {
    pub fn new(
        account_id: String,
        address_id: String,
        email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let label = cx.new(|cx| {
            InputState::new(window, cx).placeholder(m::settings_delegation_name_placeholder())
        });
        let redraw = cx.subscribe(&label, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            account_id,
            address_id,
            email,
            label,
            days: DEFAULT_DAYS,
            busy: false,
            error: None,
            reveal: None,
            _subscriptions: vec![redraw],
        }
    }

    fn name(&self, cx: &Context<Self>) -> String {
        self.label
            .read(cx)
            .value()
            .trim()
            .chars()
            .take(LABEL_MAX)
            .collect()
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(reveal) = self.reveal.take() {
            reveal.update(cx, |reveal, cx| reveal.wipe(window, cx));
        }
        cx.emit(CeremonyEvent::Closed);
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.name(cx);
        if label.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let (account_id, address_id, email, days) = (
            self.account_id.clone(),
            self.address_id.clone(),
            self.email.clone(),
            self.days,
        );
        task::run_in(
            window,
            cx,
            async move {
                delegates::create_signing(&core, &account_id, &address_id, &email, &label, days)
                    .await
            },
            |this, result, window, cx| {
                this.busy = false;
                match result {
                    Ok(created) => {
                        let file = key_reveal::file_name("thelemail-signing-key", &this.email);
                        let reveal = cx.new(|cx| {
                            KeyReveal::new(
                                created.key.private_key_armored,
                                created.key.key_fingerprint_hex,
                                file,
                                window,
                                cx,
                            )
                        });
                        cx.observe(&reveal, |_, _, cx| cx.notify()).detach();
                        this.reveal = Some(reveal);
                    }
                    Err(err) => {
                        tracing::warn!("delegation ceremony: {err:?}");
                        this.error = Some(match err {
                            DelegateError::Key => m::settings_delegation_generate_failed().into(),
                            err => error_text(&err, m::settings_delegation_create_failed()),
                        });
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn name_step(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let lede = m::settings_delegation_lede(&self.email);
        let this = cx.weak_entity();
        pane()
            .child(Spans::new(&lede).text("delegation-lede", &theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        TextField::new("delegation-label", &self.label)
                            .label(m::settings_delegation_name_label())
                            .disabled(self.busy)
                            .theme(theme),
                    )
                    .child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                        "delegation-name-hint".into(),
                        m::settings_delegation_name_hint().into(),
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(FieldLabel::new(m::settings_delegation_expiry_label()).theme(theme))
                    .child(
                        Segmented::new(
                            "delegation-expiry",
                            vec![
                                SegmentOption::new("90", m::settings_delegation_expiry_90d()),
                                SegmentOption::new("365", m::settings_delegation_expiry_1y()),
                                SegmentOption::new("730", m::settings_delegation_expiry_2y()),
                            ],
                        )
                        .label(m::settings_delegation_expiry_label())
                        .value(Some(SharedString::from(self.days.to_string())))
                        .disabled(self.busy)
                        .theme(theme)
                        .on_change(move |value, _, cx| {
                            let Ok(days) = value.parse::<u32>() else {
                                return;
                            };
                            if !delegates::VALIDITY_DAYS.contains(&days) {
                                return;
                            }
                            let _ = this.update(cx, |this, cx| {
                                this.days = days;
                                cx.notify();
                            });
                        }),
                    )
                    .child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                        "delegation-expiry-hint".into(),
                        m::settings_delegation_expiry_hint().into(),
                    ))),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(error_line("delegation-error", error, theme))
            })
            .into_any_element()
    }
}

impl Render for DelegationCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let step = usize::from(self.reveal.is_some());
        let title: SharedString = if step == 0 {
            m::settings_delegation_authorize_title(&self.email).into()
        } else {
            m::settings_delegation_save_key_title().into()
        };
        let close = cx.weak_entity();
        let dialog = shell(
            "delegation-ceremony",
            IconName::Passkey,
            m::settings_delegation_title(),
            title,
            Some((
                vec![
                    m::settings_delegation_step_name(),
                    m::settings_delegation_step_save(),
                ],
                step,
            )),
            theme,
        )
        .on_close(move |window, cx| {
            let _ = close.update(cx, |this, cx| this.close(window, cx));
        });
        let this = cx.weak_entity();
        match self.reveal.clone() {
            None => {
                let ready = !self.name(cx).is_empty() && !self.busy;
                let cancel = this.clone();
                dialog
                    .child(self.name_step(theme, cx))
                    .footer(
                        Button::new("delegation-cancel")
                            .variant(Variant::Neutral)
                            .label(m::common_cancel())
                            .disabled(self.busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = cancel.update(cx, |this, cx| this.close(window, cx));
                            }),
                    )
                    .footer(
                        Button::new("delegation-generate")
                            .primary()
                            .label(if self.busy {
                                m::settings_delegation_generating()
                            } else {
                                m::settings_delegation_generate()
                            })
                            .disabled(!ready)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.create(window, cx));
                            }),
                    )
            }
            Some(reveal) => {
                let saved = reveal.read(cx).saved();
                dialog
                    .child(
                        pane()
                            .child(div().child(Text::new(
                                "delegation-key-once".into(),
                                m::settings_delegation_key_once().into(),
                            )))
                            .child(reveal),
                    )
                    .footer(
                        Button::new("delegation-done")
                            .primary()
                            .label(if saved {
                                m::common_done()
                            } else {
                                m::settings_forwarding_save_first()
                            })
                            .disabled(!saved)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.close(window, cx));
                            }),
                    )
            }
        }
    }
}
