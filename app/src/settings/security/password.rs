use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement, Render,
    SharedString, Subscription, Text, Window, div,
};
use thelemail_core::api::session::{CodeKind, TwoFactorMethod};
use thelemail_core::password::{self, Confirmation, Requirements};
use thelemail_core::security::{self, ChangeError, ChangeToken, CodeError, Verified, VerifyError};
use thelemail_i18n::m;
use thelemail_ui::auth::{PasswordChecks, WorkSteps};
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::feedback::Note;
use thelemail_ui::field::{FieldLabel, PasswordField, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::{ActiveTokens, Theme};
use zeroize::Zeroizing;

use crate::account_head::blocked_message;
use crate::reauth::{Mode, code_ready, normalize_code};
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, done_screen, error_line, pane, shell};
use crate::settings::task;
use crate::webauthn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Verify,
    TwoFactor,
    NewPassword,
    Run,
    Done,
}

pub fn verify_message(err: VerifyError) -> &'static str {
    match err {
        VerifyError::Upgrade => m::settings_ceremony_twofa_err_upgrade(),
        VerifyError::Password => m::settings_ceremony_password_err_incorrect(),
        VerifyError::Locked => m::settings_ceremony_password_err_rate_limited(),
        VerifyError::Network => m::settings_ceremony_password_err_verify_network(),
    }
}

pub fn code_message(err: CodeError) -> &'static str {
    match err {
        CodeError::Rejected => m::settings_ceremony_password_err_twofa_failed(),
        CodeError::Locked => m::settings_ceremony_password_err_rate_limited(),
        CodeError::Unexpected => m::settings_ceremony_password_err_unexpected_restart(),
        CodeError::Network => m::common_something_went_wrong(),
    }
}

pub fn change_message(err: ChangeError) -> &'static str {
    match err {
        ChangeError::Head(blocked) => blocked_message(blocked),
        ChangeError::Locked => m::settings_ceremony_password_err_locked(),
        ChangeError::Expired => m::settings_ceremony_password_err_expired(),
        ChangeError::Rejected => m::settings_ceremony_password_err_rejected(),
        ChangeError::RateLimited => m::settings_ceremony_password_err_rate_limited_then(),
        ChangeError::Server => m::settings_ceremony_password_err_update_server(),
        ChangeError::Unconfirmed => m::settings_ceremony_password_err_dropped(),
    }
}

pub struct PasswordCeremony {
    account_id: String,
    phase: Phase,
    current: Entity<PasswordField>,
    fresh: Entity<PasswordField>,
    confirm: Entity<PasswordField>,
    code: Entity<InputState>,
    pending: Option<(Zeroizing<String>, Vec<TwoFactorMethod>)>,
    had_two_factor: bool,
    mode: Mode,
    token: Option<Arc<ChangeToken>>,
    busy: bool,
    error: Option<&'static str>,
    progress: usize,
    retryable: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for PasswordCeremony {}

fn field(
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<PasswordCeremony>,
) -> Entity<PasswordField> {
    cx.new(|cx| {
        PasswordField::new(id, window, cx)
            .label(label)
            .placeholder(placeholder)
    })
}

impl PasswordCeremony {
    pub fn new(account_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let current = field(
            "pwc-current",
            m::settings_ceremony_password_current(),
            m::settings_ceremony_password_current_placeholder(),
            window,
            cx,
        );
        let fresh = field(
            "pwc-new",
            m::settings_ceremony_password_new(),
            m::settings_ceremony_password_new_placeholder(),
            window,
            cx,
        );
        let confirm = field(
            "pwc-confirm",
            m::settings_ceremony_password_confirm(),
            m::settings_ceremony_password_confirm_placeholder(),
            window,
            cx,
        );
        let code = cx.new(|cx| InputState::new(window, cx));
        let mut subscriptions = Vec::new();
        for (state, enter) in [
            (current.read(cx).state().clone(), Phase::Verify),
            (fresh.read(cx).state().clone(), Phase::NewPassword),
            (confirm.read(cx).state().clone(), Phase::NewPassword),
        ] {
            subscriptions.push(cx.subscribe_in(
                &state,
                window,
                move |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } if this.phase == enter => {
                        this.primary(window, cx)
                    }
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &code,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let raw = state.read(cx).value();
                    let clean = normalize_code(this.mode, &raw);
                    if clean != raw.as_ref() {
                        state.update(cx, |s, cx| s.set_value(clean, window, cx));
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.primary(window, cx),
                _ => {}
            },
        ));
        let state = current.read(cx).state().clone();
        state.update(cx, |s, cx| s.focus(window, cx));
        Self {
            account_id,
            phase: Phase::Verify,
            current,
            fresh,
            confirm,
            code,
            pending: None,
            had_two_factor: false,
            mode: Mode::Totp,
            token: None,
            busy: false,
            error: None,
            progress: 0,
            retryable: true,
            _subscriptions: subscriptions,
        }
    }

