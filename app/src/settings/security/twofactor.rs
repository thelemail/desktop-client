use std::sync::Arc;
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::icon_tile::IconTile;
use thelemail_ui::text::TextTokens as _;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, Image, ImageFormat, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Text, Window, div, img,
};
use thelemail_core::api::ApiError;
use thelemail_core::api::ErrorCode;
use thelemail_core::api::twofactor::{self, EnrollAction, Proof, Status};
use thelemail_core::passkeys::{self, PasskeyStepUpError};
use thelemail_core::security;
use thelemail_core::signin::StepUpError;
use thelemail_i18n::m;
use thelemail_ui::auth::{CodeCells, CodeEvent, CodeState};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{OptionTiles, Tile};
use thelemail_ui::feedback::{Status as StatusLine, Tone};
use thelemail_ui::field::{FieldLabel, PasswordField, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use zeroize::Zeroizing;

use super::Method;
use super::codes::{Codes, leave_confirm};
use super::{date_style, keys_supported};
use crate::reauth::{Factors, Mode, code_ready, error_text, normalize_code};
use crate::secure::CaptureGuard;
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, done_screen, error_line, pane, shell};
use crate::settings::task;
use crate::webauthn::{self, Attachment};
use thelemail_core::api::session::TwoFactorMethod;

const TOTP_LENGTH: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Method,
    Setup,
    Backup,
    Done,
}

