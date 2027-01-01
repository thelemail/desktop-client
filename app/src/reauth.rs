use std::collections::VecDeque;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::api::ReauthHandler;
use thelemail_core::api::session::{self, TwoFactorMethod};
use thelemail_core::api::twofactor::{self, Proof};
use thelemail_core::passkeys::{self, PasskeyStepUpError};
use thelemail_core::signin::{self, StepUpError};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::field::{FieldLabel, PasswordField, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::theme::ActiveTokens;
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::services::Services;
use crate::settings::task;
use crate::webauthn;

const TOTP_LENGTH: usize = 6;
const BACKUP_MAX: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Totp,
    Backup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Factors {
    pub totp: bool,
    pub backup: bool,
    pub key: bool,
}

impl Factors {
    pub fn of(methods: &[TwoFactorMethod]) -> Self {
        Self {
            totp: methods.contains(&TwoFactorMethod::Totp),
            backup: methods.contains(&TwoFactorMethod::BackupCode),
            key: methods.contains(&TwoFactorMethod::Webauthn),
        }
    }

    pub fn needs_factor(&self) -> bool {
        self.totp || self.key
    }

    pub fn needs_code(&self) -> bool {
        self.needs_factor() && (self.totp || self.backup)
    }

    pub fn first_mode(&self) -> Mode {
        if self.totp { Mode::Totp } else { Mode::Backup }
    }
}

pub fn code_ready(mode: Mode, code: &str) -> bool {
    match mode {
        Mode::Totp => code.len() == TOTP_LENGTH && code.chars().all(|c| c.is_ascii_digit()),
        Mode::Backup => !code.trim().is_empty(),
    }
}

pub fn normalize_code(mode: Mode, raw: &str) -> String {
    match mode {
        Mode::Totp => raw
            .chars()
            .filter(char::is_ascii_digit)
            .take(TOTP_LENGTH)
            .collect(),
        Mode::Backup => raw.to_uppercase().chars().take(BACKUP_MAX).collect(),
    }
}

pub fn error_text(err: StepUpError) -> &'static str {
    match err {
        StepUpError::Upgrade => m::settings_ceremony_twofa_err_upgrade(),
        StepUpError::Password => m::settings_ceremony_twofa_err_password(),
        StepUpError::NotVerified => m::settings_ceremony_twofa_err_not_verified(),
        StepUpError::Locked => m::settings_ceremony_twofa_err_locked(),
        StepUpError::Network => m::settings_ceremony_twofa_err_network(),
    }
}

struct Request {
    account_id: String,
    reply: oneshot::Sender<bool>,
}

enum Methods {
    Loading,
    Loaded(Factors),
    Failed,
}

struct Prompt {
    account_id: String,
    email: String,
    reply: Option<oneshot::Sender<bool>>,
    methods: Methods,
    mode: Mode,
    passkey: bool,
    error: Option<SharedString>,
    busy: bool,
}

