use std::time::Instant;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Task, Text, Window, div,
};
use thelemail_core::api::session::{CodeKind, TwoFactorMethod};
use thelemail_core::passkeys;
use thelemail_core::signin::passkey::{
    self, PasskeyOutcome, PasskeyRequest, PasskeySignInError, PendingPasskey,
};
use thelemail_core::signin::{self, Credentials, Outcome, Pending, SignInError, SignedIn};
use thelemail_i18n::m;
use thelemail_mime::is_email;
use thelemail_ui::auth::{
    AddressRow, AuthOption, AuthStep, CodeCells, CodeEvent, CodeState, Gate, StepWidth, link_row,
};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::choice::Checkbox;
use thelemail_ui::feedback::{Link, Note, Status, Tone};
use thelemail_ui::field::{FieldLabel, FieldSize, PasswordField, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::motion::unfold;
use thelemail_ui::rich::Spans;
use thelemail_ui::state::Latest;
use thelemail_ui::theme::{ActiveTokens, Theme};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::gate::gate;
use crate::language;
use crate::nav::navigator;
use crate::router::{AuthPage, Entry, Route, resolve_return_to};
use crate::services::Services;
use crate::settings::task;
use crate::webauthn;

const MAX_CODE_FAILURES: u32 = 5;
const BACKUP_MIN: usize = 8;
const BACKUP_MAX: usize = 48;
const BACKUP_PLACEHOLDER: &str = "XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Identify,
    Password,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Key,
    App,
    Backup,
}

impl Method {
    fn kind(self) -> Option<CodeKind> {
        match self {
            Self::App => Some(CodeKind::Totp),
            Self::Backup => Some(CodeKind::Backup),
            Self::Key => None,
        }
    }
}

enum KeyFailure {
    Sign(SignInError),
    Key(webauthn::Error),
}

fn available(methods: &[TwoFactorMethod], keys: bool) -> Vec<Method> {
    let mut out = Vec::new();
    if keys && methods.contains(&TwoFactorMethod::Webauthn) {
        out.push(Method::Key);
    }
    if methods.contains(&TwoFactorMethod::Totp) {
        out.push(Method::App);
    }
    if methods.contains(&TwoFactorMethod::BackupCode) {
        out.push(Method::Backup);
    }
    if out.is_empty() {
        out.push(Method::Backup);
    }
    out
}

fn backup_ready(code: &str) -> bool {
    code.trim().chars().count() >= BACKUP_MIN
}

fn message(err: SignInError) -> String {
    match err {
        SignInError::WrongCredentials => m::auth_login_wrong_credentials().into(),
        SignInError::OriginUnavailable => m::auth_login_origin_unavailable().into(),
        SignInError::RateLimited => m::auth_login_rate_limited().into(),
        SignInError::Busy => m::auth_login_busy().into(),
        SignInError::ProofFailed => m::auth_proof_failed().into(),
        SignInError::Http(status) => m::auth_login_failed_http(status),
        SignInError::UnexpectedResponse => m::auth_login_unexpected_response().into(),
        SignInError::Interrupted => m::auth_login_interrupted().into(),
        SignInError::UnlockFailed => m::auth_login_unlock_failed().into(),
        SignInError::Legacy => m::desktop_login_legacy_upgrade().into(),
        SignInError::ChallengeExpired => m::auth_login_2fa_expired().into(),
        SignInError::CodeRejected => m::auth_login_2fa_rejected().into(),
        SignInError::AccountMismatch
        | SignInError::NoSlot
        | SignInError::Failed
        | SignInError::Cancelled => m::auth_login_failed().into(),
    }
}

fn passkey_message(err: PasskeySignInError) -> Option<String> {
    match err {
        PasskeySignInError::Prompt(err) => webauthn::message(&err).map(str::to_owned),
        PasskeySignInError::SignIn(SignInError::Cancelled) => None,
        PasskeySignInError::SignIn(SignInError::UnlockFailed) => {
            Some(m::auth_passkey_cannot_open().into())
        }
        PasskeySignInError::SignIn(
            SignInError::WrongCredentials | SignInError::AccountMismatch,
        ) => Some(m::auth_passkey_rejected().into()),
        PasskeySignInError::SignIn(err) => Some(message(err)),
    }
}

struct Challenge {
    pending: Option<Pending>,
    email: String,
    methods: Vec<Method>,
    method: Method,
    choosing: bool,
    upgrade: bool,
    failures: u32,
    error: Option<SharedString>,
    rejected: bool,
    edited: bool,
    busy: bool,
    key_notice: Option<&'static str>,
    _expiry: Task<()>,
}

pub struct Login {
    entry: Entry,
    resume: Option<(String, String)>,
    step: Step,
    email: Entity<InputState>,
    password: Entity<PasswordField>,
    code: Entity<CodeState>,
    backup: Entity<InputState>,
    remember: bool,
    identify_error: Option<SharedString>,
    error: Option<SharedString>,
    busy: bool,
    verifying: bool,
    sealed: bool,
    challenge: Option<Challenge>,
    passkeys: bool,
    passkey_shown: bool,
    passkey_busy: bool,
    again: bool,
    pending_passkey: Option<Box<PendingPasskey>>,
    runtime: tokio::runtime::Handle,
    attempt: Latest,
    cancel: Option<watch::Sender<bool>>,
    _subscriptions: Vec<Subscription>,
}

