use std::future::Future;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement, Render,
    SharedString, Subscription, Text, Window, div,
};
use thelemail_core::api::credential_migrations::{MigrationKind, TargetProof};
use thelemail_core::api::session::{self, CodeKind};
use thelemail_core::api::twofactor::{self, Proof};
use thelemail_core::credential_migration::{
    self as migration, ChangeError, CodeError, Outcome, Pending, Step,
};
use thelemail_core::password::{self, Confirmation, Requirements};
use thelemail_core::signin::{self, StepUpError};
use thelemail_i18n::m;
use thelemail_ui::auth::{PasswordChecks, WorkSteps};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::Note;
use thelemail_ui::field::{FieldLabel, PasswordField, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::{ActiveTokens, Theme};
use zeroize::Zeroizing;

use crate::account_head::blocked_message;
use crate::reauth::{Factors, Mode, code_ready, normalize_code};
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, done_screen, error_line, pane, shell};
use crate::settings::task;
use crate::webauthn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Verify,
    NewPassword,
    Run,
    TwoFactor,
    Done,
}

enum Enrolled {
    Loading,
    Loaded(Factors),
    Failed,
}

enum Confirmed {
    Changed,
    Failed(ChangeError),
    Refused(Box<Pending>, Option<&'static str>, bool),
    Expired,
}

fn verify_message(err: StepUpError) -> &'static str {
    match err {
        StepUpError::Upgrade => m::settings_ceremony_twofa_err_upgrade(),
        StepUpError::Password => m::settings_ceremony_password_err_incorrect(),
        StepUpError::NotVerified => m::settings_ceremony_twofa_err_not_verified(),
        StepUpError::Locked => m::settings_ceremony_password_err_rate_limited(),
        StepUpError::Network => m::settings_ceremony_password_err_verify_network(),
    }
}

fn code_message(err: CodeError) -> &'static str {
    match err {
        CodeError::Rejected => m::settings_ceremony_password_err_twofa_failed(),
        CodeError::Locked => m::settings_ceremony_password_err_rate_limited(),
        CodeError::Expired => m::settings_ceremony_password_err_expired(),
        CodeError::Unexpected | CodeError::Network => m::common_something_went_wrong(),
    }
}

