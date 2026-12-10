use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::addresses::delegates::{self, ForwardingSetup};
use thelemail_core::api::read_delegations::{ForwardingMode, ReadDelegation};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::choice::{Checkbox, Mark, SegmentOption, Segmented};
use thelemail_ui::field::{FieldLabel, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::delegation_ceremony::error_text;
use super::delegations::points;
use super::key_reveal::{self, KeyReveal};
use super::text;
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, error_line, pane, shell};
use crate::settings::task;

const LABEL_MAX: usize = 60;
const DESTINATION_MAX: usize = 254;
const ENCRYPTED: &str = "encrypted";
const PLAIN: &str = "plain";

pub fn plausible_email(value: &str) -> bool {
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.contains('@') {
        return false;
    }
    match domain.split_once('.') {
        Some((head, tail)) => !head.is_empty() && !tail.is_empty(),
        None => false,
    }
}

pub struct ForwardingCeremony {
    account_id: String,
    address_id: String,
    email: String,
    rotating: Option<ReadDelegation>,
    mode: ForwardingMode,
    label: Entity<InputState>,
    destination: Entity<InputState>,
    understood: bool,
    busy: bool,
    error: Option<SharedString>,
    target: String,
    submitted: String,
    reveal: Option<Entity<KeyReveal>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for ForwardingCeremony {}

impl ForwardingCeremony {
    pub fn new(
        account_id: String,
        address_id: String,
        email: String,
        rotating: Option<ReadDelegation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let label = cx.new(|cx| {
            InputState::new(window, cx).placeholder(m::settings_forwarding_name_placeholder())
        });
        let destination =
            cx.new(|cx| InputState::new(window, cx).placeholder("support@helpdesk.example"));
        let redraw =
            |_: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            };
        let subscriptions = vec![
            cx.subscribe(&label, redraw),
            cx.subscribe(&destination, redraw),
        ];
        let mode = rotating
            .as_ref()
            .map_or(ForwardingMode::Encrypted, |r| r.mode);
        Self {
            account_id,
            address_id,
            email,
            rotating,
            mode,
            label,
            destination,
            understood: false,
            busy: false,
            error: None,
            target: String::new(),
            submitted: String::new(),
            reveal: None,
            _subscriptions: subscriptions,
        }
    }

