use gpui_kit::{
    AnyElement, Context, ElementId, EventEmitter, IntoElement, ParentElement, Render, SharedString,
    Styled, Text, Window, div,
};
use thelemail_core::account_keys::{self, Overview, RotateError, Rotated};
use thelemail_core::api::me::Me;
use thelemail_core::trust::format::fingerprint_hex;
use thelemail_i18n::m;
use thelemail_ui::auth::WorkSteps;
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::field::FieldLabel;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_MD};
use thelemail_ui::zoom::px;

use super::keys::rotation_blocker;
use crate::account_head::blocked_message;
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, done_screen, error_line, pane, shell};
use crate::settings::task;

pub fn rotate_message(err: RotateError) -> Option<&'static str> {
    Some(match err {
        RotateError::Cancelled => return None,
        RotateError::Head(blocked) => blocked_message(blocked),
        RotateError::SignIn => m::settings_security_rotate_blocked_sign_in(),
        RotateError::History => m::settings_ceremony_keys_err_history(),
        RotateError::Locked => m::settings_ceremony_keys_err_locked(),
        RotateError::Unavailable => m::settings_ceremony_keys_err_unavailable(),
        RotateError::TooSoon => m::settings_ceremony_keys_err_too_soon(),
        RotateError::NotSaved => m::settings_ceremony_keys_err_not_saved(),
        RotateError::Failed => m::settings_ceremony_keys_err_failed(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Intro,
    Run,
    Done,
}

pub struct KeysCeremony {
    account_id: String,
    overview: Option<Overview>,
    step: Step,
    progress: usize,
    busy: bool,
    error: Option<&'static str>,
    result: Option<Rotated>,
}

impl EventEmitter<CeremonyEvent> for KeysCeremony {}

impl KeysCeremony {
    pub fn new(account_id: String, cx: &mut Context<Self>) -> Self {
        let core = cx.global::<Services>().core().clone();
        let id = account_id.clone();
        task::run(
            cx,
            async move { account_keys::overview(&core, &id).await },
            |this, overview, cx| {
                this.overview = Some(overview);
                cx.notify();
            },
        )
        .detach();
        Self {
            account_id,
            overview: None,
            step: Step::Intro,
            progress: 0,
            busy: false,
            error: None,
            result: None,
        }
    }

    fn profile(&self, cx: &Context<Self>) -> Option<Me> {
        cx.global::<Services>()
            .core()
            .account()
            .profile(&self.account_id)
            .data()
            .cloned()
    }

    fn current(&self) -> Option<&str> {
        self.overview
            .as_ref()
            .and_then(|o| o.current.as_ref())
            .map(|k| k.fingerprint_hex.as_str())
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blocked = rotation_blocker(self.overview.as_ref(), self.profile(cx).as_ref());
        if self.busy || blocked.is_some() {
            return;
        }
        self.busy = true;
        self.error = None;
        self.progress = 0;
        self.step = Step::Run;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let (tx, rx) = async_channel::unbounded::<usize>();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    this.progress = this.progress.max(step);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        task::run_in(
            window,
            cx,
            async move {
                account_keys::rotate(&core, &account_id, move |step| {
                    let _ = tx.try_send(step);
                })
                .await
            },
            |this, result, _, cx| {
                this.busy = false;
                match result {
                    Ok(rotated) => {
                        this.progress = 4;
                        this.result = Some(rotated);
                        this.step = Step::Done;
                    }
                    Err(RotateError::Cancelled) => this.step = Step::Intro,
                    Err(err) => {
                        tracing::warn!("key rotation: {err}");
                        this.error = rotate_message(err);
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(CeremonyEvent::Closed);
        }
    }
}

fn fingerprint_field(label: &'static str, hex: &str, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(FieldLabel::new(label).theme(theme))
        .child(
            div()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(RADIUS_MD))
                .bg(theme.color(ColorToken::BgSunken))
                .border_1()
                .border_color(theme.color(ColorToken::Border))
                .font_family(FONT_MONO.name)
                .text_size(px(12.0 * FONT_MONO.size_adjust))
                .text_color(theme.color(ColorToken::Fg))
                .child(Text::new(
                    ElementId::Name(format!("fingerprint-{hex}").into()),
                    fingerprint_hex(hex).into(),
                )),
        )
}

impl KeysCeremony {
    fn intro(&self, blocked: Option<&'static str>, theme: Theme) -> AnyElement {
        let point = |id: &'static str, icon: IconName, text: &'static str| {
            div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(
                    div().pt(px(2.0)).child(
                        Icon::hidden(icon)
                            .size(16.0)
                            .color(theme.color(ColorToken::Pine700)),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Text::new(id.into(), text.into())),
                )
        };
        let current: AnyElement = match self.current() {
            Some(hex) => {
                fingerprint_field(m::settings_ceremony_keys_current_fingerprint(), hex, theme)
                    .into_any_element()
            }
            None => div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    FieldLabel::new(m::settings_ceremony_keys_current_fingerprint()).theme(theme),
                )
                .child(
                    div()
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "fingerprint-state".into(),
                            if self.overview.is_some() {
                                m::settings_security_fingerprint_locked()
                            } else {
                                m::common_loading()
                            }
                            .into(),
                        )),
                )
                .into_any_element(),
        };
        pane()
            .child(div().child(Text::new(
                "lede".into(),
                m::settings_ceremony_keys_lede().into(),
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(point(
                        "point-readable",
                        IconName::Check,
                        m::settings_ceremony_keys_point_readable(),
                    ))
                    .child(point(
                        "point-fingerprint",
                        IconName::CircleInfo,
                        m::settings_ceremony_keys_point_fingerprint(),
                    ))
                    .child(point(
                        "point-devices",
                        IconName::LaptopMobile,
                        m::settings_ceremony_keys_point_devices(),
                    ))
                    .child(point(
                        "point-old-apps",
                        IconName::TriangleExclamation,
                        m::settings_ceremony_keys_point_old_apps(),
                    )),
            )
            .child(current)
            .children(blocked.map(|text| error_line("kc-blocked", text, theme)))
            .into_any_element()
    }

    fn footer(&self, blocked: bool, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let cancel = |id: &'static str| {
            let this = this.clone();
            Button::new(id)
                .variant(Variant::Neutral)
                .label(m::common_cancel())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.close(cx));
                })
                .into_any_element()
        };
        let go = |id: &'static str, label: &'static str, enabled: bool| {
            let this = this.clone();
            Button::new(id)
                .primary()
                .icon(IconName::ArrowsRotate)
                .label(label)
                .disabled(!enabled)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.start(window, cx));
                })
                .into_any_element()
        };
        match self.step {
            Step::Intro => vec![
                cancel("kc-cancel"),
                go(
                    "kc-rotate",
                    m::settings_ceremony_keys_rotate(),
                    !blocked && self.current().is_some(),
                ),
            ],
            Step::Run if self.error.is_some() => vec![
                cancel("kc-cancel-run"),
                go("kc-retry", m::common_retry(), true),
            ],
            Step::Run => Vec::new(),
            Step::Done => {
                let done = this.clone();
                vec![
                    Button::new("kc-done")
                        .primary()
                        .label(m::common_done())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let _ = done.update(cx, |_, cx| cx.emit(CeremonyEvent::Completed));
                        })
                        .into_any_element(),
                ]
            }
        }
    }
}

