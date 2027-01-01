use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement, Render,
    Styled, Subscription, Text, Window, div,
};
use thelemail_core::credential_migration::ChangeError;
use thelemail_core::credential_migration::passkey::{
    Enrolment, PasskeyError, PasskeyStep, start_enrolment,
};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::field::{FieldLabel, TextField};
use thelemail_ui::icon_tile::IconTile;
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::{Ctx, Launch, Method, date_style};
use crate::account_head::blocked_message;
use crate::services::Services;
use crate::settings::account::points;
use crate::settings::ceremony::{CeremonyEvent, done_screen, pane, shell};
use crate::settings::task;
use crate::webauthn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Create,
    Evaluate,
    Confirm,
    Done,
    Unfit,
}

impl From<PasskeyStep> for Step {
    fn from(step: PasskeyStep) -> Self {
        match step {
            PasskeyStep::Create => Self::Create,
            PasskeyStep::Evaluate => Self::Evaluate,
            PasskeyStep::Confirm => Self::Confirm,
            PasskeyStep::Done => Self::Done,
        }
    }
}

fn change_message(err: &ChangeError) -> &'static str {
    match err {
        ChangeError::Head(blocked) => blocked_message(*blocked),
        ChangeError::Locked => m::settings_ceremony_password_err_locked(),
        ChangeError::ConfirmNeeded => m::settings_passkey_err_confirm_needed(),
        ChangeError::RateLimited => m::settings_security_rate_limited(),
        ChangeError::Unconfirmed => m::settings_passkey_err_unconfirmed(),
        ChangeError::Expired | ChangeError::Rejected | ChangeError::Server => {
            m::settings_passkey_err_failed()
        }
    }
}

pub struct PasskeyCeremony {
    ctx: Ctx,
    step: Step,
    name: Entity<InputState>,
    enrolment: Option<Enrolment>,
    busy: bool,
    error: Option<&'static str>,
    open: Arc<()>,
    runtime: tokio::runtime::Handle,
    _subscription: Subscription,
}

impl EventEmitter<CeremonyEvent> for PasskeyCeremony {}