    fn value(field: &Entity<PasswordField>, cx: &Context<Self>) -> Zeroizing<String> {
        Zeroizing::new(field.read(cx).state().read(cx).value().to_string())
    }

    fn clear(field: &Entity<PasswordField>, window: &mut Window, cx: &mut Context<Self>) {
        let state = field.read(cx).state().clone();
        state.update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn methods(&self) -> &[TwoFactorMethod] {
        self.pending.as_ref().map_or(&[], |(_, m)| m.as_slice())
    }

    fn has(&self, method: &TwoFactorMethod) -> bool {
        self.methods().contains(method)
    }

    fn new_ready(&self, cx: &Context<Self>) -> bool {
        let fresh = Self::value(&self.fresh, cx);
        let confirm = Self::value(&self.confirm, cx);
        let current = Self::value(&self.current, cx);
        Requirements::of(&fresh).all_met()
            && password::confirmation(&fresh, &confirm) == Confirmation::Matches
            && *fresh != *current
    }

    fn primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Verify => self.verify(window, cx),
            Phase::TwoFactor => self.submit_code(window, cx),
            Phase::NewPassword => self.change(window, cx),
            Phase::Run | Phase::Done => {}
        }
    }

    fn verify(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = Self::value(&self.current, cx);
        if self.busy || current.is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        self.current.update(cx, |f, cx| f.set_disabled(true, cx));
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move { security::verify_password(&core, &account_id, &current).await },
            |this, result, window, cx| {
                this.busy = false;
                this.current.update(cx, |f, cx| f.set_disabled(false, cx));
                match result {
                    Ok(Verified::Token(token)) => this.accept(token, window, cx),
                    Ok(Verified::TwoFactor { pending, methods }) => {
                        this.mode = if methods.contains(&TwoFactorMethod::Totp) {
                            Mode::Totp
                        } else {
                            Mode::Backup
                        };
                        this.pending = Some((pending, methods));
                        this.had_two_factor = true;
                        this.phase = Phase::TwoFactor;
                        this.code.update(cx, |s, cx| {
                            s.set_value("", window, cx);
                            s.focus(window, cx);
                        });
                    }
                    Err(err) => {
                        tracing::warn!("password change: verify failed: {err}");
                        this.error = Some(verify_message(err));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn accept(&mut self, token: ChangeToken, window: &mut Window, cx: &mut Context<Self>) {
        self.token = Some(Arc::new(token));
        self.pending = None;
        self.phase = Phase::NewPassword;
        let state = self.fresh.read(cx).state().clone();
        state.update(cx, |s, cx| s.focus(window, cx));
    }

    fn submit_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = Zeroizing::new(self.code.read(cx).value().to_string());
        if self.busy || !code_ready(self.mode, &code) {
            return;
        }
        let Some((pending, _)) = &self.pending else {
            return;
        };
        let pending = pending.clone();
        let kind = match self.mode {
            Mode::Totp => CodeKind::Totp,
            Mode::Backup => CodeKind::Backup,
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        task::run_in(
            window,
            cx,
            async move { security::password_second_factor(&core, kind, &pending, &code).await },
            |this, result, window, cx| {
                this.busy = false;
                match result {
                    Ok(token) => this.accept(token, window, cx),
                    Err(err) => {
                        tracing::warn!("password change: two-factor failed: {err}");
                        this.code.update(cx, |s, cx| s.set_value("", window, cx));
                        this.error = Some(code_message(err));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn submit_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.has(&TwoFactorMethod::Webauthn) || !webauthn::supported() {
            return;
        }
        let Some((pending, _)) = &self.pending else {
            return;
        };
        let pending = pending.clone();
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
        let core = cx.global::<Services>().core().clone();
        task::run_in(
            window,
            cx,
            async move {
                let options = security::password_key_challenge(&core, &pending)
                    .await
                    .map_err(|err| Some(code_message(err)))?;
                let credential = webauthn::get(&options, anchor)
                    .await
                    .map_err(|err| webauthn::message(&err))?;
                security::password_second_factor_key(&core, &pending, &credential)
                    .await
                    .map_err(|err| {
                        tracing::warn!("password change: key verify failed: {err}");
                        Some(code_message(err))
                    })
            },
            |this, result, window, cx| {
                this.busy = false;
                match result {
                    Ok(token) => this.accept(token, window, cx),
                    Err(text) => this.error = text,
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn toggle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = match self.mode {
            Mode::Totp => Mode::Backup,
            Mode::Backup => Mode::Totp,
        };
        self.error = None;
        self.code.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    fn change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::NewPassword | Phase::Run) || !self.new_ready(cx) {
            return;
        }
        let Some(token) = self.token.clone() else {
            return;
        };
        let fresh = Self::value(&self.fresh, cx);
        self.phase = Phase::Run;
        self.error = None;
        self.retryable = true;
        self.progress = 0;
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
                security::change_password(&core, &account_id, &token, &fresh, |step| {
                    let _ = tx.try_send(step);
                })
                .await
            },
            |this, result, window, cx| {
                match result {
                    Ok(()) => {
                        this.progress = 4;
                        this.token = None;
                        for field in [&this.current, &this.fresh, &this.confirm] {
                            Self::clear(&field.clone(), window, cx);
                        }
                        this.phase = Phase::Done;
                    }
                    Err(err) => {
                        tracing::warn!("password change: complete failed: {err}");
                        this.error = Some(change_message(err));
                        this.retryable = err.retryable();
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        security::abandon_password_change(cx.global::<Services>().core());
        self.pending = None;
        self.had_two_factor = false;
        self.token = None;
        self.error = None;
        self.progress = 0;
        self.retryable = true;
        self.phase = Phase::Verify;
        Self::clear(&self.current.clone(), window, cx);
        self.code.update(cx, |s, cx| s.set_value("", window, cx));
        let state = self.current.read(cx).state().clone();
        state.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Run && self.error.is_none() {
            return;
        }
        if self.phase == Phase::Done {
            cx.emit(CeremonyEvent::Completed);
            return;
        }
        security::abandon_password_change(cx.global::<Services>().core());
        cx.emit(CeremonyEvent::Closed);
    }

    fn steps(&self) -> (Vec<&'static str>, usize) {
        let mut labels = vec![m::settings_ceremony_password_step_verify()];
        let mut order = vec![Phase::Verify];
        if self.had_two_factor {
            labels.push(m::settings_ceremony_password_step_twofa());
            order.push(Phase::TwoFactor);
        }
        labels.extend([
            m::settings_ceremony_password_step_new(),
            m::settings_ceremony_password_step_rewrap(),
            m::settings_ceremony_password_step_done(),
        ]);
        order.extend([Phase::NewPassword, Phase::Run, Phase::Done]);
        let at = order.iter().position(|p| *p == self.phase).unwrap_or(0);
        (labels, at)
    }

    fn body(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let error = self.error.map(|text| error_line("pwc-error", text, theme));
        match self.phase {
            Phase::Verify => pane()
                .child(div().child(Text::new(
                    "pwc-verify-lede".into(),
                    m::settings_ceremony_password_verify_lede().into(),
                )))
                .child(
                    FieldLabel::new(m::settings_ceremony_password_current())
                        .theme(theme)
                        .control(self.current.clone()),
                )
                .children(error)
                .into_any_element(),
            Phase::TwoFactor => {
                let has_totp = self.has(&TwoFactorMethod::Totp);
                let has_backup = self.has(&TwoFactorMethod::BackupCode);
                let label = match self.mode {
                    Mode::Totp => m::settings_ceremony_password_authenticator_code(),
                    Mode::Backup => m::settings_ceremony_password_backup_code(),
                };
                pane()
                    .child(div().child(Text::new(
                        "pwc-twofa-lede".into(),
                        m::settings_ceremony_password_twofa_lede().into(),
                    )))
                    .when(has_totp || has_backup, |el| {
                        el.child(
                            FieldLabel::new(label).theme(theme).control(
                                TextField::new("pwc-code", &self.code)
                                    .mono()
                                    .label(label)
                                    .disabled(self.busy)
                                    .theme(theme),
                            ),
                        )
                    })
                    .when(
                        self.has(&TwoFactorMethod::Webauthn) && webauthn::supported(),
                        |el| {
                            let key = this.clone();
                            el.child(
                                div().child(
                                    Button::new("pwc-key")
                                        .ghost()
                                        .size(thelemail_ui::button::Size::Sm)
                                        .icon(IconName::Fingerprint)
                                        .label(m::settings_ceremony_password_use_security_key())
                                        .disabled(self.busy)
                                        .theme(theme)
                                        .on_click(move |_, window, cx| {
                                            let _ = key
                                                .update(cx, |this, cx| this.submit_key(window, cx));
                                        }),
                                ),
                            )
                        },
                    )
                    .when(has_totp && has_backup, |el| {
                        let toggle = this.clone();
                        el.child(
                            div().child(
                                Button::new("pwc-mode")
                                    .ghost()
                                    .size(thelemail_ui::button::Size::Sm)
                                    .label(match self.mode {
                                        Mode::Totp => m::settings_ceremony_password_use_backup(),
                                        Mode::Backup => {
                                            m::settings_ceremony_password_use_authenticator()
                                        }
                                    })
                                    .disabled(self.busy)
                                    .theme(theme)
                                    .on_click(move |_, window, cx| {
                                        let _ = toggle
                                            .update(cx, |this, cx| this.toggle_mode(window, cx));
                                    }),
                            ),
                        )
                    })
                    .children(error)
                    .into_any_element()
            }
            Phase::NewPassword => {
                let fresh = Self::value(&self.fresh, cx);
                let confirm = Self::value(&self.confirm, cx);
                let current = Self::value(&self.current, cx);
                let requirements = Requirements::of(&fresh);
                let strength = password::strength(&fresh);
                let differs = !fresh.is_empty() && *fresh != *current;
                let mismatch = password::confirmation(&fresh, &confirm) == Confirmation::Mismatch;
                pane()
                    .child(
                        FieldLabel::new(m::settings_ceremony_password_new())
                            .theme(theme)
                            .control(self.fresh.clone()),
                    )
                    .when(!fresh.is_empty(), |el| {
                        el.child(
                            PasswordChecks::new(
                                "pwc-checks",
                                strength.score(),
                                crate::recover::strength_label(strength, requirements),
                            )
                            .check(
                                m::auth_password_req_length(password::MIN_LENGTH),
                                requirements.long_enough,
                            )
                            .check(m::auth_password_req_not_common(), requirements.uncommon)
                            .check(m::settings_ceremony_password_req_differs(), differs)
                            .theme(theme),
                        )
                    })
                    .child(
                        FieldLabel::new(m::settings_ceremony_password_confirm())
                            .theme(theme)
                            .control(self.confirm.clone()),
                    )
                    .when(mismatch, |el| {
                        el.child(error_line(
                            "pwc-mismatch",
                            m::settings_ceremony_password_mismatch(),
                            theme,
                        ))
                    })
                    .child(Note::new("pwc-rewrap").theme(theme).child(Text::new(
                        "pwc-rewrap-text".into(),
                        m::settings_ceremony_password_rewrap_warning().into(),
                    )))
                    .into_any_element()
            }
            Phase::Run => pane()
                .child(div().child(Text::new(
                    "pwc-progress".into(),
                    m::settings_ceremony_password_progress().into(),
                )))
                .child(
                    WorkSteps::new(
                        "pwc-run",
                        [
                            m::settings_ceremony_password_line_derive(),
                            m::settings_ceremony_password_line_reencrypt(),
                            m::settings_ceremony_password_line_server(),
                            m::settings_ceremony_password_line_finalize(),
                        ]
                        .into_iter()
                        .map(SharedString::from)
                        .collect(),
                        self.progress,
                    )
                    .failed(self.error.is_some())
                    .theme(theme),
                )
                .children(error)
                .into_any_element(),
            Phase::Done => done_screen(
                IconName::Lock,
                m::settings_ceremony_password_done_title(),
                m::settings_ceremony_password_done_desc(),
                theme,
            )
            .into_any_element(),
        }
    }

    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let button = |id: &'static str, label: &'static str, variant: Variant| {
            Button::new(id).variant(variant).label(label).theme(theme)
        };
        let cancel = {
            let this = this.clone();
            button("pwc-cancel", m::common_cancel(), Variant::Neutral).on_click(move |_, _, cx| {
                let _ = this.update(cx, |this, cx| this.close(cx));
            })
        };
        let restart = {
            let this = this.clone();
            move |busy: bool| {
                let this = this.clone();
                button(
                    "pwc-restart",
                    m::settings_ceremony_password_start_over(),
                    Variant::Ghost,
                )
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.restart(window, cx));
                })
            }
        };
        let primary = |id: &'static str, label: &'static str, enabled: bool| {
            let this = this.clone();
            button(id, label, Variant::Primary)
                .trailing(IconName::ArrowRight)
                .disabled(!enabled)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.primary(window, cx));
                })
        };
        match self.phase {
            Phase::Verify => {
                let ready = !self.busy && !Self::value(&self.current, cx).is_empty();
                vec![
                    cancel.into_any_element(),
                    primary(
                        "pwc-continue",
                        if self.busy {
                            m::settings_ceremony_password_checking()
                        } else {
                            m::common_continue()
                        },
                        ready,
                    )
                    .into_any_element(),
                ]
            }
            Phase::TwoFactor => {
                let code = self.code.read(cx).value();
                let ready = !self.busy && code_ready(self.mode, &code);
                vec![
                    restart(self.busy).into_any_element(),
                    primary(
                        "pwc-verify",
                        if self.busy {
                            m::settings_ceremony_password_verifying()
                        } else {
                            m::settings_ceremony_password_verify()
                        },
                        ready,
                    )
                    .into_any_element(),
                ]
            }
            Phase::NewPassword => vec![
                cancel.into_any_element(),
                primary(
                    "pwc-submit",
                    m::settings_ceremony_password_submit(),
                    self.new_ready(cx),
                )
                .into_any_element(),
            ],
            Phase::Run if self.error.is_some() => {
                let mut out = vec![restart(false).into_any_element()];
                if self.retryable {
                    let retry = this.clone();
                    out.push(
                        button("pwc-retry", m::common_retry(), Variant::Primary)
                            .on_click(move |_, window, cx| {
                                let _ = retry.update(cx, |this, cx| this.change(window, cx));
                            })
                            .into_any_element(),
                    );
                }
                out
            }
            Phase::Run => Vec::new(),
            Phase::Done => {
                let done = this.clone();
                vec![
                    button("pwc-done", m::common_done(), Variant::Primary)
                        .on_click(move |_, _, cx| {
                            let _ = done.update(cx, |this, cx| this.close(cx));
                        })
                        .into_any_element(),
                ]
            }
        }
    }
}

impl Drop for PasswordCeremony {
    fn drop(&mut self) {
        self.token = None;
    }
}

impl Render for PasswordCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let body = self.body(theme, cx);
        let footer = self.footer(theme, cx);
        let close = cx.weak_entity();
        let mut dialog = shell(
            "password-ceremony",
            IconName::Lock,
            m::settings_ceremony_password_eyebrow(),
            m::settings_ceremony_password_title(),
            Some(self.steps()),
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