impl Render for KeysCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let blocked = rotation_blocker(self.overview.as_ref(), self.profile(cx).as_ref());
        let body = match self.step {
            Step::Intro => self.intro(blocked, theme),
            Step::Run => pane()
                .child(div().child(Text::new(
                    "progress".into(),
                    m::settings_ceremony_keys_progress().into(),
                )))
                .child(
                    WorkSteps::new(
                        "kc-run",
                        [
                            m::settings_ceremony_keys_line_generate(),
                            m::settings_ceremony_keys_line_endorse(),
                            m::settings_ceremony_keys_line_publish(),
                            m::settings_ceremony_keys_line_save(),
                        ]
                        .into_iter()
                        .map(SharedString::from)
                        .collect(),
                        self.progress,
                    )
                    .failed(self.error.is_some())
                    .theme(theme),
                )
                .children(self.error.map(|text| error_line("kc-error", text, theme)))
                .into_any_element(),
            Step::Done => {
                let result = self.result.clone();
                done_screen(
                    IconName::KeySkeleton,
                    m::settings_ceremony_keys_done_title(),
                    m::settings_ceremony_keys_done_desc(),
                    theme,
                )
                .children(result.iter().flat_map(|r| {
                    let mut fields = vec![
                        div()
                            .w_full()
                            .text_left()
                            .mt(px(8.0))
                            .child(fingerprint_field(
                                m::settings_ceremony_keys_new_fingerprint(),
                                &r.current,
                                theme,
                            ))
                            .into_any_element(),
                    ];
                    if !r.previous.is_empty() {
                        fields.push(
                            div()
                                .w_full()
                                .text_left()
                                .child(fingerprint_field(
                                    m::settings_ceremony_keys_previous_fingerprint(),
                                    &r.previous,
                                    theme,
                                ))
                                .into_any_element(),
                        );
                    }
                    fields
                }))
                .into_any_element()
            }
        };
        let footer = self.footer(blocked.is_some(), theme, cx);
        let close = cx.weak_entity();
        let mut dialog = shell(
            "keys-ceremony",
            IconName::KeySkeleton,
            m::settings_ceremony_keys_eyebrow(),
            m::settings_ceremony_keys_title(),
            Some((
                vec![
                    m::settings_ceremony_keys_step_rotate(),
                    m::settings_ceremony_keys_step_publish(),
                    m::settings_ceremony_keys_step_done(),
                ],
                match self.step {
                    Step::Intro => 0,
                    Step::Run => 1,
                    Step::Done => 2,
                },
            )),
            theme,
        )
        .child(body)
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        });
        for item in footer {
            dialog = dialog.footer(item);
        }
        dialog
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declined_reauth_shows_nothing_and_the_rest_say_why() {
        assert_eq!(rotate_message(RotateError::Cancelled), None);
        assert_eq!(
            rotate_message(RotateError::TooSoon),
            Some(m::settings_ceremony_keys_err_too_soon())
        );
        assert_eq!(
            rotate_message(RotateError::History),
            Some(m::settings_ceremony_keys_err_history())
        );
    }
}
