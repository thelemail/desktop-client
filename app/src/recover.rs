use std::time::{Duration, Instant};
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, Styled, Subscription, Task, Text, Window,
    div,
};
use thelemail_core::api::session::{CodeKind, TwoFactorMethod};
use thelemail_core::password::{self, Confirmation, Requirements, Strength};
use thelemail_core::recovery::{self, Outcome, Pending, Ready, RecoveryError, phrase};
use thelemail_i18n::m;
use thelemail_ui::auth::{
    AuthCard, AuthOption, CODE_LENGTH, CodeCells, CodeEvent, CodeState, DoneMark, PasswordChecks,
    StepPills, WordCell, WorkSteps, phrase_grid,
};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::feedback::{Link, Note, Status, Tone};
use thelemail_ui::field::{FieldLabel, FieldSize, PasswordField, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::rich::Spans;
use thelemail_ui::state::Latest;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::language;
use crate::nav::navigator;
use crate::router::{AuthPage, Entry, Route};
use crate::secure::CaptureGuard;
use crate::services::Services;
use crate::webauthn;

const BACKUP_MIN: usize = 8;
const BACKUP_MAX: usize = 48;
const BACKUP_PLACEHOLDER: &str = "XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX";
const ROW_FONT: f32 = 14.0;
const DONE_PAUSE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Phrase,
    NoPhrase,
    TwoFactor,
    Password,
    Working,
    Done,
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
    Recovery(RecoveryError),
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

fn looks_like_email(value: &str) -> bool {
    let value = value.trim();
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    let Some((name, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    let solid = |s: &str| !s.is_empty() && !s.chars().any(char::is_whitespace);
    solid(local) && solid(name) && solid(tld)
}

fn phrase_message(err: RecoveryError) -> SharedString {
    match err {
        RecoveryError::WrongPhrase => m::auth_recover_phrase_wrong().into(),
        RecoveryError::Legacy => m::auth_recover_reset_failed().into(),
        _ => m::auth_recover_phrase_server_error().into(),
    }
}

pub fn strength_label(strength: Strength, requirements: Requirements) -> SharedString {
    match strength {
        Strength::None => SharedString::default(),
        Strength::Weak if requirements.long_enough => m::auth_password_strength_weak().into(),
        Strength::Weak | Strength::Short => m::auth_password_strength_short().into(),
        Strength::Good => m::auth_password_strength_good().into(),
        Strength::Strong => m::auth_password_strength_strong().into(),
    }
}

struct Challenge {
    pending: Option<Pending>,
    methods: Vec<Method>,
    method: Method,
    choosing: bool,
    error: Option<SharedString>,
    edited: bool,
    busy: bool,
    key_notice: Option<&'static str>,
    _expiry: Task<()>,
}

pub struct Recover {
    step: Step,
    with_two_factor: bool,
    email: Entity<InputState>,
    words: Vec<Entity<InputState>>,
    settled: Vec<Zeroizing<String>>,
    checking: bool,
    phrase_error: Option<SharedString>,
    challenge: Option<Challenge>,
    code: Entity<CodeState>,
    backup: Entity<InputState>,
    ready: Option<Ready>,
    recovered_email: String,
    password: Entity<PasswordField>,
    confirm: Entity<PasswordField>,
    work_at: usize,
    work_error: Option<SharedString>,
    attempt: Latest,
    cancel: Option<watch::Sender<bool>>,
    _capture: CaptureGuard,
    _subscriptions: Vec<Subscription>,
}

impl Recover {
    pub fn new(email: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("you@yourdomain.com"));
        let words: Vec<Entity<InputState>> = (0..phrase::WORDS)
            .map(|_| cx.new(|cx| InputState::new(window, cx)))
            .collect();
        let code = cx.new(|cx| CodeState::new(window, cx));
        let backup = cx.new(|cx| InputState::new(window, cx).placeholder(BACKUP_PLACEHOLDER));
        let password = cx.new(|cx| {
            PasswordField::new("recover-password", window, cx)
                .size(FieldSize::Lg)
                .label(m::auth_recover_new_password_label())
        });
        let confirm = cx.new(|cx| {
            PasswordField::new("recover-confirm", window, cx)
                .size(FieldSize::Lg)
                .label(m::auth_recover_confirm_label())
        });
        language::follow(&password, window, cx, |p, _, cx| {
            p.set_label(m::auth_recover_new_password_label(), cx)
        });
        language::follow(&confirm, window, cx, |p, _, cx| {
            p.set_label(m::auth_recover_confirm_label(), cx)
        });
        let mut subscriptions = vec![
            cx.subscribe_in(
                &address,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.phrase_edited(cx),
                    InputEvent::PressEnter { .. } => this.focus_word(0, window, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &code,
                window,
                |this, _, event: &CodeEvent, window, cx| match event {
                    CodeEvent::Edit => this.code_edited(cx),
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
                        this.code_edited(cx);
                    }
                    InputEvent::PressEnter { .. } => this.verify(window, cx),
                    _ => {}
                },
            ),
        ];
        for state in [&password, &confirm] {
            let input = state.read(cx).state().clone();
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.password_edited(cx),
                    InputEvent::PressEnter { .. } => this.reset(window, cx),
                    _ => {}
                },
            ));
        }
        for (index, word) in words.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(
                word,
                window,
                move |this, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.word_changed(index, state, window, cx),
                    InputEvent::PressEnter { .. } => {
                        if index + 1 < phrase::WORDS {
                            this.focus_word(index + 1, window, cx);
                        } else {
                            this.verify_phrase(window, cx);
                        }
                    }
                    _ => {}
                },
            ));
        }
        let prefilled = email.filter(|e| looks_like_email(e));
        if let Some(value) = &prefilled {
            address.update(cx, |s, cx| s.set_value(value.trim().to_owned(), window, cx));
        }
        let recover = Self {
            step: Step::Phrase,
            with_two_factor: false,
            email: address,
            words,
            settled: vec![Zeroizing::new(String::new()); phrase::WORDS],
            checking: false,
            phrase_error: None,
            challenge: None,
            code,
            backup,
            ready: None,
            recovered_email: String::new(),
            password,
            confirm,
            work_at: 0,
            work_error: None,
            attempt: Latest::new(),
            cancel: None,
            _capture: CaptureGuard::new(window),
            _subscriptions: subscriptions,
        };
        if prefilled.is_some() {
            recover.focus_word(0, window, cx);
        } else {
            recover.email.update(cx, |s, cx| s.focus(window, cx));
        }
        recover
    }

    pub fn is_for(&self, email: &Option<String>, cx: &App) -> bool {
        email
            .as_deref()
            .is_none_or(|e| e.trim() == self.address(cx))
    }

    fn address(&self, cx: &App) -> String {
        self.email.read(cx).value().trim().to_owned()
    }

    fn word_values(&self, cx: &App) -> [Zeroizing<String>; phrase::WORDS] {
        std::array::from_fn(|i| Zeroizing::new(self.words[i].read(cx).value().to_string()))
    }

    fn all_filled(&self, cx: &App) -> bool {
        self.words
            .iter()
            .all(|w| !w.read(cx).value().trim().is_empty())
    }

    fn focus_word(&self, index: usize, window: &mut Window, cx: &mut App) {
        if let Some(word) = self.words.get(index) {
            word.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    fn phrase_edited(&mut self, cx: &mut Context<Self>) {
        if self.phrase_error.take().is_some() {
            cx.notify();
        }
    }

    fn word_changed(
        &mut self,
        index: usize,
        state: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = Zeroizing::new(state.read(cx).value().to_string());
        let mut words = self.word_values(cx);
        words[index].clone_from(&self.settled[index]);
        let pasted = phrase::inserted(&self.settled[index], &raw);
        if let Some(last) = phrase::spread(&mut words, index, pasted) {
            for (input, value) in self.words.iter().zip(words.iter()) {
                if input.read(cx).value().as_ref() != value.as_str() {
                    let value = value.to_string();
                    input.update(cx, |s, cx| s.set_value(value, window, cx));
                }
            }
            self.focus_word(last, window, cx);
        } else {
            let clean = phrase::clean_word(&raw);
            let advance = !clean.is_empty()
                && raw.trim_start().chars().any(char::is_whitespace)
                && index + 1 < phrase::WORDS;
            if clean != raw.as_str() {
                state.update(cx, |s, cx| s.set_value(clean, window, cx));
            }
            if advance {
                self.focus_word(index + 1, window, cx);
            }
        }
        for (settled, input) in self.settled.iter_mut().zip(&self.words) {
            let value = input.read(cx).value();
            if settled.as_str() != value.as_ref() {
                *settled = Zeroizing::new(value.to_string());
            }
        }
        self.phrase_edited(cx);
        cx.notify();
    }

    fn word_key(
        &mut self,
        index: usize,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "backspace"
            && index > 0
            && self.words[index].read(cx).value().is_empty()
        {
            self.focus_word(index - 1, window, cx);
            cx.stop_propagation();
        }
    }

    fn clear_words(&self, window: &mut Window, cx: &mut Context<Self>) {
        for word in &self.words {
            word.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    fn stop(&mut self) {
        self.attempt.invalidate();
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(true);
        }
    }

    fn verify_phrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Phrase || self.checking {
            return;
        }
        let email = self.address(cx);
        if !looks_like_email(&email) || !self.all_filled(cx) {
            return;
        }
        let words = self.word_values(cx);
        let joined = phrase::join(&words);
        if !phrase::is_valid(&joined) {
            self.phrase_error = Some(m::auth_s_recover_phrase_invalid().into());
            cx.notify();
            return;
        }
        self.stop();
        self.ready = None;
        self.challenge = None;
        let token = self.attempt.begin();
        let (cancel, cancelled) = watch::channel(false);
        self.cancel = Some(cancel);
        self.checking = true;
        self.phrase_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        let address = email.clone();
        runtime.spawn(async move {
            let outcome = recovery::verify_phrase(&core, &address, &joined, cancelled).await;
            drop(joined);
            let _ = done_tx.send(outcome).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(outcome) = done_rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.attempt.is_current(token) {
                    return;
                }
                this.cancel = None;
                this.checking = false;
                this.phrase_checked(outcome, email, window, cx);
            });
        })
        .detach();
    }

    fn phrase_checked(
        &mut self,
        outcome: Result<Outcome, RecoveryError>,
        email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(Outcome::TwoFactor(pending)) => {
                self.with_two_factor = true;
                self.recovered_email = email;
                self.open_challenge(pending, window, cx);
                self.step = Step::TwoFactor;
            }
            Ok(Outcome::Unlocked(ready)) => self.unlocked(ready, window, cx),
            Err(RecoveryError::Cancelled) => {}
            Err(err) => {
                tracing::warn!("recover: phrase not accepted: {err}");
                self.phrase_error = Some(phrase_message(err));
            }
        }
        cx.notify();
    }

    fn unlocked(&mut self, ready: Ready, window: &mut Window, cx: &mut Context<Self>) {
        self.recovered_email = ready.email().to_owned();
        self.ready = Some(ready);
        self.challenge = None;
        self.clear_passwords(window, cx);
        self.step = Step::Password;
        let state = self.password.read(cx).state().clone();
        state.update(cx, |s, cx| s.focus(window, cx));
    }

    fn back_to_phrase(
        &mut self,
        message: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stop();
        self.challenge = None;
        self.ready = None;
        self.checking = false;
        self.clear_passwords(window, cx);
        self.phrase_error = message;
        self.step = Step::Phrase;
        self.focus_word(0, window, cx);
        cx.notify();
    }

    fn open_challenge(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        let methods = available(pending.methods(), webauthn::supported());
        let method = methods[0];
        let wait = pending
            .expires_at()
            .saturating_duration_since(Instant::now());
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
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if this.challenge.is_some() {
                    this.back_to_phrase(Some(m::auth_recover_2fa_expired().into()), window, cx);
                }
            });
        });
        self.code.update(cx, |c, cx| c.clear(window, cx));
        self.backup.update(cx, |s, cx| s.set_value("", window, cx));
        self.challenge = Some(Challenge {
            pending: Some(pending),
            methods,
            method,
            choosing: false,
            error: None,
            edited: false,
            busy: false,
            key_notice: None,
            _expiry: expiry,
        });
        self.focus_code(window, cx);
        if method == Method::Key {
            self.verify_key(window, cx);
        }
    }

    fn focus_code(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(challenge) = &self.challenge {
            match challenge.method {
                Method::App => self.code.update(cx, |c, cx| c.focus(window, cx)),
                Method::Backup => self.backup.update(cx, |s, cx| s.focus(window, cx)),
                Method::Key => {}
            }
        }
    }

    fn code_edited(&mut self, cx: &mut Context<Self>) {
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

    fn code_ready(method: Method, code: &str) -> bool {
        match method {
            Method::App => code.chars().count() == CODE_LENGTH,
            Method::Backup => code.trim().chars().count() >= BACKUP_MIN,
            Method::Key => false,
        }
    }

    fn verify(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(challenge) = &self.challenge else {
            return;
        };
        if challenge.busy || challenge.choosing {
            return;
        }
        let method = challenge.method;
        let Some(kind) = method.kind() else {
            self.verify_key(window, cx);
            return;
        };
        let code = self.code_value(method, cx);
        if !Self::code_ready(method, &code) {
            return;
        }
        let Some(challenge) = &mut self.challenge else {
            return;
        };
        let Some(mut pending) = challenge.pending.take() else {
            return;
        };
        if pending.is_spent() {
            drop(pending);
            self.back_to_phrase(Some(m::auth_recover_2fa_expired().into()), window, cx);
            return;
        }
        challenge.busy = true;
        challenge.error = None;
        cx.notify();
        let token = self.attempt.begin();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let result = recovery::verify_two_factor(&mut pending, kind, &code).await;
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
        if challenge.busy || challenge.choosing || challenge.method != Method::Key {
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
        if pending.is_spent() {
            drop(pending);
            self.back_to_phrase(Some(m::auth_recover_2fa_expired().into()), window, cx);
            return;
        }
        challenge.busy = true;
        challenge.error = None;
        challenge.key_notice = None;
        challenge.edited = true;
        cx.notify();
        let token = self.attempt.begin();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let result = async {
                let options = recovery::key_challenge(&mut pending)
                    .await
                    .map_err(KeyFailure::Recovery)?;
                let credential = webauthn::get(&options, anchor)
                    .await
                    .map_err(KeyFailure::Key)?;
                recovery::verify_two_factor_key(&mut pending, &credential)
                    .await
                    .map_err(KeyFailure::Recovery)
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
                    Ok(ready) => this.verified(pending, Ok(ready), window, cx),
                    Err(KeyFailure::Recovery(err)) => this.verified(pending, Err(err), window, cx),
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
        result: Result<Ready, RecoveryError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(challenge) = &mut self.challenge else {
            return;
        };
        challenge.busy = false;
        match result {
            Ok(ready) => {
                drop(pending);
                self.unlocked(ready, window, cx);
            }
            Err(RecoveryError::CodeRejected) => {
                challenge.pending = Some(pending);
                challenge.edited = false;
                challenge.error = Some(m::auth_login_2fa_rejected().into());
            }
            Err(RecoveryError::CodeFailed) => {
                challenge.pending = Some(pending);
                challenge.edited = false;
                challenge.error = Some(m::auth_login_2fa_failed().into());
            }
            Err(RecoveryError::WrongPhrase) => {
                drop(pending);
                self.back_to_phrase(Some(m::auth_recover_phrase_wrong().into()), window, cx);
                return;
            }
            Err(err) => {
                tracing::warn!("recover: second factor ended: {err}");
                drop(pending);
                self.back_to_phrase(Some(m::auth_recover_2fa_expired().into()), window, cx);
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
            challenge.edited = true;
            challenge.key_notice = None;
        }
        self.code.update(cx, |c, cx| c.clear(window, cx));
        self.backup.update(cx, |s, cx| s.set_value("", window, cx));
        self.focus_code(window, cx);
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

    fn password_value(field: &Entity<PasswordField>, cx: &App) -> Zeroizing<String> {
        Zeroizing::new(field.read(cx).state().read(cx).value().to_string())
    }

    fn clear_passwords(&self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.password, &self.confirm] {
            let state = field.read(cx).state().clone();
            state.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    fn password_edited(&mut self, cx: &mut Context<Self>) {
        let password = Self::password_value(&self.password, cx);
        let confirm = Self::password_value(&self.confirm, cx);
        let bad = password::confirmation(&password, &confirm) == Confirmation::Mismatch;
        self.confirm.update(cx, |f, cx| f.set_invalid(bad, cx));
        cx.notify();
    }

    fn password_ready(&self, cx: &App) -> bool {
        let password = Self::password_value(&self.password, cx);
        let confirm = Self::password_value(&self.confirm, cx);
        Requirements::of(&password).all_met()
            && password::confirmation(&password, &confirm) == Confirmation::Matches
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Password || !self.password_ready(cx) {
            return;
        }
        let Some(ready) = self.ready.take() else {
            return;
        };
        let password = Self::password_value(&self.password, cx);
        self.clear_passwords(window, cx);
        self.step = Step::Working;
        self.work_at = 1;
        self.work_error = None;
        cx.notify();
        let token = self.attempt.begin();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let result = recovery::reset_password(ready, &password).await;
            drop(password);
            let _ = done_tx.send(result).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = done_rx.recv().await else {
                return;
            };
            let current = this
                .update(cx, |this, cx| {
                    if !this.attempt.is_current(token) {
                        return false;
                    }
                    match &result {
                        Ok(_) => this.work_at = 4,
                        Err(err) => {
                            tracing::warn!("recover: reset failed: {err}");
                            this.work_error = Some(if *err == RecoveryError::ResetExpired {
                                m::auth_recover_reset_expired().into()
                            } else {
                                m::auth_recover_reset_failed().into()
                            });
                        }
                    }
                    cx.notify();
                    result.is_ok()
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            cx.background_executor().timer(DONE_PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                if this.attempt.is_current(token) {
                    this.step = Step::Done;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_words(window, cx);
        self.work_at = 0;
        self.work_error = None;
        self.with_two_factor = false;
        self.back_to_phrase(None, window, cx);
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        self.stop();
        navigator(cx).update(cx, |nav, cx| nav.reset(Route::login(Entry::default()), cx));
    }

    fn no_phrase(&mut self, cx: &mut Context<Self>) {
        if !self.checking {
            self.step = Step::NoPhrase;
            cx.notify();
        }
    }

    fn look_for_phrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::Phrase;
        self.focus_word(0, window, cx);
        cx.notify();
    }

    fn pill_total(&self) -> usize {
        if self.with_two_factor { 4 } else { 3 }
    }
}

impl Drop for Recover {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Render for Recover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        self.password.update(cx, |p, cx| {
            p.set_label(m::auth_recover_new_password_label(), cx)
        });
        self.confirm
            .update(cx, |p, cx| p.set_label(m::auth_recover_confirm_label(), cx));
        let email = Some(self.address(cx)).filter(|e| !e.is_empty());
        let page = AuthPage::Recover { email };
        let card = match self.step {
            Step::Phrase => self.phrase_card(&theme, cx),
            Step::NoPhrase => self.no_phrase_card(&theme, cx),
            Step::TwoFactor => match self.challenge.as_ref() {
                Some(challenge) if challenge.choosing => self.switch_card(challenge, &theme, cx),
                Some(challenge) => self.challenge_card(challenge, &theme, cx),
                None => self.phrase_card(&theme, cx),
            },
            Step::Password => self.password_card(&theme, cx),
            Step::Working => self.working_card(&theme, cx),
            Step::Done => self.done_card(&theme, cx),
        };
        let _ = window;
        crate::auth_shell::shell(&page, theme, cx).child(card)
    }
}

impl Recover {
    fn phrase_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let bad = self.phrase_error.is_some();
        let cells: Vec<AnyElement> = self
            .words
            .iter()
            .enumerate()
            .map(|(i, word)| {
                let wrong = bad && phrase::is_bad_word(&word.read(cx).value());
                let keys = this.clone();
                div()
                    .min_w_0()
                    .on_key_down(move |event, window, cx| {
                        keys.update(cx, |this, cx| this.word_key(i, event, window, cx))
                            .ok();
                    })
                    .child(
                        WordCell::new(
                            ("recover-word", i),
                            i + 1,
                            word,
                            m::auth_s_word_label(i + 1, phrase::WORDS),
                        )
                        .invalid(wrong)
                        .disabled(self.checking)
                        .theme(theme),
                    )
                    .into_any_element()
            })
            .collect();
        let (tone, text): (Tone, SharedString) = match &self.phrase_error {
            Some(error) => (Tone::Bad, error.clone()),
            None => (Tone::Hint, m::auth_recover_phrase_tip().into()),
        };
        let ready = looks_like_email(&self.address(cx)) && self.all_filled(cx);
        let submit = this.clone();
        let none = this.clone();
        let login = this.clone();
        AuthCard::new("recover-phrase-card", m::auth_recover_title())
            .lede(m::auth_recover_sub())
            .theme(theme)
            .child(StepPills::new("recover-pills", self.pill_total(), 0).theme(theme))
            .child(
                FieldLabel::new(m::common_email_address())
                    .theme(theme)
                    .control(
                        TextField::new("recover-email", &self.email)
                            .size(FieldSize::Lg)
                            .mono()
                            .label(m::common_email_address())
                            .disabled(self.checking)
                            .theme(theme),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::auth_recover_phrase_label())
                            .theme(theme)
                            .control(phrase_grid().children(cells)),
                    )
                    .child(
                        Status::new("recover-phrase-status")
                            .tone(tone)
                            .text(text)
                            .theme(theme),
                    ),
            )
            .child(
                Button::new("recover-unlock")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::auth_recover_phrase_unlock())
                    .busy(self.checking)
                    .busy_label(m::auth_recover_phrase_checking())
                    .disabled(!ready)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        submit
                            .update(cx, |this, cx| this.verify_phrase(window, cx))
                            .ok();
                    }),
            )
            .child(
                row(&theme)
                    .justify_between()
                    .child(
                        Link::new("recover-no-phrase", m::auth_recover_no_phrase())
                            .muted()
                            .disabled(self.checking)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                none.update(cx, |this, cx| this.no_phrase(cx)).ok();
                            }),
                    )
                    .child(Spans::new(&m::auth_recover_remembered()).interactive(
                        "recover-remembered",
                        &theme,
                        move |_, _, cx| {
                            login.update(cx, |this, cx| this.sign_in(cx)).ok();
                        },
                    )),
            )
            .into_any_element()
    }

    fn no_phrase_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let look = this.clone();
        AuthCard::new("recover-nophrase-card", m::auth_recover_nophrase_title())
            .lede(m::auth_s_recover_nophrase())
            .theme(theme)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        AuthOption::info(
                            "recover-way-device",
                            m::auth_recover_way_device_title(),
                            m::auth_recover_way_device_body(),
                        )
                        .theme(theme),
                    )
                    .child(
                        AuthOption::info(
                            "recover-way-retry",
                            m::auth_recover_way_retry_title(),
                            m::auth_recover_way_retry_body(),
                        )
                        .theme(theme),
                    )
                    .child(
                        AuthOption::info(
                            "recover-way-reset",
                            m::auth_recover_way_reset_title(),
                            m::auth_recover_way_reset_body(),
                        )
                        .theme(theme),
                    ),
            )
            .child(
                Button::new("recover-look")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::auth_recover_look_for_phrase())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        look.update(cx, |this, cx| this.look_for_phrase(window, cx))
                            .ok();
                    }),
            )
            .child(
                row(&theme).child(
                    Link::new("recover-nophrase-back", m::auth_2fa_back_to_sign_in())
                        .muted()
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.sign_in(cx)).ok();
                        }),
                ),
            )
            .into_any_element()
    }

    fn challenge_card(
        &self,
        challenge: &Challenge,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let bad = challenge.error.is_some() && !challenge.edited;
        let (tone, text): (Tone, SharedString) = if challenge.method == Method::Key {
            if challenge.busy {
                (Tone::Busy, m::auth_2fa_key_busy().plain().into())
            } else if bad {
                (Tone::Bad, challenge.error.clone().unwrap_or_default())
            } else if let Some(notice) = challenge.key_notice {
                (Tone::Bad, notice.into())
            } else {
                (Tone::Hint, m::auth_2fa_key_waiting().plain().into())
            }
        } else if bad {
            (Tone::Bad, challenge.error.clone().unwrap_or_default())
        } else if challenge.method == Method::App {
            (Tone::Hint, m::auth_2fa_code_refresh().into())
        } else {
            (Tone::Hint, SharedString::default())
        };
        let (field, ready, label, id): (AnyElement, bool, &str, &str) = match challenge.method {
            Method::App => {
                let value = self.code.read(cx).value(cx);
                (
                    CodeCells::new("recover-code", &self.code, m::auth_s_2fa_code_label())
                        .invalid(bad)
                        .disabled(challenge.busy)
                        .theme(theme)
                        .into_any_element(),
                    Self::code_ready(Method::App, &value),
                    m::auth_2fa_verify_code(),
                    "recover-verify-code",
                )
            }
            Method::Backup => {
                let value = self.backup.read(cx).value();
                (
                    FieldLabel::new(m::auth_2fa_method_backup())
                        .theme(theme)
                        .control(
                            TextField::new("recover-backup", &self.backup)
                                .size(FieldSize::Lg)
                                .mono()
                                .label(m::auth_2fa_method_backup())
                                .invalid(bad)
                                .disabled(challenge.busy)
                                .theme(theme),
                        )
                        .into_any_element(),
                    Self::code_ready(Method::Backup, &value),
                    m::auth_2fa_use_backup(),
                    "recover-verify-backup",
                )
            }
            Method::Key => (
                div().into_any_element(),
                true,
                m::auth_2fa_key_start(),
                "recover-verify-key",
            ),
        };
        let verify = this.clone();
        let mut links = row(&theme);
        if challenge.methods.len() > 1 {
            let other = this.clone();
            links = links
                .child(
                    Link::new("recover-2fa-other", m::auth_2fa_try_another())
                        .disabled(challenge.busy)
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            other.update(cx, |this, cx| this.choosing(true, cx)).ok();
                        }),
                )
                .child(
                    div()
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child("·"),
                );
        }
        let back = this.clone();
        links = links.child(
            Link::new("recover-2fa-back", m::common_back())
                .muted()
                .disabled(challenge.busy)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    back.update(cx, |this, cx| this.back_to_phrase(None, window, cx))
                        .ok();
                }),
        );
        AuthCard::new("recover-2fa-card", m::auth_2fa_title())
            .lede(m::auth_recover_2fa_lede())
            .theme(theme)
            .child(StepPills::new("recover-pills", self.pill_total(), 1).theme(theme))
            .child(field)
            .child(
                Status::new("recover-2fa-status")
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
                    .busy(challenge.busy)
                    .busy_label(m::auth_2fa_checking())
                    .disabled(!ready)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        verify.update(cx, |this, cx| this.verify(window, cx)).ok();
                    }),
            )
            .child(links)
            .into_any_element()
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
                        IconName::Mobile,
                        m::auth_2fa_method_app(),
                        m::auth_2fa_method_app_pick(),
                        "recover-2fa-pick-app",
                    ),
                    Method::Backup => (
                        IconName::LifeRing,
                        m::auth_2fa_method_backup(),
                        m::auth_2fa_method_backup_pick(),
                        "recover-2fa-pick-backup",
                    ),
                    Method::Key => (
                        IconName::Fingerprint,
                        m::auth_2fa_method_key(),
                        m::auth_2fa_method_key_pick(),
                        "recover-2fa-pick-key",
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
        AuthCard::new("recover-2fa-switch", m::auth_2fa_switch_title())
            .lede(m::auth_2fa_switch_lede())
            .theme(theme)
            .child(div().flex().flex_col().gap(px(10.0)).children(options))
            .child(
                row(&theme).child(
                    Link::new("recover-2fa-switch-back", m::common_back())
                        .muted()
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            back.update(cx, |this, cx| this.choosing(false, cx)).ok();
                        }),
                ),
            )
            .into_any_element()
    }

    fn password_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let password = Self::password_value(&self.password, cx);
        let confirm = Self::password_value(&self.confirm, cx);
        let requirements = Requirements::of(&password);
        let strength = password::strength(&password);
        let confirmation = password::confirmation(&password, &confirm);
        let (tone, text): (Tone, SharedString) = match confirmation {
            Confirmation::Mismatch => (Tone::Bad, m::auth_register_passwords_mismatch().into()),
            Confirmation::Matches => (Tone::Ok, m::auth_register_passwords_match().into()),
            Confirmation::Empty | Confirmation::Typing => {
                (Tone::Hint, m::auth_s_confirm_hint().into())
            }
        };
        let ready = requirements.all_met() && confirmation == Confirmation::Matches;
        let submit = this.clone();
        let back = this.clone();
        let total = self.pill_total();
        AuthCard::new("recover-password-card", m::auth_recover_password_title())
            .lede_content(
                Spans::new(&m::auth_recover_password_sub(&self.recovered_email))
                    .text("lede", &theme),
            )
            .theme(theme)
            .child(StepPills::new("recover-pills", total, total - 2).theme(theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        FieldLabel::new(m::auth_recover_new_password_label())
                            .theme(theme)
                            .control(self.password.clone()),
                    )
                    .child(
                        PasswordChecks::new(
                            "recover-checks",
                            strength.score(),
                            strength_label(strength, requirements),
                        )
                        .check(
                            m::auth_password_req_length(password::MIN_LENGTH),
                            requirements.long_enough,
                        )
                        .check(m::auth_password_req_not_common(), requirements.uncommon)
                        .theme(theme),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::auth_recover_confirm_label())
                            .theme(theme)
                            .control(self.confirm.clone()),
                    )
                    .child(
                        Status::new("recover-confirm-status")
                            .tone(tone)
                            .text(text)
                            .theme(theme),
                    ),
            )
            .child(
                Note::new("recover-rewrap-note")
                    .theme(theme)
                    .child(Text::new(
                        "text".into(),
                        m::auth_s_recover_rewrap_note().into(),
                    )),
            )
            .child(
                Button::new("recover-reset")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::auth_recover_reset_password())
                    .disabled(!ready)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        submit.update(cx, |this, cx| this.reset(window, cx)).ok();
                    }),
            )
            .child(
                row(&theme).child(
                    Link::new("recover-password-back", m::common_back())
                        .muted()
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            back.update(cx, |this, cx| this.back_to_phrase(None, window, cx))
                                .ok();
                        }),
                ),
            )
            .into_any_element()
    }

    fn working_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let lines: Vec<SharedString> = vec![
            m::auth_recover_work_open().into(),
            m::auth_recover_work_derive().into(),
            m::auth_recover_work_rewrap().into(),
            m::auth_recover_work_retire().into(),
        ];
        let len = lines.len();
        let total = self.pill_total();
        let failed = self.work_error.is_some();
        let mut card = AuthCard::new("recover-working-card", m::auth_recover_working_title())
            .lede(m::auth_s_recover_working_note())
            .theme(theme)
            .child(
                StepPills::new("recover-pills", total, total - 1)
                    .fraction(self.work_at.min(len) as f32 / len as f32)
                    .theme(theme),
            )
            .child(
                WorkSteps::new("recover-work", lines, self.work_at)
                    .failed(failed)
                    .theme(theme),
            );
        if let Some(error) = &self.work_error {
            let again = this.clone();
            card = card
                .child(
                    Note::error("recover-work-error")
                        .theme(theme)
                        .child(Text::new("text".into(), error.clone())),
                )
                .child(
                    Button::new("recover-start-over")
                        .primary()
                        .size(Size::Lg)
                        .block()
                        .label(m::auth_recover_start_over())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            again
                                .update(cx, |this, cx| this.start_over(window, cx))
                                .ok();
                        }),
                )
                .child(
                    row(&theme).child(
                        Link::new("recover-work-back", m::auth_2fa_back_to_sign_in())
                            .muted()
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| this.sign_in(cx)).ok();
                            }),
                    ),
                );
        }
        card.into_any_element()
    }

    fn done_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        AuthCard::new("recover-done-card", m::auth_recover_done_title())
            .lede(m::auth_s_recover_done())
            .theme(theme)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .child(DoneMark::new("recover-done-mark").theme(theme)),
            )
            .child(
                Note::new("recover-done-signed-out")
                    .ok()
                    .theme(theme)
                    .child(Text::new(
                        "text".into(),
                        m::auth_recover_done_signed_out().into(),
                    )),
            )
            .child(
                Note::new("recover-done-retired")
                    .ok()
                    .theme(theme)
                    .child(Text::new(
                        "text".into(),
                        m::auth_recover_done_phrase_retired().into(),
                    )),
            )
            .child(
                Button::new("recover-done-sign-in")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::auth_recover_done_sign_in())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| this.sign_in(cx)).ok();
                    }),
            )
            .into_any_element()
    }
}

fn row(theme: &Theme) -> gpui_kit::Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .font_family(FONT_SANS.name)
        .text_size(px(ROW_FONT * FONT_SANS.size_adjust))
        .text_color(theme.color(ColorToken::FgMuted))
}

pub fn new(email: Option<String>, window: &mut Window, cx: &mut App) -> Entity<Recover> {
    cx.new(|cx| Recover::new(email, window, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_needs_text_on_both_sides_of_the_at_and_a_dot() {
        assert!(looks_like_email(" nora@thelemail.test "));
        assert!(!looks_like_email("nora@thelemail"));
        assert!(!looks_like_email("no ra@thelemail.test"));
        assert!(!looks_like_email("@thelemail.test"));
    }

    #[test]
    fn strength_labels_follow_the_web_meter() {
        let short = Requirements::of("abc");
        assert_eq!(
            strength_label(Strength::Weak, short),
            SharedString::from(m::auth_password_strength_short())
        );
        let common = Requirements::of("000000000000");
        assert_eq!(
            strength_label(Strength::Weak, common),
            SharedString::from(m::auth_password_strength_weak())
        );
        assert!(strength_label(Strength::None, short).is_empty());
    }
}