pub fn secret_groups(secret: &str) -> String {
    secret
        .chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn methods_of(status: &Status) -> Vec<TwoFactorMethod> {
    let mut out = Vec::new();
    if status.totp_active() {
        out.push(TwoFactorMethod::Totp);
    }
    if !status.webauthn_credentials.is_empty() {
        out.push(TwoFactorMethod::Webauthn);
    }
    if status
        .backup_codes
        .as_ref()
        .is_some_and(|b| b.remaining > 0)
    {
        out.push(TwoFactorMethod::BackupCode);
    }
    out
}

fn step_up_expired(err: &ApiError) -> bool {
    matches!(err.code(), Some(ErrorCode::StepUpRequired))
}

enum Failure {
    Api(ApiError),
    Key(webauthn::Error),
}

enum Refused {
    StepUp(StepUpError),
    Shown(&'static str),
    Silent,
}

fn key_refusal(err: &webauthn::Error) -> Refused {
    webauthn::message(err).map_or(Refused::Silent, Refused::Shown)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProofSource {
    Code,
    Key,
    Passkey,
}

fn now_millis() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

struct Qr {
    image: Arc<Image>,
    secret: Zeroizing<String>,
    _capture: CaptureGuard,
}

pub struct TwoFactorCeremony {
    account_id: String,
    email: String,
    initial: Option<Method>,
    step: Step,
    method: Method,
    status: Option<Status>,
    password: Entity<PasswordField>,
    proof_code: Entity<InputState>,
    mode: Mode,
    passkey: bool,
    grant: Option<(EnrollAction, Zeroizing<String>)>,
    qr: Option<Qr>,
    totp: Entity<CodeState>,
    key_name: Entity<InputState>,
    codes: Option<Entity<Codes>>,
    busy: bool,
    confirm_error: Option<&'static str>,
    setup_error: Option<&'static str>,
    leaving: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for TwoFactorCeremony {}

impl TwoFactorCeremony {
    pub fn new(
        account_id: String,
        email: String,
        initial: Option<Method>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let password = cx.new(|cx| {
            PasswordField::new("tfc-password", window, cx)
                .label(m::settings_ceremony_twofa_password())
                .placeholder(m::settings_ceremony_twofa_password_placeholder())
        });
        let proof_code = cx.new(|cx| InputState::new(window, cx));
        let totp = cx.new(|cx| CodeState::new(window, cx));
        let key_name = cx.new(|cx| InputState::new(window, cx));
        let password_state = password.read(cx).state().clone();
        let subscriptions = vec![
            cx.subscribe_in(
                &password_state,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.confirm_identity(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &proof_code,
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
                    InputEvent::PressEnter { .. } => this.confirm_identity(window, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &totp,
                window,
                |this, _, event: &CodeEvent, window, cx| match event {
                    CodeEvent::Edit => {
                        this.setup_error = None;
                        cx.notify();
                    }
                    CodeEvent::Enter => this.activate_totp(window, cx),
                },
            ),
            cx.subscribe_in(
                &key_name,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.register_key(window, cx),
                    InputEvent::Change => {
                        this.setup_error = None;
                        cx.notify();
                    }
                    _ => {}
                },
            ),
        ];
        let method = initial.unwrap_or(if keys_supported() {
            Method::Device
        } else {
            Method::Totp
        });
        let mut this = Self {
            account_id,
            email,
            initial,
            step: if initial.is_some() {
                Step::Setup
            } else {
                Step::Method
            },
            method,
            status: None,
            password,
            proof_code,
            mode: Mode::Totp,
            passkey: false,
            grant: None,
            qr: None,
            totp,
            key_name,
            codes: None,
            busy: false,
            confirm_error: None,
            setup_error: None,
            leaving: false,
            _subscriptions: subscriptions,
        };
        this.load_status(cx);
        this.load_passkey(cx);
        if this.step == Step::Setup {
            this.reset_key_name(window, cx);
            this.focus_password(window, cx);
        }
        this
    }

    fn load_status(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run(
            cx,
            async move { twofactor::status(core.api(), &account_id).await },
            |this, result, cx| {
                match result {
                    Ok(status) => {
                        let factors = Factors::of(&methods_of(&status));
                        this.mode = factors.first_mode();
                        this.status = Some(status);
                    }
                    Err(err) => {
                        tracing::warn!("twofa: loading the sign-in methods failed: {err}");
                        this.confirm_error = Some(m::settings_ceremony_twofa_err_network());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn load_passkey(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run(
            cx,
            async move { webauthn::has_passkeys(&core, &account_id).await },
            |this, offered, cx| {
                let untouched = this.password.read(cx).state().read(cx).value().is_empty();
                this.passkey = offered && untouched;
                cx.notify();
            },
        )
        .detach();
    }

    fn factors(&self) -> Option<Factors> {
        self.status.as_ref().map(|s| Factors::of(&methods_of(s)))
    }

    fn action(&self) -> EnrollAction {
        match self.method {
            Method::Totp => EnrollAction::Totp,
            Method::Device | Method::Key => EnrollAction::Webauthn,
        }
    }

    fn unlocked(&self) -> bool {
        self.grant
            .as_ref()
            .is_some_and(|(a, _)| *a == self.action())
    }

    fn focus_password(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.password.read(cx).state().clone();
        state.update(cx, |s, cx| s.focus(window, cx));
    }

    fn can_confirm(&self, cx: &Context<Self>) -> bool {
        let Some(factors) = self.factors() else {
            return false;
        };
        let password = !self.password.read(cx).state().read(cx).value().is_empty();
        let code = self.proof_code.read(cx).value();
        !self.busy
            && password
            && (!factors.needs_factor() || (factors.needs_code() && code_ready(self.mode, &code)))
    }

    fn choose(&mut self, value: SharedString, cx: &mut Context<Self>) {
        self.method = match value.as_ref() {
            "device" => Method::Device,
            "key" => Method::Key,
            _ => Method::Totp,
        };
        cx.notify();
    }

    fn reset_key_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.method == Method::Totp {
            return;
        }
        let style = date_style(&self.account_id, cx);
        let name = webauthn::default_key_name(self.method == Method::Key, now_millis(), &style);
        self.key_name
            .update(cx, |s, cx| s.set_value(name, window, cx));
    }

    fn key_name_value(&self, cx: &Context<Self>) -> String {
        self.key_name.read(cx).value().trim().to_owned()
    }

    fn key_name_ok(&self, cx: &Context<Self>) -> bool {
        let name = self.key_name_value(cx);
        !name.is_empty() && name.chars().count() <= webauthn::KEY_NAME_MAX_LENGTH
    }

    fn can_use_key(&self, cx: &Context<Self>) -> bool {
        let password = !self.password.read(cx).state().read(cx).value().is_empty();
        !self.busy && password && keys_supported() && self.factors().is_some_and(|f| f.key)
    }

    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.setup_error = None;
        self.step = Step::Setup;
        self.reset_key_name(window, cx);
        if self.unlocked() {
            self.load_totp(window, cx);
        } else {
            self.focus_password(window, cx);
        }
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.initial.is_some() {
            cx.emit(CeremonyEvent::Closed);
            return;
        }
        self.step = Step::Method;
        self.setup_error = None;
        self.confirm_error = None;
        cx.notify();
    }

    fn confirm_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_with(ProofSource::Code, window, cx);
    }

    fn confirm_with(&mut self, source: ProofSource, window: &mut Window, cx: &mut Context<Self>) {
        let ready = match source {
            ProofSource::Code => self.can_confirm(cx),
            ProofSource::Key => self.can_use_key(cx),
            ProofSource::Passkey => self.passkey && !self.busy,
        };
        if self.step != Step::Setup || self.unlocked() || !ready {
            return;
        }
        let needs_factor = self.factors().is_some_and(|f| f.needs_factor());
        let anchor = match source {
            ProofSource::Key | ProofSource::Passkey => match webauthn::anchor(window) {
                Ok(anchor) => Some(anchor),
                Err(err) => {
                    self.confirm_error = webauthn::message(&err);
                    cx.notify();
                    return;
                }
            },
            ProofSource::Code => None,
        };
        let code = Zeroizing::new(self.proof_code.read(cx).value().to_string());
        let proof = (source == ProofSource::Code && needs_factor).then(|| match self.mode {
            Mode::Totp => Proof::totp(&code),
            Mode::Backup => Proof::backup(&code),
        });
        drop(code);
        let password = Zeroizing::new(self.password.read(cx).state().read(cx).value().to_string());
        let action = self.action();
        self.busy = true;
        self.confirm_error = None;
        self.password.update(cx, |f, cx| f.set_disabled(true, cx));
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move {
                if let (ProofSource::Passkey, Some(anchor)) = (source, anchor) {
                    return passkeys::enroll_grant(&core, &account_id, &anchor, action)
                        .await
                        .map_err(|err| match err {
                            PasskeyStepUpError::Prompt(err) => key_refusal(&err),
                            PasskeyStepUpError::Refused(err) => Refused::StepUp(err),
                        });
                }
                let proof = match anchor {
                    Some(anchor) => {
                        let challenge = twofactor::webauthn_proof_init(core.api(), &account_id)
                            .await
                            .map_err(|err| {
                                tracing::warn!("twofa: key proof init failed: {err}");
                                Refused::Shown(m::settings_ceremony_twofa_err_network())
                            })?;
                        let credential = webauthn::get(&challenge.public_key, anchor)
                            .await
                            .map_err(|err| key_refusal(&err))?;
                        Some(Proof::webauthn(&challenge.registration_id, credential))
                    }
                    None => proof,
                };
                security::enroll_grant(&core, &account_id, &password, action, proof)
                    .await
                    .map_err(Refused::StepUp)
            },
            move |this, result, window, cx| {
                this.busy = false;
                this.password.update(cx, |f, cx| f.set_disabled(false, cx));
                let result = match result {
                    Ok(grant) => Ok(grant),
                    Err(Refused::StepUp(err)) => Err(err),
                    Err(Refused::Shown(text)) => {
                        this.confirm_error = Some(text);
                        cx.notify();
                        return;
                    }
                    Err(Refused::Silent) => {
                        cx.notify();
                        return;
                    }
                };
                match result {
                    Ok(grant) => {
                        this.grant = Some((action, grant));
                        let state = this.password.read(cx).state().clone();
                        state.update(cx, |s, cx| s.set_value("", window, cx));
                        this.proof_code
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        if this.method == Method::Totp {
                            this.load_totp(window, cx);
                        }
                    }
                    Err(err) => {
                        tracing::warn!("twofa: step-up failed: {err}");
                        this.confirm_error = Some(error_text(err));
                        if err == StepUpError::NotVerified {
                            this.proof_code
                                .update(cx, |s, cx| s.set_value("", window, cx));
                        }
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn relock(&mut self) {
        self.grant = None;
        self.qr = None;
        self.confirm_error = Some(m::settings_ceremony_twofa_err_step_up_expired());
    }

    fn load_totp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.qr.is_some() || self.method != Method::Totp {
            return;
        }
        let Some((_, grant)) = self.grant.clone() else {
            return;
        };
        self.busy = true;
        self.setup_error = None;
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move {
                let setup = twofactor::totp_init(core.api(), &account_id, &grant).await?;
                let png = setup.qr_png().unwrap_or_default();
                Ok::<_, ApiError>((png, setup.secret().unwrap_or_default()))
            },
            |this, result, window, cx| {
                this.busy = false;
                match result {
                    Ok((png, secret)) => {
                        this.qr = Some(Qr {
                            image: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
                            secret,
                            _capture: CaptureGuard::new(window),
                        });
                        this.totp.update(cx, |s, cx| s.focus(window, cx));
                    }
                    Err(err) if step_up_expired(&err) => this.relock(),
                    Err(err) => {
                        tracing::warn!("twofa: enroll init failed: {err}");
                        this.setup_error = Some(match err.status() {
                            Some(503) => m::settings_ceremony_twofa_err_unavailable(),
                            _ => m::settings_ceremony_twofa_err_start(),
                        });
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn activate_totp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = Zeroizing::new(self.totp.read(cx).value(cx).to_string());
        if self.busy || code.len() != TOTP_LENGTH {
            return;
        }
        let Some((_, grant)) = self.grant.clone() else {
            return;
        };
        self.busy = true;
        self.setup_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move {
                let activated =
                    twofactor::totp_activate(core.api(), &account_id, &code, &grant).await?;
                security::adopt(&core, &account_id, &activated.session);
                Ok::<_, ApiError>(activated.backup_codes.clone())
            },
            |this, result, window, cx| {
                this.busy = false;
                match result {
                    Ok(codes) => this.finish_activation(codes, window, cx),
                    Err(err) if step_up_expired(&err) => {
                        this.relock();
                        this.totp.update(cx, |s, cx| s.clear(window, cx));
                    }
                    Err(err) => {
                        tracing::warn!("twofa: totp activate failed: {err}");
                        this.setup_error = Some(match err.status() {
                            Some(400 | 401) => m::settings_ceremony_twofa_err_mismatch(),
                            _ => m::settings_ceremony_twofa_err_verify(),
                        });
                        this.totp.update(cx, |s, cx| s.clear(window, cx));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn register_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.method == Method::Totp || !self.key_name_ok(cx) {
            return;
        }
        let Some((_, grant)) = self.grant.clone() else {
            return;
        };
        let anchor = match webauthn::anchor(window) {
            Ok(anchor) => anchor,
            Err(err) => {
                self.setup_error = webauthn::message(&err);
                cx.notify();
                return;
            }
        };
        let attachment = match self.method {
            Method::Device => Attachment::Platform,
            _ => Attachment::CrossPlatform,
        };
        let name = self.key_name_value(cx);
        self.busy = true;
        self.setup_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move {
                let api = core.api();
                let registration = twofactor::webauthn_init(api, &account_id, &grant)
                    .await
                    .map_err(Failure::Api)?;
                let credential = webauthn::create(&registration.public_key, attachment, anchor)
                    .await
                    .map_err(Failure::Key)?;
                let activated = twofactor::webauthn_activate(
                    api,
                    &account_id,
                    &registration.registration_id,
                    &credential,
                    &name,
                    &grant,
                )
                .await
                .map_err(Failure::Api)?;
                security::adopt(&core, &account_id, &activated.session);
                Ok(activated.backup_codes.clone())
            },
            |this, result, window, cx| {
                this.busy = false;
                match result {
                    Ok(codes) => this.finish_activation(codes, window, cx),
                    Err(Failure::Key(err)) => this.setup_error = webauthn::message(&err),
                    Err(Failure::Api(err)) if step_up_expired(&err) => this.relock(),
                    Err(Failure::Api(err)) => {
                        tracing::warn!("twofa: webauthn activate failed: {err}");
                        this.setup_error = Some(match err.status() {
                            Some(409) => m::settings_ceremony_twofa_err_key_registered(),
                            Some(401) => m::settings_ceremony_twofa_err_key_not_verified(),
                            _ => m::settings_ceremony_twofa_err_register(),
                        });
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn key_pane(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let is_key = self.method == Method::Key;
        let name_ok = self.key_name_ok(cx);
        let this = cx.weak_entity();
        let center = |id: &'static str, text: &'static str| {
            div()
                .w_full()
                .text_center()
                .text_color(theme.color(ColorToken::Fg))
                .child(Text::new(id.into(), text.into()))
        };
        pane()
            .items_center()
            .child(IconTile::new(
                if is_key {
                    IconName::Usb
                } else {
                    IconName::Fingerprint
                },
                72.0,
                40.0,
                theme.color(ColorToken::Pine100),
                theme.color(ColorToken::Pine700),
            ))
            .child(center(
                "tfc-key-instruct",
                if is_key {
                    m::settings_ceremony_twofa_key_instruct()
                } else {
                    m::settings_ceremony_twofa_device_instruct()
                },
            ))
            .when(is_key, |el| {
                el.child(center(
                    "tfc-key-chooser",
                    m::settings_ceremony_twofa_key_chooser(),
                ))
            })
            .child(
                div().w_full().child(
                    FieldLabel::new(m::settings_ceremony_twofa_key_name_label())
                        .theme(theme)
                        .control(
                            TextField::new("tfc-key-name", &self.key_name)
                                .label(m::settings_ceremony_twofa_key_name_label())
                                .invalid(!name_ok)
                                .disabled(self.busy)
                                .theme(theme),
                        ),
                ),
            )
            .child(
                StatusLine::new("tfc-key-name-hint")
                    .tone(if name_ok { Tone::Hint } else { Tone::Bad })
                    .text(if name_ok {
                        m::settings_ceremony_twofa_key_name_hint()
                    } else {
                        m::settings_ceremony_twofa_key_name_required()
                    })
                    .theme(theme),
            )
            .child(
                Button::new("tfc-key-go")
                    .tonal()
                    .icon(if is_key {
                        IconName::Pointer
                    } else {
                        IconName::Face
                    })
                    .label(if self.busy {
                        m::settings_ceremony_twofa_waiting()
                    } else if is_key {
                        m::settings_ceremony_twofa_touch_key()
                    } else {
                        m::settings_ceremony_twofa_use_touch_id()
                    })
                    .disabled(self.busy || !name_ok)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.register_key(window, cx));
                    }),
            )
            .children(
                self.setup_error
                    .map(|text| error_line("tfc-setup-error", text, theme)),
            )
            .into_any_element()
    }

    fn finish_activation(
        &mut self,
        codes: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.grant = None;
        self.qr = None;
        match codes.filter(|c| !c.is_empty()) {
            Some(codes) => {
                let email = self.email.clone();
                let view = cx.new(|_| Codes::new(codes, email, window));
                self._subscriptions
                    .push(cx.observe(&view, |_, _, cx| cx.notify()));
                self.codes = Some(view);
                self.step = Step::Backup;
            }
            None => self.step = Step::Done,
        }
    }

    fn codes_saved(&self, cx: &Context<Self>) -> bool {
        self.codes.as_ref().is_some_and(|c| c.read(cx).saved())
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.codes = None;
        cx.emit(CeremonyEvent::Completed);
    }

    fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.busy && self.unlocked() {
            return;
        }
        match self.step {
            Step::Backup if !self.codes_saved(cx) => {
                self.leaving = true;
                cx.notify();
            }
            Step::Backup | Step::Done => self.finish(cx),
            _ => cx.emit(CeremonyEvent::Closed),
        }
    }

    fn step_index(&self) -> usize {
        match self.step {
            Step::Method => 0,
            Step::Setup => 1,
            Step::Backup => 2,
            Step::Done => 3,
        }
    }

    fn tiles(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let totp_active = self.status.as_ref().is_some_and(Status::totp_active);
        let this = cx.weak_entity();
        let tile = |value: &'static str,
                    icon: IconName,
                    title: &'static str,
                    desc: &'static str,
                    recommended: bool,
                    note: Option<&'static str>| {
            let tile = Tile::new(value, title)
                .icon(icon)
                .description(note.unwrap_or(desc))
                .disabled(note.is_some());
            if recommended && note.is_none() {
                tile.badge(m::settings_ceremony_twofa_recommended())
            } else {
                tile
            }
        };
        let unsupported = (!keys_supported()).then(m::settings_ceremony_twofa_note_unsupported);
        let value = match self.method {
            Method::Device => "device",
            Method::Key => "key",
            Method::Totp => "totp",
        };
        OptionTiles::new(
            "tfc-methods",
            vec![
                tile(
                    "device",
                    IconName::Fingerprint,
                    m::settings_ceremony_twofa_device_title(),
                    m::settings_ceremony_twofa_device_desc(),
                    true,
                    unsupported,
                ),
                tile(
                    "key",
                    IconName::Usb,
                    m::settings_ceremony_twofa_key_title(),
                    m::settings_ceremony_twofa_key_desc(),
                    true,
                    unsupported,
                ),
                tile(
                    "totp",
                    IconName::Phone,
                    m::settings_ceremony_twofa_totp_title(),
                    m::settings_ceremony_twofa_totp_desc(),
                    false,
                    totp_active.then(m::settings_ceremony_twofa_note_active),
                ),
            ],
        )
        .label(m::settings_ceremony_twofa_step_method())
        .value(Some(value))
        .columns(1)
        .theme(theme)
        .on_change(move |value, _, cx| {
            let _ = this.update(cx, |this, cx| this.choose(value, cx));
        })
        .into_any_element()
    }

    fn identity(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let factors = self.factors();
        let needs_factor = factors.as_ref().is_some_and(Factors::needs_factor);
        let this = cx.weak_entity();
        pane()
            .child(
                div().child(Text::new(
                    "tfc-confirm-lede".into(),
                    if needs_factor {
                        m::settings_ceremony_twofa_confirm_lede_factor()
                    } else {
                        m::settings_ceremony_twofa_confirm_lede()
                    }
                    .into(),
                )),
            )
            .child(
                FieldLabel::new(m::settings_ceremony_twofa_password())
                    .theme(theme)
                    .control(self.password.clone()),
            )
            .when_some(
                factors.clone().filter(Factors::needs_code),
                |el, factors| {
                    let label = match self.mode {
                        Mode::Totp => m::settings_ceremony_twofa_authenticator_code(),
                        Mode::Backup => m::settings_ceremony_twofa_backup_code(),
                    };
                    el.child(
                        FieldLabel::new(label).theme(theme).control(
                            TextField::new("tfc-proof", &self.proof_code)
                                .mono()
                                .label(label)
                                .disabled(self.busy)
                                .theme(theme),
                        ),
                    )
                    .when(factors.totp && factors.backup, |el| {
                        let toggle = this.clone();
                        el.child(
                            div().child(
                                Button::new("tfc-mode")
                                    .ghost()
                                    .size(Size::Sm)
                                    .label(match self.mode {
                                        Mode::Totp => m::settings_ceremony_twofa_use_backup(),
                                        Mode::Backup => {
                                            m::settings_ceremony_twofa_use_authenticator()
                                        }
                                    })
                                    .disabled(self.busy)
                                    .theme(theme)
                                    .on_click(move |_, window, cx| {
                                        let _ = toggle.update(cx, |this, cx| {
                                            this.mode = match this.mode {
                                                Mode::Totp => Mode::Backup,
                                                Mode::Backup => Mode::Totp,
                                            };
                                            this.confirm_error = None;
                                            this.proof_code.update(cx, |s, cx| {
                                                s.set_value("", window, cx);
                                                s.focus(window, cx);
                                            });
                                            cx.notify();
                                        });
                                    }),
                            ),
                        )
                    })
                },
            )
            .when(
                factors.as_ref().is_some_and(|f| f.key) && keys_supported(),
                |el| {
                    let key = this.clone();
                    el.child(
                        div().child(
                            Button::new("tfc-use-key")
                                .ghost()
                                .size(Size::Sm)
                                .icon(IconName::Fingerprint)
                                .label(m::settings_ceremony_twofa_use_security_key())
                                .disabled(!self.can_use_key(cx))
                                .theme(theme)
                                .on_click(move |_, window, cx| {
                                    let _ = key.update(cx, |this, cx| {
                                        this.confirm_with(ProofSource::Key, window, cx)
                                    });
                                }),
                        ),
                    )
                },
            )
            .when(self.passkey, |el| {
                let passkey = this.clone();
                el.child(
                    div().child(
                        Button::new("tfc-use-passkey")
                            .tonal()
                            .size(Size::Sm)
                            .icon(IconName::Passkey)
                            .label(m::auth_passkey_use())
                            .disabled(self.busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = passkey.update(cx, |this, cx| {
                                    this.confirm_with(ProofSource::Passkey, window, cx)
                                });
                            }),
                    ),
                )
            })
            .when(
                factors.as_ref().is_some_and(|f| {
                    !self.passkey
                        && f.needs_factor()
                        && !f.needs_code()
                        && !(f.key && keys_supported())
                }),
                |el| {
                    el.child(
                        StatusLine::new("tfc-no-method")
                            .tone(Tone::Hint)
                            .text(m::settings_ceremony_twofa_confirm_no_method())
                            .theme(theme),
                    )
                },
            )
            .children(
                self.confirm_error
                    .map(|text| error_line("tfc-confirm-error", text, theme)),
            )
            .into_any_element()
    }

    fn copy_secret(&self, cx: &mut Context<Self>) {
        if let Some(qr) = &self.qr {
            let secret = qr.secret.clone();
            crate::secure::copy_secret(&secret, cx);
        }
    }

    fn totp_pane(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let mut body = pane();
        if let Some(qr) = &self.qr {
            body = body
                .child(
                    div()
                        .flex()
                        .gap(px(18.0))
                        .items_center()
                        .child(
                            div()
                                .flex_none()
                                .p(px(8.0))
                                .face(Face::new(gpui_kit::white()))
                                .child(img(qr.image.clone()).size(px(160.0))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(div().child(Text::new(
                                    "tfc-scan-instruct".into(),
                                    m::settings_ceremony_twofa_scan_instruct().into(),
                                )))
                                .when(!qr.secret.is_empty(), |el| {
                                    let copy = this.clone();
                                    el.child(
                                        div()
                                            .code(13.0)
                                            .text_color(theme.color(ColorToken::FgStrong))
                                            .child(Text::new(
                                                "tfc-secret".into(),
                                                SharedString::from(secret_groups(&qr.secret)),
                                            )),
                                    )
                                    .child(
                                        div().child(
                                            Button::new("tfc-secret-copy")
                                                .variant(Variant::Neutral)
                                                .size(Size::Sm)
                                                .icon(IconName::Copy)
                                                .label(m::common_copy())
                                                .theme(theme)
                                                .on_click(move |_, _, cx| {
                                                    let _ = copy.update(cx, |this, cx| {
                                                        this.copy_secret(cx)
                                                    });
                                                }),
                                        ),
                                    )
                                }),
                        ),
                )
                .child(
                    FieldLabel::new(m::settings_ceremony_twofa_code_label())
                        .theme(theme)
                        .control(
                            CodeCells::new(
                                "tfc-totp",
                                &self.totp,
                                m::settings_ceremony_twofa_code_label(),
                            )
                            .invalid(self.setup_error.is_some())
                            .disabled(self.busy)
                            .theme(theme),
                        ),
                );
        } else if self.setup_error.is_none() {
            body = body.child(
                thelemail_ui::load_state::LoadState::loading(
                    "tfc-totp-loading",
                    m::settings_ceremony_twofa_preparing(),
                )
                .rows(2)
                .theme(theme),
            );
        }
        body.children(
            self.setup_error
                .map(|text| error_line("tfc-setup-error", text, theme)),
        )
        .into_any_element()
    }

    fn body(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        match self.step {
            Step::Method => pane()
                .child(div().child(Text::new(
                    "tfc-lede".into(),
                    m::settings_ceremony_twofa_lede().into(),
                )))
                .child(self.tiles(theme, cx))
                .into_any_element(),
            Step::Setup if !self.unlocked() => self.identity(theme, cx),
            Step::Setup => match self.method {
                Method::Totp => self.totp_pane(theme, cx),
                Method::Device | Method::Key => self.key_pane(theme, cx),
            },
            Step::Backup => {
                let (registered, instruct) = match self.method {
                    Method::Totp => (None, m::settings_ceremony_twofa_backup_instruct_totp()),
                    Method::Key => (
                        Some(m::settings_ceremony_twofa_key_registered()),
                        m::settings_ceremony_twofa_backup_instruct_key(),
                    ),
                    Method::Device => (
                        Some(m::settings_ceremony_twofa_device_registered()),
                        m::settings_ceremony_twofa_backup_instruct_device(),
                    ),
                };
                pane()
                    .child(
                        div()
                            .children(
                                registered
                                    .map(|rich| Spans::new(&rich).text("tfc-registered", &theme)),
                            )
                            .child(Text::new("tfc-backup-instruct".into(), instruct.into())),
                    )
                    .children(self.codes.clone())
                    .into_any_element()
            }
            Step::Done => {
                let (title, desc) = match self.method {
                    Method::Totp => (
                        m::settings_ceremony_twofa_on_totp(),
                        m::settings_ceremony_twofa_done_desc_totp(),
                    ),
                    Method::Key => (
                        m::settings_ceremony_twofa_on_key(),
                        m::settings_ceremony_twofa_done_desc_key(),
                    ),
                    Method::Device => (
                        m::settings_ceremony_twofa_on_device(),
                        m::settings_ceremony_twofa_done_desc_device(),
                    ),
                };
                done_screen(IconName::Privacy, title, desc, theme).into_any_element()
            }
        }
    }

    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let back = {
            let this = this.clone();
            let (label, icon) = if self.initial.is_some() {
                (m::common_cancel(), None)
            } else {
                (m::common_back(), Some(IconName::Back))
            };
            let mut button = Button::new("tfc-back")
                .variant(Variant::Neutral)
                .label(label)
                .disabled(self.busy)
                .theme(theme);
            if let Some(icon) = icon {
                button = button.icon(icon);
            }
            button.on_click(move |_, _, cx| {
                let _ = this.update(cx, |this, cx| this.back(cx));
            })
        };
        let primary = |id: &'static str, label: &'static str, enabled: bool| {
            Button::new(id)
                .primary()
                .label(label)
                .disabled(!enabled)
                .theme(theme)
        };
        match self.step {
            Step::Method => {
                let cancel = this.clone();
                let go = this.clone();
                vec![
                    Button::new("tfc-cancel")
                        .variant(Variant::Neutral)
                        .label(m::common_cancel())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let _ = cancel.update(cx, |_, cx| cx.emit(CeremonyEvent::Closed));
                        })
                        .into_any_element(),
                    primary("tfc-continue", m::common_continue(), !self.busy)
                        .trailing(IconName::Right)
                        .on_click(move |_, window, cx| {
                            let _ = go.update(cx, |this, cx| this.begin(window, cx));
                        })
                        .into_any_element(),
                ]
            }
            Step::Setup if !self.unlocked() => {
                let go = this.clone();
                vec![
                    back.into_any_element(),
                    primary(
                        "tfc-confirm",
                        if self.busy {
                            m::settings_ceremony_twofa_confirming()
                        } else {
                            m::settings_ceremony_twofa_confirm()
                        },
                        self.can_confirm(cx),
                    )
                    .trailing(IconName::Right)
                    .on_click(move |_, window, cx| {
                        let _ = go.update(cx, |this, cx| this.confirm_identity(window, cx));
                    })
                    .into_any_element(),
                ]
            }
            Step::Setup => {
                let mut out = vec![back.into_any_element()];
                if self.method == Method::Totp {
                    let go = this.clone();
                    let ready = self.qr.is_some()
                        && self.totp.read(cx).value(cx).len() == TOTP_LENGTH
                        && !self.busy;
                    out.push(
                        primary(
                            "tfc-verify",
                            if self.busy {
                                m::settings_ceremony_twofa_verifying()
                            } else {
                                m::settings_ceremony_twofa_verify()
                            },
                            ready,
                        )
                        .trailing(IconName::Right)
                        .on_click(move |_, window, cx| {
                            let _ = go.update(cx, |this, cx| this.activate_totp(window, cx));
                        })
                        .into_any_element(),
                    );
                }
                out
            }
            Step::Backup => {
                let done = this.clone();
                vec![
                    primary(
                        "tfc-saved",
                        m::settings_ceremony_twofa_saved_them(),
                        self.codes_saved(cx),
                    )
                    .trailing(IconName::Check)
                    .on_click(move |_, _, cx| {
                        let _ = done.update(cx, |this, cx| {
                            this.step = Step::Done;
                            cx.notify();
                        });
                    })
                    .into_any_element(),
                ]
            }
            Step::Done => {
                let done = this.clone();
                vec![
                    primary("tfc-done", m::common_done(), true)
                        .on_click(move |_, _, cx| {
                            let _ = done.update(cx, |this, cx| this.finish(cx));
                        })
                        .into_any_element(),
                ]
            }
        }
    }
}

impl Render for TwoFactorCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let body = self.body(theme, cx);
        let footer = self.footer(theme, cx);
        let this = cx.weak_entity();
        let close = this.clone();
        let mut dialog = shell(
            "twofa-ceremony",
            IconName::Privacy,
            m::settings_ceremony_twofa_eyebrow(),
            m::settings_ceremony_twofa_title(),
            Some((
                vec![
                    m::settings_ceremony_twofa_step_method(),
                    m::settings_ceremony_twofa_step_verify(),
                    m::settings_ceremony_twofa_step_backup(),
                    m::settings_ceremony_twofa_step_done(),
                ],
                self.step_index(),
            )),
            theme,
        )
        .child(body)
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.request_close(cx));
        });
        for item in footer {
            dialog = dialog.footer(item);
        }
        let stay = this.clone();
        let leave = this.clone();
        div().child(dialog).when(self.leaving, |el| {
            el.child(leave_confirm(
                "tfc-leave",
                m::settings_secret_leave_twofa_codes(),
                theme,
                move |_, cx| {
                    let _ = stay.update(cx, |this, cx| {
                        this.leaving = false;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = leave.update(cx, |this, cx| this.finish(cx));
                },
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manual_secret_reads_in_groups_of_four() {
        assert_eq!(secret_groups("JBSWY3DPEHPK3PXP"), "JBSW Y3DP EHPK 3PXP");
        assert_eq!(secret_groups("ABCDEF"), "ABCD EF");
        assert_eq!(secret_groups(""), "");
    }
}