impl Login {
    pub fn new(entry: Entry, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let email = cx.new(|cx| InputState::new(window, cx).placeholder("you@yourdomain.com"));
        let password = cx.new(|cx| {
            PasswordField::new("login-password", window, cx)
                .size(FieldSize::Lg)
                .label(m::common_password())
        });
        language::follow(&password, window, cx, |p, _, cx| {
            p.set_label(m::common_password(), cx)
        });
        let code = cx.new(|cx| CodeState::new(window, cx));
        let backup = cx.new(|cx| InputState::new(window, cx).placeholder(BACKUP_PLACEHOLDER));
        let password_state = password.read(cx).state().clone();
        let subscriptions = vec![
            cx.subscribe_in(
                &email,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change if this.identify_error.is_some() => {
                        this.identify_error = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.proceed(window, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &password_state,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &code,
                window,
                |this, _, event: &CodeEvent, window, cx| match event {
                    CodeEvent::Edit => this.edited(cx),
                    CodeEvent::Enter => this.verify(window, cx),
                },
            ),
            cx.subscribe_in(
                &backup,
                window,
                |this, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let raw = state.read(cx).value();
                        let upper: String = raw.to_uppercase().chars().take(BACKUP_MAX).collect();
                        if upper != raw.as_ref() {
                            state.update(cx, |s, cx| s.set_value(upper, window, cx));
                        }
                        this.edited(cx);
                    }
                    InputEvent::PressEnter { .. } => this.verify(window, cx),
                    _ => {}
                },
            ),
        ];
        let resume = Self::resume(&entry, cx);
        let mut login = Self {
            step: Step::Identify,
            entry,
            resume: None,
            email,
            password,
            code,
            backup,
            remember: false,
            identify_error: None,
            error: None,
            busy: false,
            verifying: false,
            sealed: false,
            challenge: None,
            passkeys: false,
            passkey_shown: false,
            passkey_busy: false,
            again: false,
            pending_passkey: None,
            runtime: cx.global::<Services>().runtime().clone(),
            attempt: Latest::new(),
            cancel: None,
            _subscriptions: subscriptions,
        };
        if let Some((address, account_id)) = resume {
            login
                .email
                .update(cx, |s, cx| s.set_value(address.clone(), window, cx));
            login.resume = Some((address, account_id));
            login.step = Step::Password;
        }
        login.focus(window, cx);
        login.load_passkeys(cx);
        login
    }