impl PasskeyCeremony {
    pub fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let style = date_style(&ctx.account_id, cx);
        let now = jiff::Timestamp::now().as_millisecond();
        let default = webauthn::default_key_name(false, now, &style);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(default));
        name.update(cx, |s, cx| s.focus(window, cx));
        let subscription = cx.subscribe_in(
            &name,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.advance(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        Self {
            ctx,
            step: Step::Create,
            name,
            enrolment: None,
            busy: false,
            error: None,
            open: Arc::new(()),
            runtime: cx.global::<Services>().runtime().clone(),
            _subscription: subscription,
        }
    }

    fn name_value(&self, cx: &Context<Self>) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn named(&self, cx: &Context<Self>) -> bool {
        let length = self.name_value(cx).chars().count();
        (1..=webauthn::KEY_NAME_MAX_LENGTH).contains(&length)
    }

    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let waiting = matches!(self.step, Step::Create | Step::Evaluate | Step::Confirm);
        if self.busy || !waiting || !self.named(cx) {
            return;
        }
        let anchor = match webauthn::anchor(window) {
            Ok(anchor) => anchor,
            Err(err) => {
                self.error = webauthn::message(&err);
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let held = self.enrolment.take();
        let name = self.name_value(cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        let open = Arc::downgrade(&self.open);
        let work = async move {
            let mut enrolment = match held {
                Some(enrolment) => enrolment,
                None => match start_enrolment(&core, &account_id).await {
                    Ok(enrolment) => enrolment,
                    Err(err) => return (None, Err(err.into())),
                },
            };
            let result = if open.strong_count() == 0 {
                Err(webauthn::Error::Cancelled.into())
            } else {
                enrolment.advance(&anchor, &name).await
            };
            if open.strong_count() == 0 {
                enrolment.abandon().await;
                return (None, result);
            }
            (Some(enrolment), result)
        };
        task::run_in(window, cx, work, |this, (enrolment, result), _, cx| {
            this.busy = false;
            this.enrolment = enrolment;
            this.advanced(result);
            cx.notify();
        })
        .detach();
    }

    fn advanced(&mut self, result: Result<PasskeyStep, PasskeyError>) {
        match result {
            Ok(step) => self.step = step.into(),
            Err(PasskeyError::Prompt(err)) => self.error = webauthn::message(&err),
            Err(PasskeyError::CannotUnlock) => {
                self.enrolment = None;
                self.step = Step::Unfit;
            }
            Err(PasskeyError::Change(err)) => {
                tracing::warn!("passkeys: adding a passkey failed: {err}");
                self.error = Some(change_message(&err));
                if err != ChangeError::Unconfirmed {
                    self.enrolment = None;
                    self.step = Step::Create;
                }
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        cx.emit(match self.step {
            Step::Done => CeremonyEvent::Completed,
            _ => CeremonyEvent::Closed,
        });
    }

    fn problem(&self, theme: Theme) -> Status {
        Status::new("passkey-error")
            .slot()
            .tone(if self.error.is_some() {
                Tone::Bad
            } else {
                Tone::Hint
            })
            .text(self.error.unwrap_or_default())
            .theme(theme)
    }

    fn name_pane(&self, theme: Theme, cx: &Context<Self>) -> AnyElement {
        let named = self.named(cx);
        pane()
            .child(div().child(Text::new(
                "passkey-lede".into(),
                m::settings_passkey_lede().into(),
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        FieldLabel::new(m::settings_ceremony_twofa_key_name_label())
                            .theme(theme)
                            .control(
                                TextField::new("passkey-name", &self.name)
                                    .label(m::settings_ceremony_twofa_key_name_label())
                                    .invalid(!named)
                                    .disabled(self.busy)
                                    .theme(theme),
                            ),
                    )
                    .child(
                        Status::new("passkey-name-hint")
                            .tone(if named { Tone::Hint } else { Tone::Bad })
                            .text(if named {
                                m::settings_passkey_name_hint()
                            } else {
                                m::settings_passkey_name_required()
                            })
                            .theme(theme),
                    ),
            )
            .child(points(
                "passkey-points",
                vec![
                    (
                        IconName::Sync,
                        m::settings_passkey_point_synced().to_owned(),
                    ),
                    (
                        IconName::Support,
                        m::settings_passkey_point_kit().to_owned(),
                    ),
                ],
                false,
                theme,
            ))
            .child(self.problem(theme))
            .into_any_element()
    }

    fn use_pane(&self, theme: Theme) -> AnyElement {
        let text = if self.step == Step::Evaluate {
            m::desktop_passkey_evaluate()
        } else {
            m::settings_passkey_confirm()
        };
        pane()
            .items_center()
            .child(IconTile::new(
                IconName::Passkey,
                72.0,
                40.0,
                theme.color(ColorToken::Pine100),
                theme.color(ColorToken::Pine700),
            ))
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_color(theme.color(ColorToken::Fg))
                    .child(Text::new("passkey-use".into(), text.into())),
            )
            .child(self.problem(theme))
            .into_any_element()
    }

    fn body(&self, theme: Theme, cx: &Context<Self>) -> AnyElement {
        match self.step {
            Step::Create => self.name_pane(theme, cx),
            Step::Evaluate | Step::Confirm => self.use_pane(theme),
            Step::Done => done_screen(
                IconName::Check,
                m::settings_passkey_done_title(),
                m::settings_passkey_done_desc(self.name_value(cx)),
                theme,
            )
            .into_any_element(),
            Step::Unfit => done_screen(
                IconName::Warning,
                m::settings_passkey_unfit_title(),
                m::settings_passkey_unfit_desc(),
                theme,
            )
            .into_any_element(),
        }
    }

    fn footer(&self, theme: Theme, cx: &Context<Self>) -> Vec<AnyElement> {
        let close = cx.weak_entity();
        let go = close.clone();
        let leave = |label: &'static str| {
            Button::new("passkey-close")
                .variant(Variant::Neutral)
                .label(label)
                .disabled(self.busy)
                .theme(theme)
        };
        match self.step {
            Step::Done => vec![
                Button::new("passkey-done")
                    .primary()
                    .label(m::common_done())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = close.update(cx, |this, cx| this.close(cx));
                    })
                    .into_any_element(),
            ],
            Step::Unfit => vec![
                leave(m::common_close())
                    .on_click(move |_, _, cx| {
                        let _ = close.update(cx, |this, cx| this.close(cx));
                    })
                    .into_any_element(),
                Button::new("passkey-factor")
                    .primary()
                    .label(m::settings_passkey_unfit_factor())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let Ok(ctx) = go.read_with(cx, |this, _| this.ctx.clone()) else {
                            return;
                        };
                        ctx.launch(Launch::TwoFactor(Some(Method::Device)), window, cx);
                    })
                    .into_any_element(),
            ],
            Step::Create | Step::Evaluate | Step::Confirm => vec![
                leave(m::common_cancel())
                    .on_click(move |_, _, cx| {
                        let _ = close.update(cx, |this, cx| this.close(cx));
                    })
                    .into_any_element(),
                Button::new("passkey-next")
                    .primary()
                    .label(if self.step == Step::Create {
                        m::settings_passkey_create()
                    } else {
                        m::auth_passkey_use()
                    })
                    .busy(self.busy)
                    .busy_label(m::auth_passkey_waiting())
                    .disabled(!self.named(cx))
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let _ = go.update(cx, |this, cx| this.advance(window, cx));
                    })
                    .into_any_element(),
            ],
        }
    }
}

impl Drop for PasskeyCeremony {
    fn drop(&mut self) {
        if let Some(enrolment) = self.enrolment.take() {
            self.runtime.spawn(enrolment.abandon());
        }
    }
}

impl Render for PasskeyCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let position = match self.step {
            Step::Create | Step::Unfit => 0,
            Step::Evaluate | Step::Confirm => 1,
            Step::Done => 2,
        };
        let steps = (self.step != Step::Unfit).then(|| {
            (
                vec![
                    m::settings_passkey_step_name(),
                    m::settings_passkey_step_confirm(),
                    m::common_done(),
                ],
                position,
            )
        });
        let close = cx.weak_entity();
        let mut dialog = shell(
            "passkey-ceremony",
            IconName::Passkey,
            m::settings_passkeys_title(),
            m::settings_passkeys_add(),
            steps,
            theme,
        )
        .child(self.body(theme, cx))
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        });
        for item in self.footer(theme, cx) {
            dialog = dialog.footer(item);
        }
        dialog
    }
}