pub struct Reauth {
    queue: VecDeque<Request>,
    prompt: Option<Prompt>,
    password: Entity<PasswordField>,
    code: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

pub fn init(window: &mut Window, cx: &mut App) -> Entity<Reauth> {
    let (tx, rx) = async_channel::unbounded::<Request>();
    let entity = cx.new(|cx| Reauth::new(window, cx));
    let handler: ReauthHandler = Arc::new(move |account_id: String| {
        let tx = tx.clone();
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            if tx.send(Request { account_id, reply }).await.is_err() {
                return false;
            }
            answer.await.unwrap_or(false)
        })
    });
    cx.global::<Services>()
        .core()
        .auth()
        .set_reauth(Some(handler));
    let weak = entity.downgrade();
    window
        .spawn(cx, async move |cx| {
            while let Ok(request) = rx.recv().await {
                let alive = weak.update_in(cx, |reauth, window, cx| {
                    reauth.enqueue(request, window, cx);
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    entity
}

impl Reauth {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let password = cx.new(|cx| {
            PasswordField::new("reauth-password", window, cx)
                .label(m::settings_ceremony_twofa_password())
                .placeholder(m::settings_ceremony_twofa_password_placeholder())
        });
        let code = cx.new(|cx| InputState::new(window, cx));
        let password_state = password.read(cx).state().clone();
        let subscriptions = vec![
            cx.subscribe_in(
                &password_state,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.confirm(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &code,
                window,
                |this, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let Some(mode) = this.prompt.as_ref().map(|p| p.mode) else {
                            return;
                        };
                        let raw = state.read(cx).value();
                        let clean = normalize_code(mode, &raw);
                        if clean != raw.as_ref() {
                            state.update(cx, |s, cx| s.set_value(clean, window, cx));
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.confirm(window, cx),
                    _ => {}
                },
            ),
        ];
        Self {
            queue: VecDeque::new(),
            prompt: None,
            password,
            code,
            _subscriptions: subscriptions,
        }
    }

    fn enqueue(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        self.queue.push_back(request);
        if self.prompt.is_none() {
            self.next(window, cx);
        }
    }

    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.queue.pop_front() else {
            self.prompt = None;
            cx.notify();
            return;
        };
        let email = cx
            .global::<Services>()
            .core()
            .accounts()
            .by_id(&request.account_id)
            .map(|r| r.email)
            .unwrap_or_default();
        self.clear(window, cx);
        self.prompt = Some(Prompt {
            account_id: request.account_id,
            email,
            reply: Some(request.reply),
            methods: Methods::Loading,
            mode: Mode::Totp,
            passkey: false,
            error: None,
            busy: false,
        });
        let state = self.password.read(cx).state().clone();
        state.update(cx, |s, cx| s.focus(window, cx));
        self.load(window, cx);
        self.load_passkey(window, cx);
        cx.notify();
    }

    fn clear(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.password.read(cx).state().clone();
        state.update(cx, |s, cx| s.set_value("", window, cx));
        self.code.update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        prompt.methods = Methods::Loading;
        prompt.error = None;
        let account_id = prompt.account_id.clone();
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let (tx, rx) = async_channel::bounded(1);
        let asked = account_id.clone();
        runtime.spawn(async move {
            let status = session::two_factor_status(core.api(), &asked).await;
            let _ = tx.send(status.map(|s| s.methods())).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let Some(prompt) = &mut this.prompt else {
                    return;
                };
                if prompt.account_id != account_id {
                    return;
                }
                match result {
                    Ok(methods) => {
                        let factors = Factors::of(&methods);
                        prompt.mode = factors.first_mode();
                        prompt.methods = Methods::Loaded(factors);
                    }
                    Err(err) => {
                        tracing::warn!("reauth: could not load sign-in methods: {err}");
                        prompt.methods = Methods::Failed;
                        prompt.error = Some(m::settings_ceremony_twofa_err_network().into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ready(&self, cx: &App) -> bool {
        let Some(prompt) = &self.prompt else {
            return false;
        };
        let Methods::Loaded(factors) = &prompt.methods else {
            return false;
        };
        let password = !self.password.read(cx).state().read(cx).value().is_empty();
        let code = self.code.read(cx).value();
        password
            && (!factors.needs_factor() || (factors.needs_code() && code_ready(prompt.mode, &code)))
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        if prompt.busy {
            return;
        }
        let Methods::Loaded(factors) = &prompt.methods else {
            return;
        };
        let code = Zeroizing::new(self.code.read(cx).value().to_string());
        let proof = factors.needs_factor().then(|| match prompt.mode {
            Mode::Totp => Proof::totp(&code),
            Mode::Backup => Proof::backup(&code),
        });
        drop(code);
        let password = Zeroizing::new(self.password.read(cx).state().read(cx).value().to_string());
        prompt.busy = true;
        prompt.error = None;
        let account_id = prompt.account_id.clone();
        self.password.update(cx, |p, cx| p.set_disabled(true, cx));
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let (tx, rx) = async_channel::bounded(1);
        let asked = account_id.clone();
        runtime.spawn(async move {
            let result = signin::step_up(&core, &asked, &password, proof).await;
            drop(password);
            let _ = tx.send(result).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.confirmed(&account_id, result, window, cx);
            });
        })
        .detach();
    }

    fn key_ready(&self, cx: &App) -> bool {
        let Some(prompt) = &self.prompt else {
            return false;
        };
        let Methods::Loaded(factors) = &prompt.methods else {
            return false;
        };
        factors.key
            && webauthn::supported()
            && !prompt.busy
            && !self.password.read(cx).state().read(cx).value().is_empty()
    }

    fn confirm_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.key_ready(cx) {
            return;
        }
        let anchor = match webauthn::anchor(window) {
            Ok(anchor) => anchor,
            Err(err) => {
                if let Some(prompt) = &mut self.prompt {
                    prompt.error = webauthn::message(&err).map(SharedString::from);
                }
                cx.notify();
                return;
            }
        };
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        let password = Zeroizing::new(self.password.read(cx).state().read(cx).value().to_string());
        prompt.busy = true;
        prompt.error = None;
        let account_id = prompt.account_id.clone();
        self.password.update(cx, |p, cx| p.set_disabled(true, cx));
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let (tx, rx) = async_channel::bounded(1);
        let asked = account_id.clone();
        runtime.spawn(async move {
            let result = async {
                let challenge = twofactor::webauthn_proof_init(core.api(), &asked)
                    .await
                    .map_err(|err| {
                        tracing::warn!("reauth: key proof init failed: {err}");
                        Some(error_text(StepUpError::Network))
                    })?;
                let credential = webauthn::get(&challenge.public_key, anchor)
                    .await
                    .map_err(|err| webauthn::message(&err))?;
                let proof = Proof::webauthn(&challenge.registration_id, credential);
                signin::step_up(&core, &asked, &password, Some(proof))
                    .await
                    .map_err(|err| {
                        tracing::warn!("reauth: step-up failed: {err}");
                        Some(error_text(err))
                    })
            }
            .await;
            let _ = tx.send(result).await;
        });
        self.prompted(account_id, rx, window, cx);
    }

    fn prompted(
        &self,
        account_id: String,
        rx: async_channel::Receiver<Result<(), Option<&'static str>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.password.update(cx, |p, cx| p.set_disabled(false, cx));
                let Some(prompt) = &mut this.prompt else {
                    return;
                };
                if prompt.account_id != account_id {
                    return;
                }
                prompt.busy = false;
                match result {
                    Ok(()) => this.settle(true, window, cx),
                    Err(text) => {
                        prompt.error = text.map(SharedString::from);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn load_passkey(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account_id) = self.prompt.as_ref().map(|p| p.account_id.clone()) else {
            return;
        };
        let core = cx.global::<Services>().core().clone();
        let asked = account_id.clone();
        task::run_in(
            window,
            cx,
            async move { webauthn::has_passkeys(&core, &asked).await },
            move |this, offered, _, cx| {
                let untouched = this.password.read(cx).state().read(cx).value().is_empty();
                if let Some(prompt) = &mut this.prompt
                    && prompt.account_id == account_id
                {
                    prompt.passkey = offered && untouched;
                    cx.notify();
                }
            },
        )
        .detach();
    }

    fn confirm_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.as_mut().filter(|p| p.passkey && !p.busy) else {
            return;
        };
        let anchor = match webauthn::anchor(window) {
            Ok(anchor) => anchor,
            Err(err) => {
                prompt.error = webauthn::message(&err).map(SharedString::from);
                cx.notify();
                return;
            }
        };
        prompt.busy = true;
        prompt.error = None;
        let account_id = prompt.account_id.clone();
        self.password.update(cx, |p, cx| p.set_disabled(true, cx));
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let (tx, rx) = async_channel::bounded(1);
        let asked = account_id.clone();
        cx.global::<Services>().runtime().spawn(async move {
            let result = passkeys::step_up(&core, &asked, &anchor)
                .await
                .map_err(|err| {
                    tracing::warn!("reauth: passkey step-up failed: {err}");
                    match err {
                        PasskeyStepUpError::Prompt(err) => webauthn::message(&err),
                        PasskeyStepUpError::Refused(err) => Some(error_text(err)),
                    }
                });
            let _ = tx.send(result).await;
        });
        self.prompted(account_id, rx, window, cx);
    }

    fn confirmed(
        &mut self,
        account_id: &str,
        result: Result<(), StepUpError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.password.update(cx, |p, cx| p.set_disabled(false, cx));
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        if prompt.account_id != account_id {
            return;
        }
        prompt.busy = false;
        match result {
            Ok(()) => self.settle(true, window, cx),
            Err(err) => {
                tracing::warn!("reauth: step-up failed: {err}");
                prompt.error = Some(error_text(err).into());
                if err == StepUpError::NotVerified {
                    self.code.update(cx, |s, cx| s.set_value("", window, cx));
                }
                cx.notify();
            }
        }
    }

    fn settle(&mut self, ok: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut prompt) = self.prompt.take()
            && let Some(reply) = prompt.reply.take()
        {
            let _ = reply.send(ok);
        }
        self.clear(window, cx);
        self.next(window, cx);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.as_ref().is_some_and(|p| p.busy) {
            return;
        }
        self.settle(false, window, cx);
    }

    fn toggle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        prompt.mode = match prompt.mode {
            Mode::Totp => Mode::Backup,
            Mode::Backup => Mode::Totp,
        };
        prompt.error = None;
        self.code.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }
}

impl Render for Reauth {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(prompt) = &self.prompt else {
            return div().into_any_element();
        };
        let theme = *cx.tokens();
        self.password.update(cx, |p, cx| {
            p.set_label(m::settings_ceremony_twofa_password(), cx);
            p.set_placeholder(m::settings_ceremony_twofa_password_placeholder(), cx);
        });
        let this = cx.entity().downgrade();
        let factors = match &prompt.methods {
            Methods::Loaded(factors) => Some(factors.clone()),
            _ => None,
        };
        let needs_factor = factors.as_ref().is_some_and(Factors::needs_factor);
        let lede = if needs_factor {
            m::reauth_lede_factor()
        } else {
            m::reauth_lede()
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().child(Text::new("reauth-lede".into(), lede.into())))
            .child(
                FieldLabel::new(m::settings_ceremony_twofa_password())
                    .theme(theme)
                    .control(self.password.clone()),
            );
        if let Some(factors) = factors.as_ref().filter(|f| f.needs_code()) {
            let label = match prompt.mode {
                Mode::Totp => m::settings_ceremony_twofa_authenticator_code(),
                Mode::Backup => m::settings_ceremony_twofa_backup_code(),
            };
            body = body.child(
                FieldLabel::new(label).theme(theme).control(
                    TextField::new("reauth-code", &self.code)
                        .mono()
                        .label(label)
                        .disabled(prompt.busy)
                        .theme(theme),
                ),
            );
            if factors.totp && factors.backup {
                let toggle = this.clone();
                body = body.child(
                    div().child(
                        Button::new("reauth-mode")
                            .ghost()
                            .size(Size::Sm)
                            .label(match prompt.mode {
                                Mode::Totp => m::settings_ceremony_twofa_use_backup(),
                                Mode::Backup => m::settings_ceremony_twofa_use_authenticator(),
                            })
                            .disabled(prompt.busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                toggle
                                    .update(cx, |this, cx| this.toggle_mode(window, cx))
                                    .ok();
                            }),
                    ),
                );
            }
        }
        let keys = factors.as_ref().is_some_and(|f| f.key) && webauthn::supported();
        if keys {
            let key = this.clone();
            body = body.child(
                div().child(
                    Button::new("reauth-key")
                        .ghost()
                        .size(Size::Sm)
                        .icon(IconName::Fingerprint)
                        .label(m::settings_ceremony_twofa_use_security_key())
                        .disabled(!self.key_ready(cx))
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            key.update(cx, |this, cx| this.confirm_key(window, cx)).ok();
                        }),
                ),
            );
        }
        if prompt.passkey {
            let passkey = this.clone();
            body = body.child(
                div().child(
                    Button::new("reauth-passkey")
                        .tonal()
                        .size(Size::Sm)
                        .icon(IconName::Passkey)
                        .label(m::auth_passkey_use())
                        .disabled(prompt.busy)
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            passkey
                                .update(cx, |this, cx| this.confirm_passkey(window, cx))
                                .ok();
                        }),
                ),
            );
        }
        let stranded = !keys
            && !prompt.passkey
            && factors
                .as_ref()
                .is_some_and(|f| f.needs_factor() && !f.needs_code());
        let (tone, text): (Tone, SharedString) = match (&prompt.error, stranded) {
            (Some(error), _) => (Tone::Bad, error.clone()),
            (None, true) => (Tone::Hint, m::desktop_reauth_no_method().into()),
            (None, false) => (Tone::Hint, SharedString::default()),
        };
        body = body.child(
            Status::new("reauth-status")
                .tone(tone)
                .text(text)
                .theme(theme),
        );
        if matches!(prompt.methods, Methods::Failed) {
            let retry = this.clone();
            body = body.child(
                div().child(
                    Button::new("reauth-retry")
                        .variant(thelemail_ui::button::Variant::Neutral)
                        .size(Size::Sm)
                        .label(m::common_retry())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            retry.update(cx, |this, cx| this.load(window, cx)).ok();
                        }),
                ),
            );
        }
        let focus = self
            .password
            .read(cx)
            .state()
            .read(cx)
            .focus_handle(cx)
            .clone();
        let confirm = this.clone();
        let close = this.clone();
        ConfirmDialog::new("reauth", m::reauth_title(), m::reauth_continue())
            .open(true)
            .icon(IconName::Privacy)
            .when(!prompt.email.is_empty(), |d| {
                d.subtitle(prompt.email.clone())
            })
            .busy(prompt.busy)
            .disabled(!self.ready(cx))
            .focus_body(&focus)
            .theme(theme)
            .child(body)
            .on_confirm(move |window, cx| {
                confirm.update(cx, |this, cx| this.confirm(window, cx)).ok();
            })
            .on_close(move |window, cx| {
                close.update(cx, |this, cx| this.cancel(window, cx)).ok();
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_factor_is_needed_only_for_an_authenticator_or_key() {
        let backup_only = Factors::of(&[TwoFactorMethod::BackupCode]);
        assert!(!backup_only.needs_factor());
        let totp = Factors::of(&[TwoFactorMethod::Totp, TwoFactorMethod::BackupCode]);
        assert!(totp.needs_code());
        assert_eq!(totp.first_mode(), Mode::Totp);
        let key_only = Factors::of(&[TwoFactorMethod::Webauthn]);
        assert!(key_only.needs_factor() && !key_only.needs_code());
        let key_and_backup = Factors::of(&[TwoFactorMethod::Webauthn, TwoFactorMethod::BackupCode]);
        assert!(key_and_backup.needs_code());
        assert_eq!(key_and_backup.first_mode(), Mode::Backup);
    }

    #[test]
    fn codes_are_cleaned_like_the_web_fields() {
        assert_eq!(normalize_code(Mode::Totp, "12 34-567"), "123456");
        assert_eq!(normalize_code(Mode::Backup, "abcd-efgh"), "ABCD-EFGH");
        assert!(code_ready(Mode::Totp, "123456"));
        assert!(!code_ready(Mode::Totp, "12345"));
        assert!(code_ready(Mode::Backup, "x"));
        assert!(!code_ready(Mode::Backup, "  "));
    }
}