    fn load_passkeys(&self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        task::run(
            cx,
            async move { passkeys::offered(&core).await },
            |this, offered, cx| {
                this.passkeys = offered;
                let typed = this.step == Step::Identify && !this.identifier(cx).is_empty()
                    || !this.take_password(cx).is_empty();
                if !typed {
                    this.passkey_shown = offered;
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn locked(&self) -> bool {
        self.busy || self.passkey_busy || self.sealed
    }

    fn with_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let email = Some(self.identifier(cx)).filter(|e| is_email(e));
        let expect = self
            .unlocking(cx)
            .then(|| self.resume.as_ref().map(|(_, id)| id.clone()))
            .flatten();
        let remember = self.remember;
        let core = cx.global::<Services>().core().clone();
        self.run_passkey(window, cx, move |anchor, cancelled| async move {
            let request = PasskeyRequest {
                email: email.as_deref(),
                expect: expect.as_deref(),
                remember,
            };
            match passkey::sign_in(&core, request, &anchor, cancelled).await {
                Ok(PasskeyOutcome::SignedIn(signed)) => (Ok(Some(signed)), None),
                Ok(PasskeyOutcome::Again(pending)) => (Ok(None), Some(pending)),
                Err(err) => (Err(err), None),
            }
        });
    }

    fn passkey_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() || self.pending_passkey.is_none() {
            return;
        }
        let pending = &mut self.pending_passkey;
        let Some(pending) = webauthn::anchor(window)
            .is_ok()
            .then(|| pending.take())
            .flatten()
        else {
            return;
        };
        self.run_passkey(window, cx, move |anchor, cancelled| async move {
            match pending.confirm(&anchor).await {
                Ok(signed) => (Ok(Some(signed)), None),
                Err((err, Some(pending))) if *cancelled.borrow() => {
                    pending.abandon().await;
                    (Err(err), None)
                }
                Err((err, pending)) => (Err(err), pending),
            }
        });
    }

    fn run_passkey<F>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(webauthn::Anchor, watch::Receiver<bool>) -> F,
    ) where
        F: Future<
                Output = (
                    Result<Option<SignedIn>, PasskeySignInError>,
                    Option<Box<PendingPasskey>>,
                ),
            > + Send
            + 'static,
    {
        self.error = None;
        let anchor = match webauthn::anchor(window) {
            Ok(anchor) => anchor,
            Err(err) => {
                self.error = webauthn::message(&err).map(SharedString::from);
                cx.notify();
                return;
            }
        };
        let token = self.attempt.begin();
        let (cancel, cancelled) = watch::channel(false);
        self.cancel = Some(cancel);
        self.passkey_busy = true;
        self.set_password_state(cx);
        cx.notify();
        task::run_in(
            window,
            cx,
            work(anchor, cancelled),
            move |this, (result, pending), window, cx| {
                this.pending_passkey = pending;
                if !this.attempt.is_current(token) {
                    this.drop_passkey();
                    return;
                }
                this.cancel = None;
                this.passkey_busy = false;
                let was = this.again;
                this.again = this.pending_passkey.is_some();
                match result {
                    Ok(Some(signed)) => this.finish(signed, cx),
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!("login: passkey sign-in failed: {err}");
                        this.error = passkey_message(err).map(SharedString::from);
                    }
                }
                this.set_password_state(cx);
                if was && !this.again && !this.sealed {
                    this.focus(window, cx);
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn drop_passkey(&mut self) {
        self.again = false;
        if let Some(pending) = self.pending_passkey.take() {
            self.runtime.spawn(pending.abandon());
        }
    }

    fn leave_passkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        self.drop_passkey();
        self.error = None;
        self.passkey_shown = self.passkeys;
        self.focus(window, cx);
        cx.notify();
    }

    fn resume(entry: &Entry, cx: &App) -> Option<(String, String)> {
        if entry.add_account {
            return None;
        }
        let record = cx
            .global::<Services>()
            .core()
            .accounts()
            .by_slot(entry.slot?)?;
        is_email(&record.email).then_some((record.email, record.account_id))
    }

    pub fn entry(&self) -> &Entry {
        &self.entry
    }

    fn identifier(&self, cx: &App) -> String {
        self.email.read(cx).value().trim().to_owned()
    }

    fn unlocking(&self, cx: &App) -> bool {
        !self.entry.add_account
            && self
                .resume
                .as_ref()
                .is_some_and(|(address, _)| *address == self.identifier(cx))
    }

    fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(challenge) = &self.challenge {
            match challenge.method {
                Method::App => self.code.update(cx, |c, cx| c.focus(window, cx)),
                Method::Backup => self.backup.update(cx, |s, cx| s.focus(window, cx)),
                Method::Key => {}
            }
            return;
        }
        match self.step {
            Step::Identify => self.email.update(cx, |s, cx| s.focus(window, cx)),
            Step::Password => {
                let state = self.password.read(cx).state().clone();
                state.update(cx, |s, cx| s.focus(window, cx));
            }
        }
    }

    fn proceed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Identify || self.locked() {
            return;
        }
        let identifier = self.identifier(cx);
        if identifier.is_empty() {
            return;
        }
        if !is_email(&identifier) {
            self.identify_error = Some(m::auth_login_email_invalid().into());
            cx.notify();
            return;
        }
        self.identify_error = None;
        self.error = None;
        self.email
            .update(cx, |s, cx| s.set_value(identifier, window, cx));
        self.step = Step::Password;
        self.passkey_shown = self.passkeys;
        self.focus(window, cx);
        cx.notify();
    }

    fn change_email(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        self.stop();
        self.clear_password(window, cx);
        self.challenge = None;
        self.error = None;
        self.identify_error = None;
        self.step = Step::Identify;
        self.passkey_shown = self.passkeys;
        self.focus(window, cx);
        cx.notify();
    }

    fn stop(&mut self) {
        self.attempt.invalidate();
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(true);
        }
    }