    fn plain(&self) -> bool {
        self.mode == ForwardingMode::Plain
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

    fn target(&self, cx: &Context<Self>) -> String {
        match &self.rotating {
            Some(r) => r.destination.clone(),
            None => self
                .destination
                .read(cx)
                .value()
                .trim()
                .to_lowercase()
                .chars()
                .take(DESTINATION_MAX)
                .collect(),
        }
    }

    fn can_continue(&self, cx: &Context<Self>) -> bool {
        if self.busy || !self.understood {
            return false;
        }
        if self.rotating.is_some() {
            return true;
        }
        let target = self.target(cx);
        !self.name(cx).is_empty() && plausible_email(&target) && target != self.email.to_lowercase()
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
        if !self.can_continue(cx) {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let (account_id, address_id, email) = (
            self.account_id.clone(),
            self.address_id.clone(),
            self.email.clone(),
        );
        let rotating = self.rotating.clone();
        let label = self.name(cx);
        let target = self.target(cx);
        let mode = self.mode;
        self.target = target.clone();
        self.submitted = self
            .rotating
            .as_ref()
            .map_or_else(|| label.clone(), |r| r.label.clone());
        task::run_in(
            window,
            cx,
            async move {
                match rotating {
                    Some(current) => {
                        delegates::rotate_forwarding(
                            &core,
                            &account_id,
                            &address_id,
                            &email,
                            &current,
                        )
                        .await
                    }
                    None => {
                        delegates::create_forwarding(
                            &core,
                            &account_id,
                            &address_id,
                            ForwardingSetup {
                                address: &email,
                                label: &label,
                                destination: &target,
                                mode,
                            },
                        )
                        .await
                    }
                }
            },
            |this, result, window, cx| {
                this.busy = false;
                match result {
                    Ok(None) => {
                        cx.emit(CeremonyEvent::Closed);
                    }
                    Ok(Some(key)) => {
                        let file = key_reveal::file_name("thelemail-forwarding-key", &this.email);
                        let reveal = cx.new(|cx| {
                            KeyReveal::new(
                                key.private_key_armored,
                                key.key_fingerprint_hex,
                                file,
                                window,
                                cx,
                            )
                        });
                        cx.observe(&reveal, |_, _, cx| cx.notify()).detach();
                        this.reveal = Some(reveal);
                    }
                    Err(err) => {
                        tracing::warn!("forwarding ceremony: {err:?}");
                        this.error = Some(error_text(&err, m::settings_forwarding_setup_failed()));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn setup_step(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let plain = self.plain();
        let mut body = pane();
        match &self.rotating {
            Some(r) => {
                let lede = m::settings_forwarding_replace_lede(&r.label, &r.destination);
                body = body.child(Spans::new(&lede).text("forwarding-lede", &theme));
            }
            None => {
                let lede = m::settings_forwarding_new_lede(&self.email);
                let this = cx.weak_entity();
                body = body
                    .child(Spans::new(&lede).text("forwarding-lede", &theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(FieldLabel::new(m::settings_forwarding_where()).theme(theme))
                            .child(
                                Segmented::new(
                                    "forwarding-mode",
                                    vec![
                                        SegmentOption::new(
                                            ENCRYPTED,
                                            m::settings_forwarding_mode_encrypted(),
                                        ),
                                        SegmentOption::new(
                                            PLAIN,
                                            m::settings_forwarding_mode_plain(),
                                        ),
                                    ],
                                )
                                .label(m::settings_forwarding_where())
                                .value(Some(if plain { PLAIN } else { ENCRYPTED }))
                                .disabled(self.busy)
                                .theme(theme)
                                .on_change(move |value, _, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        this.mode = if value.as_ref() == PLAIN {
                                            ForwardingMode::Plain
                                        } else {
                                            ForwardingMode::Encrypted
                                        };
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                                    "forwarding-mode-hint".into(),
                                    if plain {
                                        m::settings_forwarding_plain_hint()
                                    } else {
                                        m::settings_forwarding_encrypted_hint()
                                    }
                                    .into(),
                                )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                TextField::new("forwarding-label", &self.label)
                                    .label(m::settings_forwarding_name_label())
                                    .disabled(self.busy)
                                    .theme(theme),
                            )
                            .child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                                "forwarding-name-hint".into(),
                                m::settings_forwarding_name_hint().into(),
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                TextField::new("forwarding-destination", &self.destination)
                                    .label(m::settings_forwarding_to_label())
                                    .disabled(self.busy)
                                    .theme(theme),
                            )
                            .child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                                "forwarding-to-hint".into(),
                                m::settings_forwarding_to_hint().into(),
                            ))),
                    );
            }
        }
        let email = self.email.as_str();
        let lines = if plain {
            vec![
                (
                    IconName::Eye,
                    m::settings_forwarding_point_plain_readable().to_owned(),
                ),
                (
                    IconName::Inbox,
                    m::settings_forwarding_point_after_confirm().to_owned(),
                ),
                (
                    IconName::LockKeyhole,
                    m::settings_forwarding_point_plain_no_send(email),
                ),
                (
                    IconName::PaperPlane,
                    m::settings_forwarding_point_plain_limits().to_owned(),
                ),
            ]
        } else {
            vec![
                (
                    IconName::Eye,
                    m::settings_forwarding_point_key_readable().to_owned(),
                ),
                (
                    IconName::Inbox,
                    m::settings_forwarding_point_after_confirm().to_owned(),
                ),
                (
                    IconName::LockKeyhole,
                    m::settings_forwarding_point_key_no_send(email),
                ),
                (
                    IconName::PaperPlane,
                    m::settings_forwarding_point_key_limits(email),
                ),
            ]
        };
        let ack_label = match &self.rotating {
            Some(r) => m::settings_forwarding_ack_named(&r.label),
            None if plain => m::settings_forwarding_ack_plain().to_owned(),
            None => m::settings_forwarding_ack_system().to_owned(),
        };
        let ack = cx.weak_entity();
        body.child(points(lines, theme))
            .child(
                Checkbox::new("forwarding-ack")
                    .checked(self.understood)
                    .label(ack_label)
                    .disabled(self.busy)
                    .theme(theme)
                    .on_change(move |mark: Mark, _, cx| {
                        let _ = ack.update(cx, |this, cx| {
                            this.understood = mark == Mark::On;
                            cx.notify();
                        });
                    }),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(error_line("forwarding-error", error, theme))
            })
            .into_any_element()
    }

    fn save_step(&self, reveal: Entity<KeyReveal>, theme: Theme) -> AnyElement {
        let link = m::settings_forwarding_link_sent(&self.target);
        pane()
            .child(div().child(Text::new(
                "forwarding-key-once".into(),
                m::settings_forwarding_key_once(&self.submitted).into(),
            )))
            .when(self.rotating.is_none(), |el| {
                el.child(Spans::new(&link).text("forwarding-link-sent", &theme))
            })
            .child(reveal)
            .into_any_element()
    }
}

impl Render for ForwardingCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let step = usize::from(self.reveal.is_some());
        let title: SharedString = match (&self.reveal, &self.rotating) {
            (Some(_), _) => m::settings_forwarding_save_key_title().into(),
            (None, Some(r)) => m::settings_forwarding_replace_title(&r.label).into(),
            (None, None) => m::settings_forwarding_new_title(&self.email).into(),
        };
        let steps = (!self.plain()).then(|| {
            (
                vec![
                    m::settings_forwarding_step_setup(),
                    m::settings_forwarding_step_save(),
                ],
                step,
            )
        });
        let close = cx.weak_entity();
        let dialog = shell(
            "forwarding-ceremony",
            IconName::Share,
            m::settings_forwarding_title(),
            title,
            steps,
            theme,
        )
        .on_close(move |window, cx| {
            let _ = close.update(cx, |this, cx| this.close(window, cx));
        });
        let this = cx.weak_entity();
        match self.reveal.clone() {
            None => {
                let ready = self.can_continue(cx);
                let cancel = this.clone();
                dialog
                    .child(self.setup_step(theme, cx))
                    .footer(
                        Button::new("forwarding-cancel")
                            .variant(Variant::Neutral)
                            .label(m::common_cancel())
                            .disabled(self.busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = cancel.update(cx, |this, cx| this.close(window, cx));
                            }),
                    )
                    .footer(
                        Button::new("forwarding-submit")
                            .primary()
                            .label(if self.busy {
                                m::settings_forwarding_setting_up()
                            } else if self.rotating.is_some() {
                                m::settings_forwarding_make_key()
                            } else {
                                m::settings_forwarding_submit()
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
                dialog.child(self.save_step(reveal, theme)).footer(
                    Button::new("forwarding-done")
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

#[cfg(test)]
mod tests {
    use super::plausible_email;

    #[test]
    fn destinations_follow_the_web_shape_check() {
        for ok in ["support@helpdesk.example", "a@b.c", "zoë@exämple.test"] {
            assert!(plausible_email(ok), "{ok}");
        }
        for bad in [
            "", "support", "a@b", "@b.c", "a@.c", "a@b.", "a b@c.d", "a@b@c.d",
        ] {
            assert!(!plausible_email(bad), "{bad}");
        }
    }
}