fn change_message(err: ChangeError) -> &'static str {
    match err {
        ChangeError::Head(blocked) => blocked_message(blocked),
        ChangeError::Locked => m::settings_ceremony_password_err_locked(),
        ChangeError::ConfirmNeeded | ChangeError::Expired => {
            m::settings_ceremony_password_err_expired()
        }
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
    enrolled: Enrolled,
    pending: Option<Box<Pending>>,
    mode: Mode,
    open: Arc<()>,
    runtime: tokio::runtime::Handle,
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
        let runtime = cx.global::<Services>().runtime().clone();
        let mut this = Self {
            account_id,
            phase: Phase::Verify,
            current,
            fresh,
            confirm,
            code,
            enrolled: Enrolled::Loading,
            pending: None,
            mode: Mode::Totp,
            open: Arc::new(()),
            runtime,
            busy: false,
            error: None,
            progress: 0,
            retryable: true,
            _subscriptions: subscriptions,
        };
        this.load(window, cx);
        this
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.enrolled = Enrolled::Loading;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move {
                let resumed = migration::resume(&core, &account_id).await?;
                let status = session::two_factor_status(core.api(), &account_id).await?;
                Ok::<_, thelemail_core::api::ApiError>((resumed, Factors::of(&status.methods())))
            },
            |this, result, window, cx| {
                match result {
                    Ok((resumed, factors)) => {
                        this.mode = factors.first_mode();
                        this.enrolled = Enrolled::Loaded(factors);
                        if resumed == Some(MigrationKind::PasswordChange) {
                            this.succeed(window, cx);
                        }
                    }
                    Err(err) => {
                        tracing::warn!("password change: could not prepare: {err}");
                        this.enrolled = Enrolled::Failed;
                        this.error = Some(m::settings_ceremony_password_err_verify_network());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn value(field: &Entity<PasswordField>, cx: &Context<Self>) -> Zeroizing<String> {
        Zeroizing::new(field.read(cx).state().read(cx).value().to_string())
    }

    fn clear(field: &Entity<PasswordField>, window: &mut Window, cx: &mut Context<Self>) {
        let state = field.read(cx).state().clone();
        state.update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn factors(&self) -> Option<Factors> {
        match (&self.pending, &self.enrolled) {
            (Some(pending), _) => Some(Factors::of(pending.methods())),
            (None, Enrolled::Loaded(factors)) => Some(factors.clone()),
            (None, _) => None,
        }
    }

    fn needs_factor(&self) -> bool {
        matches!(&self.enrolled, Enrolled::Loaded(f) if f.needs_factor())
    }

    fn code_ready(&self, cx: &Context<Self>) -> bool {
        self.factors().is_some_and(|f| f.totp || f.backup)
            && code_ready(self.mode, &self.code.read(cx).value())
    }

    fn verify_ready(&self, cx: &Context<Self>) -> bool {
        matches!(self.enrolled, Enrolled::Loaded(_))
            && !Self::value(&self.current, cx).is_empty()
            && (!self.needs_factor() || self.code_ready(cx))
    }

    fn reset_code(&mut self, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(factors) = self.factors() {
            self.mode = factors.first_mode();
        }
        self.code.update(cx, |s, cx| {
            s.set_value("", window, cx);
            if focus {
                s.focus(window, cx);
            }
        });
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

    fn proof(&self, cx: &Context<Self>) -> Option<Proof> {
        let code = Zeroizing::new(self.code.read(cx).value().to_string());
        self.needs_factor().then(|| match self.mode {
            Mode::Totp => Proof::totp(&code),
            Mode::Backup => Proof::backup(&code),
        })
    }

    fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        self.busy = busy;
        self.current.update(cx, |f, cx| f.set_disabled(busy, cx));
        cx.notify();
    }

    fn verify(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if matches!(self.enrolled, Enrolled::Failed) {
            self.load(window, cx);
            return;
        }
        if !self.verify_ready(cx) {
            return;
        }
        let current = Self::value(&self.current, cx);
        let proof = self.proof(cx);
        self.error = None;
        self.set_busy(true, cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move {
                signin::step_up(&core, &account_id, &current, proof)
                    .await
                    .map_err(|err| (Some(verify_message(err)), err == StepUpError::NotVerified))
            },
            Self::verified,
        )
        .detach();
    }

    fn verify_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = Self::value(&self.current, cx);
        if self.busy || current.is_empty() || !webauthn::supported() {
            return;
        }
        let Some(anchor) = self.anchor(window, cx) else {
            return;
        };
        self.error = None;
        self.set_busy(true, cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move {
                let challenge = twofactor::webauthn_proof_init(core.api(), &account_id)
                    .await
                    .map_err(|err| {
                        tracing::warn!("password change: key challenge failed: {err}");
                        (Some(verify_message(StepUpError::Network)), false)
                    })?;
                let credential = webauthn::get(&challenge.public_key, anchor)
                    .await
                    .map_err(|err| (webauthn::message(&err), false))?;
                let proof = Proof::webauthn(&challenge.registration_id, credential);
                signin::step_up(&core, &account_id, &current, Some(proof))
                    .await
                    .map_err(|err| (Some(verify_message(err)), false))
            },
            Self::verified,
        )
        .detach();
    }

    fn verified(
        &mut self,
        result: Result<(), (Option<&'static str>, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_busy(false, cx);
        match result {
            Ok(()) => {
                self.reset_code(false, window, cx);
                self.phase = Phase::NewPassword;
                let state = self.fresh.read(cx).state().clone();
                state.update(cx, |s, cx| s.focus(window, cx));
            }
            Err((text, clear)) => {
                tracing::warn!("password change: verify failed");
                self.error = text;
                if clear {
                    self.code.update(cx, |s, cx| s.set_value("", window, cx));
                }
            }
        }
        cx.notify();
    }

    fn anchor(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<webauthn::Anchor> {
        match webauthn::anchor(window) {
            Ok(anchor) => Some(anchor),
            Err(err) => {
                self.error = webauthn::message(&err);
                cx.notify();
                None
            }
        }
    }

    fn submit_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.code_ready(cx) {
            return;
        }
        let Some(pending) = self.pending.take() else {
            return;
        };
        let code = Zeroizing::new(self.code.read(cx).value().to_string());
        let kind = match self.mode {
            Mode::Totp => CodeKind::Totp,
            Mode::Backup => CodeKind::Backup,
        };
        self.confirm(window, cx, async move {
            let answer = pending.confirm_code(kind, &code).await;
            (pending, answer.map_err(Err))
        });
    }

    fn submit_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !webauthn::supported() {
            return;
        }
        let Some(anchor) = self.anchor(window, cx) else {
            return;
        };
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.confirm(window, cx, async move {
            let answer = async {
                let options = pending.key_challenge().await.map_err(Err)?;
                let credential = webauthn::get(&options, anchor)
                    .await
                    .map_err(|err| Ok(webauthn::message(&err)))?;
                pending.confirm_key(&credential).await.map_err(Err)
            }
            .await;
            (pending, answer)
        });
    }

    fn confirm(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        answer: impl Future<
            Output = (
                Box<Pending>,
                Result<TargetProof, Result<Option<&'static str>, CodeError>>,
            ),
        > + Send
        + 'static,
    ) {
        self.busy = true;
        self.error = None;
        cx.notify();
        let open = Arc::downgrade(&self.open);
        let progress = self.follow(cx);
        task::run_in(
            window,
            cx,
            async move {
                let (pending, answer) = answer.await;
                match answer {
                    Ok(target) => match pending.complete(target, &progress).await {
                        Ok(()) => Some(Confirmed::Changed),
                        Err(err) => Some(Confirmed::Failed(err)),
                    },
                    Err(Err(CodeError::Expired)) => {
                        pending.abandon().await;
                        Some(Confirmed::Expired)
                    }
                    Err(_) if open.strong_count() == 0 => {
                        pending.abandon().await;
                        None
                    }
                    Err(Err(err)) => {
                        tracing::warn!("password change: two-factor failed: {err}");
                        Some(Confirmed::Refused(pending, Some(code_message(err)), true))
                    }
                    Err(Ok(text)) => Some(Confirmed::Refused(pending, text, false)),
                }
            },
            |this, result, window, cx| {
                this.busy = false;
                match result {
                    Some(Confirmed::Changed) => this.succeed(window, cx),
                    Some(Confirmed::Failed(err)) => this.fail(err),
                    Some(Confirmed::Expired) => this.fail(ChangeError::Expired),
                    Some(Confirmed::Refused(pending, text, clear)) => {
                        this.pending = Some(pending);
                        this.error = text;
                        if clear {
                            this.code.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                    }
                    None => {}
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn follow(&self, cx: &mut Context<Self>) -> impl Fn(Step) + Send + Sync + 'static {
        let (tx, rx) = async_channel::unbounded::<Step>();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    this.progress = match step {
                        Step::Staging => 0,
                        Step::Proving => 1,
                        Step::Activating => 2,
                    };
                    if this.busy {
                        this.phase = Phase::Run;
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        move |step| {
            let _ = tx.try_send(step);
        }
    }

    fn succeed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.current, &self.fresh, &self.confirm] {
            Self::clear(&field.clone(), window, cx);
        }
        self.error = None;
        self.phase = Phase::Done;
    }

    fn fail(&mut self, err: ChangeError) {
        tracing::warn!("password change: failed: {err}");
        self.phase = Phase::Run;
        self.error = Some(change_message(err));
        self.retryable = err.retryable();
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
        if self.busy
            || !matches!(self.phase, Phase::NewPassword | Phase::Run)
            || !self.new_ready(cx)
        {
            return;
        }
        let fresh = Self::value(&self.fresh, cx);
        self.busy = true;
        self.phase = Phase::Run;
        self.error = None;
        self.retryable = true;
        self.progress = 0;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let open = Arc::downgrade(&self.open);
        let progress = self.follow(cx);
        task::run_in(
            window,
            cx,
            async move {
                match migration::change_password(&core, &account_id, &fresh, &progress).await {
                    Ok(Outcome::TwoFactor(pending)) if open.strong_count() == 0 => {
                        pending.abandon().await;
                        None
                    }
                    other => Some(other),
                }
            },
            |this, result, window, cx| {
                this.busy = false;
                match result {
                    Some(Ok(Outcome::Complete)) => this.succeed(window, cx),
                    Some(Ok(Outcome::TwoFactor(pending))) => {
                        this.pending = Some(pending);
                        this.phase = Phase::TwoFactor;
                        this.reset_code(true, window, cx);
                    }
                    Some(Err(err)) => this.fail(err),
                    None => {}
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn drop_pending(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.runtime.spawn(pending.abandon());
        }
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_pending();
        self.error = None;
        self.progress = 0;
        self.retryable = true;
        self.phase = Phase::Verify;
        Self::clear(&self.current.clone(), window, cx);
        self.reset_code(false, window, cx);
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
        self.drop_pending();
        cx.emit(CeremonyEvent::Closed);
    }

    fn steps(&self) -> (Vec<&'static str>, usize) {
        let mut labels = vec![
            m::settings_ceremony_password_step_verify(),
            m::settings_ceremony_password_step_new(),
            m::settings_ceremony_password_step_rewrap(),
        ];
        let mut order = vec![Phase::Verify, Phase::NewPassword, Phase::Run];
        if self.needs_factor() {
            labels.push(m::settings_ceremony_password_step_twofa());
            order.push(Phase::TwoFactor);
        }
        labels.push(m::settings_ceremony_password_step_done());
        order.push(Phase::Done);
        let at = order.iter().position(|p| *p == self.phase).unwrap_or(0);
        (labels, at)
    }

    fn factor(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let factors = self.factors()?;
        let this = cx.weak_entity();
        let label = match self.mode {
            Mode::Totp => m::settings_ceremony_password_authenticator_code(),
            Mode::Backup => m::settings_ceremony_password_backup_code(),
        };
        let verifying = self.phase == Phase::Verify;
        let keyless = verifying && Self::value(&self.current, cx).is_empty();
        let group = pane()
            .when(factors.totp || factors.backup, |el| {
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
            .when(factors.totp && factors.backup, |el| {
                let toggle = this.clone();
                el.child(
                    div().child(
                        Button::new("pwc-mode")
                            .ghost()
                            .size(Size::Sm)
                            .label(match self.mode {
                                Mode::Totp => m::settings_ceremony_password_use_backup(),
                                Mode::Backup => m::settings_ceremony_password_use_authenticator(),
                            })
                            .disabled(self.busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = toggle.update(cx, |this, cx| this.toggle_mode(window, cx));
                            }),
                    ),
                )
            })
            .when(factors.key && webauthn::supported(), |el| {
                let key = this.clone();
                el.child(
                    div().child(
                        Button::new("pwc-key")
                            .tonal()
                            .size(Size::Sm)
                            .icon(IconName::Fingerprint)
                            .label(m::settings_ceremony_password_use_security_key())
                            .disabled(self.busy || keyless)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = key.update(cx, |this, cx| {
                                    if verifying {
                                        this.verify_key(window, cx);
                                    } else {
                                        this.submit_key(window, cx);
                                    }
                                });
                            }),
                    ),
                )
            });
        Some(group.into_any_element())
    }

    fn body(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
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
                .children(self.factor(theme, cx).filter(|_| self.needs_factor()))
                .children(error)
                .into_any_element(),
            Phase::TwoFactor => pane()
                .child(div().child(Text::new(
                    "pwc-twofa-lede".into(),
                    m::settings_ceremony_password_twofa_lede().into(),
                )))
                .children(self.factor(theme, cx))
                .children(error)
                .into_any_element(),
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
                            m::settings_ceremony_password_line_check(),
                            m::settings_ceremony_password_line_server(),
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
                IconName::Secure,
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
                .trailing(IconName::Right)
                .disabled(!enabled)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.primary(window, cx));
                })
        };
        match self.phase {
            Phase::Verify => {
                let failed = matches!(self.enrolled, Enrolled::Failed);
                let ready = !self.busy && (failed || self.verify_ready(cx));
                vec![
                    cancel.into_any_element(),
                    primary(
                        "pwc-continue",
                        if self.busy {
                            m::settings_ceremony_password_checking()
                        } else if failed {
                            m::common_retry()
                        } else {
                            m::common_continue()
                        },
                        ready,
                    )
                    .into_any_element(),
                ]
            }
            Phase::TwoFactor => {
                let ready = !self.busy && self.code_ready(cx);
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
        self.drop_pending();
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
            IconName::Secure,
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