    fn clear_password(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.password.read(cx).state().clone();
        state.update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn take_password(&self, cx: &App) -> Zeroizing<String> {
        Zeroizing::new(self.password.read(cx).state().read(cx).value().to_string())
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Password || self.locked() {
            return;
        }
        let email = self.identifier(cx);
        let password = self.take_password(cx);
        if !is_email(&email) || password.is_empty() {
            return;
        }
        let expect = self
            .resume
            .as_ref()
            .filter(|(address, _)| *address == email)
            .map(|(_, id)| id.clone())
            .filter(|_| !self.entry.add_account);
        let token = self.attempt.begin();
        let (cancel, cancelled) = watch::channel(false);
        self.cancel = Some(cancel);
        self.busy = true;
        self.verifying = false;
        self.error = None;
        self.set_password_state(cx);
        cx.notify();
        let credentials = Credentials {
            email,
            password,
            remember: self.remember,
        };
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let (flag_tx, flag_rx) = async_channel::unbounded::<bool>();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let verifying = move |on: bool| {
                let _ = flag_tx.try_send(on);
            };
            let outcome = signin::sign_in(
                &core,
                &credentials,
                expect.as_deref(),
                cancelled,
                &verifying,
            )
            .await;
            drop(credentials);
            let _ = done_tx.send(outcome).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(on) = flag_rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    if this.attempt.is_current(token) {
                        this.verifying = on;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(outcome) = done_rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.attempt.is_current(token) {
                    return;
                }
                this.cancel = None;
                this.verifying = false;
                this.attempted(outcome, window, cx);
            });
        })
        .detach();
    }

    fn set_password_state(&self, cx: &mut Context<Self>) {
        let busy = self.locked();
        let invalid = self.error.is_some();
        self.password.update(cx, |p, cx| {
            p.set_disabled(busy, cx);
            p.set_invalid(invalid, cx);
        });
    }

    fn attempted(
        &mut self,
        outcome: Result<Outcome, SignInError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(Outcome::SignedIn(signed)) => self.finish(signed, cx),
            Ok(Outcome::TwoFactor(pending)) => {
                self.busy = false;
                self.clear_password(window, cx);
                self.open_challenge(pending, window, cx);
            }
            Err(SignInError::Cancelled) => {
                self.busy = false;
            }
            Err(SignInError::AccountMismatch) => {
                self.busy = false;
                self.resume = None;
                self.error = Some(m::auth_login_failed().into());
            }
            Err(err) => {
                tracing::warn!("login: sign-in failed: {err}");
                self.busy = false;
                self.error = Some(message(err).into());
            }
        }
        self.set_password_state(cx);
        cx.notify();
    }

    fn open_challenge(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        let methods = available(pending.methods(), webauthn::supported());
        let method = methods[0];
        let wait = pending
            .expires_at()
            .saturating_duration_since(Instant::now());
        let email = pending.email().to_owned();
        let upgrade = pending.is_upgrade();
        let expiry = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            loop {
                let busy = this
                    .update(cx, |this, _| {
                        this.challenge.as_ref().is_some_and(|c| c.busy)
                    })
                    .unwrap_or(false);
                if !busy {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if this.challenge.is_some() {
                    this.challenge_over(m::auth_login_2fa_expired(), window, cx);
                }
            });
        });
        self.code.update(cx, |c, cx| c.clear(window, cx));
        self.backup.update(cx, |s, cx| s.set_value("", window, cx));
        self.challenge = Some(Challenge {
            pending: Some(pending),
            email,
            methods,
            method,
            choosing: false,
            upgrade,
            failures: 0,
            error: None,
            rejected: false,
            edited: false,
            busy: false,
            key_notice: None,
            _expiry: expiry,
        });
        self.focus(window, cx);
        if method == Method::Key {
            self.verify_key(window, cx);
        }
    }

    fn challenge_over(
        &mut self,
        message: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending = self
            .challenge
            .as_mut()
            .filter(|c| c.upgrade)
            .and_then(|c| c.pending.take());
        match pending {
            Some(pending) => self.skip_upgrade(pending, window, cx),
            None => self.back_to_password(Some(message.into()), window, cx),
        }
    }

    fn skip_upgrade(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(challenge) = &mut self.challenge {
            challenge.busy = true;
            challenge.choosing = false;
            challenge.error = None;
            challenge.key_notice = None;
        }
        cx.notify();
        let token = self.attempt.begin();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let _ = done_tx.send(signin::skip_upgrade(pending).await).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = done_rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.attempt.is_current(token) {
                    return;
                }
                match result {
                    Ok(signed) => this.finish(signed, cx),
                    Err(err) => {
                        tracing::warn!("login: sign-in without the upgrade failed: {err}");
                        this.back_to_password(Some(message(err).into()), window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn leave_challenge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.challenge {
            Some(challenge) if challenge.upgrade => {
                if let Some(pending) = challenge.pending.take() {
                    self.skip_upgrade(pending, window, cx);
                }
            }
            _ => self.back_to_password(None, window, cx),
        }
    }

    fn back_to_password(
        &mut self,
        message: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.challenge = None;
        self.error = message;
        self.busy = false;
        self.step = Step::Password;
        self.set_password_state(cx);
        self.focus(window, cx);
        cx.notify();
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        if let Some(challenge) = &mut self.challenge
            && !challenge.edited
        {
            challenge.edited = true;
            cx.notify();
        }
    }

    fn code_value(&self, method: Method, cx: &App) -> Zeroizing<String> {
        Zeroizing::new(match method {
            Method::App => self.code.read(cx).value(cx).to_string(),
            Method::Backup => self.backup.read(cx).value().trim().to_owned(),
            Method::Key => String::new(),
        })
    }

    fn verify(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(challenge) = &self.challenge else {
            return;
        };
        if challenge.busy || challenge.choosing || self.sealed {
            return;
        }
        let method = challenge.method;
        let Some(kind) = method.kind() else {
            self.verify_key(window, cx);
            return;
        };
        let code = self.code_value(method, cx);
        let ready = match method {
            Method::App => code.chars().count() == thelemail_ui::auth::CODE_LENGTH,
            Method::Backup => backup_ready(&code),
            Method::Key => false,
        };
        if !ready {
            return;
        }
        let Some(challenge) = &mut self.challenge else {
            return;
        };
        let Some(mut pending) = challenge.pending.take() else {
            return;
        };
        if pending.is_expired() && !challenge.upgrade {
            drop(pending);
            self.back_to_password(Some(m::auth_login_2fa_expired().into()), window, cx);
            return;
        }
        challenge.busy = true;
        challenge.error = None;
        challenge.rejected = false;
        cx.notify();
        let token = self.attempt.begin();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let result = signin::verify_two_factor(&mut pending, kind, &code).await;
            drop(code);
            let _ = done_tx.send((pending, result)).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok((pending, result)) = done_rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.attempt.is_current(token) {
                    return;
                }
                this.verified(pending, result, window, cx);
            });
        })
        .detach();
    }

    fn verify_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(challenge) = &self.challenge else {
            return;
        };
        if challenge.busy || challenge.choosing || self.sealed || challenge.method != Method::Key {
            return;
        }
        let anchor = match webauthn::anchor(window) {
            Ok(anchor) => anchor,
            Err(err) => {
                if let Some(challenge) = &mut self.challenge {
                    challenge.key_notice = webauthn::message(&err);
                }
                cx.notify();
                return;
            }
        };
        let Some(challenge) = &mut self.challenge else {
            return;
        };
        let Some(mut pending) = challenge.pending.take() else {
            return;
        };
        if pending.is_expired() && !challenge.upgrade {
            drop(pending);
            self.back_to_password(Some(m::auth_login_2fa_expired().into()), window, cx);
            return;
        }
        challenge.busy = true;
        challenge.error = None;
        challenge.key_notice = None;
        challenge.rejected = false;
        challenge.edited = true;
        cx.notify();
        let token = self.attempt.begin();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let result = async {
                let options = signin::key_challenge(&mut pending)
                    .await
                    .map_err(KeyFailure::Sign)?;
                let credential = webauthn::get(&options, anchor)
                    .await
                    .map_err(KeyFailure::Key)?;
                signin::verify_two_factor_key(&mut pending, &credential)
                    .await
                    .map_err(KeyFailure::Sign)
            }
            .await;
            let _ = done_tx.send((pending, result)).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok((pending, result)) = done_rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.attempt.is_current(token) {
                    return;
                }
                match result {
                    Ok(signed) => this.verified(pending, Ok(signed), window, cx),
                    Err(KeyFailure::Sign(err)) => this.verified(pending, Err(err), window, cx),
                    Err(KeyFailure::Key(err)) => {
                        if let Some(challenge) = &mut this.challenge {
                            challenge.busy = false;
                            challenge.pending = Some(pending);
                            challenge.key_notice = webauthn::message(&err);
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn verified(
        &mut self,
        pending: Pending,
        result: Result<Outcome, SignInError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(challenge) = &mut self.challenge else {
            return;
        };
        challenge.busy = false;
        match result {
            Ok(Outcome::SignedIn(signed)) => {
                drop(pending);
                self.finish(signed, cx);
            }
            Ok(Outcome::TwoFactor(next)) => {
                drop(pending);
                self.open_challenge(next, window, cx);
            }
            Err(SignInError::CodeRejected) => {
                challenge.failures += 1;
                let over = challenge.failures >= MAX_CODE_FAILURES || pending.is_expired();
                challenge.pending = Some(pending);
                if over {
                    self.challenge_over(m::auth_login_2fa_expired(), window, cx);
                    return;
                }
                challenge.rejected = true;
                challenge.edited = false;
                challenge.error = Some(match challenge.method {
                    Method::App => m::auth_2fa_code_mismatch().into(),
                    Method::Backup => m::auth_2fa_backup_invalid().into(),
                    Method::Key => SharedString::default(),
                });
            }
            Err(SignInError::ChallengeExpired) => {
                drop(pending);
                self.back_to_password(Some(m::auth_login_2fa_expired().into()), window, cx);
                return;
            }
            Err(err) => {
                tracing::warn!("login: two-factor failed: {err}");
                drop(pending);
                self.back_to_password(Some(m::auth_login_2fa_failed().into()), window, cx);
                return;
            }
        }
        cx.notify();
    }

    fn switch_method(&mut self, method: Method, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(challenge) = &mut self.challenge {
            challenge.method = method;
            challenge.choosing = false;
            challenge.error = None;
            challenge.rejected = false;
            challenge.edited = true;
            challenge.key_notice = None;
        }
        self.code.update(cx, |c, cx| c.clear(window, cx));
        self.backup.update(cx, |s, cx| s.set_value("", window, cx));
        self.focus(window, cx);
        if method == Method::Key {
            self.verify_key(window, cx);
        }
        cx.notify();
    }

    fn choosing(&mut self, choosing: bool, cx: &mut Context<Self>) {
        if let Some(challenge) = &mut self.challenge
            && !challenge.busy
        {
            challenge.choosing = choosing;
            cx.notify();
        }
    }

    fn finish(&mut self, signed: SignedIn, cx: &mut Context<Self>) {
        self.sealed = true;
        self.busy = false;
        if let Some(challenge) = &mut self.challenge {
            challenge.busy = false;
        }
        let route = resolve_return_to(self.entry.redirect.as_deref(), signed.slot);
        let id = signed.account_id;
        gate(cx).update(cx, |gate, cx| gate.signed_in(&id, cx));
        navigator(cx).update(cx, |nav, cx| nav.reset(route, cx));
        cx.notify();
    }

    fn recover(&self, cx: &mut Context<Self>) {
        let email = Some(self.identifier(cx)).filter(|e| is_email(e));
        navigator(cx).update(cx, |nav, cx| {
            nav.push(Route::Auth(AuthPage::Recover { email }), cx)
        });
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.stop();
        self.drop_passkey();
    }
}

impl Render for Login {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        self.password
            .update(cx, |p, cx| p.set_label(m::common_password(), cx));
        let page = AuthPage::Login(self.entry.clone());
        let card = match self.challenge.as_ref() {
            Some(challenge) if challenge.choosing => self.switch_card(challenge, &theme, cx),
            Some(challenge) => self.challenge_card(challenge, &theme, window, cx),
            None if self.again => self.again_card(theme, cx),
            None => self.form_card(&theme, cx),
        };
        crate::auth_shell::shell(&page, theme, cx).child(card)
    }
}

impl Login {
    fn form_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let unlocking = self.unlocking(cx) && self.step == Step::Password;
        let (title, lede) = if self.entry.add_account {
            (m::auth_login_add_title(), m::auth_s_add_note())
        } else if unlocking {
            (m::auth_login_unlock_title(), m::auth_login_unlock_sub())
        } else {
            (m::auth_login_title(), m::desktop_login_sub())
        };
        let this = cx.entity().downgrade();
        let step = |id: &'static str, gate: Gate| {
            AuthStep::new(id, title)
                .lede(lede)
                .width(StepWidth::Narrow)
                .prominent()
                .gate(gate)
                .theme(theme)
        };
        let card = match self.step {
            Step::Identify => {
                let empty = self.identifier(cx).is_empty();
                let problem = self.identify_error.clone().or_else(|| self.error.clone());
                step("login-email-step", Gate::Closed)
                    .child(
                        FieldLabel::new(m::common_email_address())
                            .theme(theme)
                            .control(
                                TextField::new("login-email", &self.email)
                                    .size(FieldSize::Lg)
                                    .mono()
                                    .label(m::common_email_address())
                                    .invalid(self.identify_error.is_some())
                                    .disabled(self.passkey_busy || self.sealed)
                                    .theme(theme),
                            ),
                    )
                    .child(
                        Status::new("login-email-status")
                            .slot()
                            .tone(if problem.is_some() {
                                Tone::Bad
                            } else {
                                Tone::Hint
                            })
                            .text(problem.unwrap_or_default())
                            .theme(theme),
                    )
                    .children(self.passkey_shown.then(|| self.remember_box(theme, cx)))
                    .child(
                        Button::new("login-continue")
                            .primary()
                            .size(Size::Lg)
                            .block()
                            .label(m::common_continue())
                            .disabled(empty || self.locked())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| this.proceed(window, cx)).ok();
                            }),
                    )
                    .children(self.passkey_button(theme, cx))
            }
            Step::Password => {
                let change = {
                    let this = this.clone();
                    Link::new("login-change", m::auth_login_change_email())
                        .disabled(self.locked())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.change_email(window, cx))
                                .ok();
                        })
                };
                let ready =
                    !self.password.read(cx).state().read(cx).value().is_empty() && !self.sealed;
                let busy_label = if self.verifying {
                    m::auth_login_verifying()
                } else {
                    m::auth_login_signing_in()
                };
                step("login-password-step", Gate::Ajar)
                    .child(
                        AddressRow::new(self.identifier(cx))
                            .action(change)
                            .theme(theme),
                    )
                    .children(self.password_block(&theme, cx))
                    .child(
                        Button::new("login-submit")
                            .primary()
                            .size(Size::Lg)
                            .block()
                            .label(m::auth_sign_in())
                            .busy(self.busy && !self.sealed)
                            .busy_label(busy_label)
                            .disabled(!ready || self.passkey_busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| this.submit(window, cx)).ok();
                            }),
                    )
                    .children(self.passkey_button(theme, cx))
            }
        };
        let page = AuthPage::Login(self.entry.clone());
        card.children(
            (!self.entry.add_account)
                .then(|| crate::auth_shell::account_switch(&page, theme))
                .flatten(),
        )
        .when(self.step == Step::Identify, |card| {
            card.child(
                link_row(&theme).child(
                    Link::new("login-open-link", m::desktop_open_link_entry())
                        .muted()
                        .theme(theme)
                        .on_click(|_, _, cx| {
                            navigator(cx).update(cx, |nav, cx| {
                                nav.push(Route::Auth(AuthPage::OpenLink), cx)
                            });
                        }),
                ),
            )
        })
        .into_any_element()
    }

    fn passkey_button(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let this = cx.entity().downgrade();
        self.passkey_shown.then(|| {
            Button::new("login-passkey")
                .tonal()
                .size(Size::Lg)
                .block()
                .icon(IconName::Passkey)
                .label(m::auth_passkey_sign_in())
                .busy(self.passkey_busy)
                .busy_label(m::auth_passkey_waiting())
                .disabled(self.busy || self.sealed)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.with_passkey(window, cx))
                        .ok();
                })
                .into_any_element()
        })
    }

    fn remember_box(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        Checkbox::new("login-remember")
            .checked(self.remember)
            .label(m::auth_login_remember_me())
            .hint(m::auth_login_remember_hint())
            .disabled(self.locked())
            .theme(theme)
            .on_change(move |_, _, cx| {
                this.update(cx, |this, cx| {
                    this.remember = !this.remember;
                    cx.notify();
                })
                .ok();
            })
            .into_any_element()
    }

    fn again_card(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let back = this.clone();
        let (tone, text) = match &self.error {
            Some(error) => (Tone::Bad, error.clone()),
            None => (Tone::Hint, SharedString::default()),
        };
        AuthStep::new("login-passkey-again", m::auth_passkey_confirm_title())
            .lede(m::desktop_passkey_confirm_lede())
            .width(StepWidth::Narrow)
            .gate(Gate::Half)
            .theme(theme)
            .child(
                Status::new("login-passkey-status")
                    .slot()
                    .tone(tone)
                    .text(text)
                    .theme(theme),
            )
            .child(
                Button::new("login-passkey-open")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::auth_passkey_confirm_cta())
                    .busy(self.passkey_busy)
                    .busy_label(m::auth_passkey_waiting())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.passkey_again(window, cx))
                            .ok();
                    }),
            )
            .child(
                link_row(&theme).child(
                    Link::new("login-passkey-leave", m::auth_passkey_use_password())
                        .muted()
                        .disabled(self.locked())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            back.update(cx, |this, cx| this.leave_passkey(window, cx))
                                .ok();
                        }),
                ),
            )
            .into_any_element()
    }

    fn password_block(&self, theme: &Theme, cx: &mut Context<Self>) -> [AnyElement; 3] {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let forgot = {
            let this = this.clone();
            Link::new("login-forgot", m::auth_login_forgot_password())
                .disabled(self.locked())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.recover(cx)).ok();
                })
        };
        let (tone, text): (Tone, SharedString) = if self.sealed {
            (Tone::Ok, m::auth_login_signed_in().into())
        } else if let Some(error) = &self.error {
            (Tone::Bad, error.clone())
        } else {
            (Tone::Hint, SharedString::default())
        };
        [
            FieldLabel::new(m::common_password())
                .aux(forgot)
                .theme(theme)
                .control(self.password.clone())
                .into_any_element(),
            Status::new("login-status")
                .slot()
                .tone(tone)
                .text(text)
                .theme(theme)
                .into_any_element(),
            self.remember_box(theme, cx),
        ]
    }

    fn challenge_card(
        &self,
        challenge: &Challenge,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let lede: AnyElement = match challenge.method {
            Method::App => Spans::new(&m::auth_2fa_code_hint(&challenge.email))
                .text("lede", &theme)
                .into_any_element(),
            Method::Backup => {
                Text::new("lede".into(), m::auth_2fa_backup_hint().into()).into_any_element()
            }
            Method::Key => Spans::new(&m::auth_2fa_key_lede(&challenge.email))
                .text("lede", &theme)
                .into_any_element(),
        };
        let bad = challenge.error.is_some() && !challenge.edited;
        let busy = challenge.busy && !self.sealed;
        let (tone, text): (Tone, SharedString) = if self.sealed {
            (Tone::Ok, m::auth_login_signed_in().into())
        } else if bad {
            (Tone::Bad, challenge.error.clone().unwrap_or_default())
        } else if challenge.method == Method::App {
            (Tone::Hint, m::auth_2fa_code_refresh().into())
        } else {
            (Tone::Hint, SharedString::default())
        };
        let mut card = AuthStep::new("login-2fa-card", m::auth_2fa_title())
            .width(StepWidth::Narrow)
            .gate(Gate::Half)
            .lede_content(lede)
            .theme(theme);
        if challenge.upgrade {
            let note = Note::new("login-2fa-again").theme(theme).child(
                Spans::new(&m::auth_login_2fa_again_lede(&challenge.email)).text("text", &theme),
            );
            card = card.children(unfold("login-2fa-again-unfold", true, note, window, cx));
        }
        if challenge.method == Method::Key {
            return self.key_card(card, challenge, bad, busy, theme, cx);
        }
        let (field, ready, label, id): (AnyElement, bool, &str, &str) = match challenge.method {
            Method::App => {
                let value = self.code.read(cx).value(cx);
                (
                    CodeCells::new("login-code", &self.code, m::auth_s_2fa_code_label())
                        .invalid(bad)
                        .disabled(challenge.busy)
                        .theme(theme)
                        .into_any_element(),
                    value.chars().count() == thelemail_ui::auth::CODE_LENGTH,
                    m::auth_2fa_verify_code(),
                    "login-verify-code",
                )
            }
            Method::Backup => {
                let value = self.backup.read(cx).value();
                (
                    FieldLabel::new(m::auth_2fa_method_backup())
                        .theme(theme)
                        .control(
                            TextField::new("login-backup", &self.backup)
                                .size(FieldSize::Lg)
                                .mono()
                                .label(m::auth_2fa_method_backup())
                                .invalid(bad)
                                .disabled(challenge.busy)
                                .theme(theme),
                        )
                        .into_any_element(),
                    backup_ready(&value),
                    m::auth_2fa_use_backup(),
                    "login-verify-backup",
                )
            }
            Method::Key => unreachable!(),
        };
        let verify = this.clone();
        card = card
            .child(field)
            .child(
                Status::new("login-2fa-status")
                    .slot()
                    .tone(tone)
                    .text(text)
                    .theme(theme),
            )
            .child(
                Button::new(id)
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(label)
                    .busy(busy)
                    .busy_label(m::auth_2fa_checking())
                    .disabled(!ready || self.sealed)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        verify.update(cx, |this, cx| this.verify(window, cx)).ok();
                    }),
            );
        card.child(self.challenge_links(challenge, theme, cx))
            .into_any_element()
    }

    fn key_card(
        &self,
        card: AuthStep,
        challenge: &Challenge,
        bad: bool,
        busy: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        let status = if self.sealed {
            Status::new("login-2fa-status")
                .slot()
                .tone(Tone::Ok)
                .text(m::auth_login_signed_in())
                .theme(theme)
        } else {
            let (tone, rich) = if busy {
                (Tone::Busy, m::auth_2fa_key_busy())
            } else if bad {
                (Tone::Bad, m::auth_2fa_key_failed())
            } else if let Some(notice) = challenge.key_notice {
                (Tone::Bad, m::auth_2fa_key_notice(notice))
            } else {
                (Tone::Hint, m::auth_2fa_key_waiting())
            };
            Status::new("login-2fa-status")
                .slot()
                .tone(tone)
                .text(rich.plain())
                .theme(theme)
        };
        let start = this.clone();
        card.child(status)
            .child(
                Button::new("login-verify-key")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::auth_2fa_key_start())
                    .busy(busy)
                    .busy_label(m::auth_2fa_checking())
                    .disabled(self.sealed)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        start
                            .update(cx, |this, cx| this.verify_key(window, cx))
                            .ok();
                    }),
            )
            .child(self.challenge_links(challenge, theme, cx))
            .into_any_element()
    }

    fn challenge_links(
        &self,
        challenge: &Challenge,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let this = cx.entity().downgrade();
        let mut links = link_row(&theme);
        if challenge.methods.len() > 1 {
            let other = this.clone();
            links = links.child(
                Link::new("login-2fa-other", m::auth_2fa_try_another())
                    .disabled(challenge.busy || self.sealed)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        other.update(cx, |this, cx| this.choosing(true, cx)).ok();
                    }),
            );
        }
        let back = this.clone();
        links = links.child(
            Link::new(
                "login-2fa-back",
                if challenge.upgrade {
                    m::auth_family_invite_not_now()
                } else {
                    m::auth_2fa_back_to_sign_in()
                },
            )
            .muted()
            .disabled(challenge.busy || self.sealed)
            .theme(theme)
            .on_click(move |_, window, cx| {
                back.update(cx, |this, cx| this.leave_challenge(window, cx))
                    .ok();
            }),
        );
        links
    }

    fn switch_card(
        &self,
        challenge: &Challenge,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let options = challenge
            .methods
            .iter()
            .copied()
            .filter(|m| *m != challenge.method)
            .map(|method| {
                let (icon, label, pick, id) = match method {
                    Method::App => (
                        IconName::Phone,
                        m::auth_2fa_method_app(),
                        m::auth_2fa_method_app_pick(),
                        "login-2fa-pick-app",
                    ),
                    Method::Backup => (
                        IconName::Support,
                        m::auth_2fa_method_backup(),
                        m::auth_2fa_method_backup_pick(),
                        "login-2fa-pick-backup",
                    ),
                    Method::Key => (
                        IconName::Fingerprint,
                        m::auth_2fa_method_key(),
                        m::auth_2fa_method_key_pick(),
                        "login-2fa-pick-key",
                    ),
                };
                let this = this.clone();
                AuthOption::new(id, icon, label, pick)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.switch_method(method, window, cx))
                            .ok();
                    })
            });
        let back = this.clone();
        AuthStep::new("login-2fa-switch", m::auth_2fa_switch_title())
            .width(StepWidth::Narrow)
            .gate(Gate::Half)
            .lede(m::auth_2fa_switch_lede())
            .theme(theme)
            .child(div().flex().flex_col().gap(px(10.0)).children(options))
            .child(
                link_row(&theme).child(
                    Link::new("login-2fa-switch-back", m::common_back())
                        .muted()
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            back.update(cx, |this, cx| this.choosing(false, cx)).ok();
                        }),
                ),
            )
            .into_any_element()
    }
}

pub fn new(entry: Entry, window: &mut Window, cx: &mut App) -> Entity<Login> {
    cx.new(|cx| Login::new(entry, window, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_needs_a_local_part_a_domain_and_a_dot() {
        for good in ["ada@thelemail.test", "  ada@thelemail.test ", "a.b+c@x.co"] {
            assert!(is_email(good), "{good}");
        }
        for bad in [
            "",
            "ada",
            "ada@",
            "@thelemail.test",
            "ada@thelemail",
            "a da@x.co",
            "a@b@c.co",
            "ada@.co",
            "ada@x.",
        ] {
            assert!(!is_email(bad), "{bad}");
        }
    }

    #[test]
    fn two_factor_offers_what_the_desktop_can_answer() {
        let all = [
            TwoFactorMethod::Webauthn,
            TwoFactorMethod::Totp,
            TwoFactorMethod::BackupCode,
        ];
        assert_eq!(
            available(&all, true),
            vec![Method::Key, Method::App, Method::Backup]
        );
        assert_eq!(available(&all, false), vec![Method::App, Method::Backup]);
        assert_eq!(
            available(&[TwoFactorMethod::Webauthn], true),
            vec![Method::Key]
        );
        assert_eq!(
            available(&[TwoFactorMethod::Webauthn], false),
            vec![Method::Backup]
        );
        assert_eq!(available(&[], true), vec![Method::Backup]);
    }

    #[test]
    fn a_backup_code_needs_eight_characters() {
        assert!(!backup_ready("  ABCD-EF  "));
        assert!(backup_ready("ABCD-EFGH"));
    }
}
