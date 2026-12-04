use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, Image, ImageFormat, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Window, div, img, px,
};
use thelemail_core::api::ApiError;
use thelemail_core::api::ErrorCode;
use thelemail_core::api::twofactor::{self, EnrollAction, Proof, Status};
use thelemail_core::security;
use thelemail_i18n::m;
use thelemail_ui::auth::{CodeCells, CodeEvent, CodeState};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{OptionTiles, Tile};
use thelemail_ui::feedback::{Status as StatusLine, Tone};
use thelemail_ui::field::{FieldLabel, PasswordField, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_MD};
use zeroize::Zeroizing;

use super::Method;
use super::codes::{Codes, leave_confirm};
use super::keys_supported;
use crate::reauth::{Factors, Mode, code_ready, error_text, normalize_code};
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, done_screen, error_line, pane, shell};
use crate::settings::task;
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

struct Qr {
    image: Arc<Image>,
    secret: Zeroizing<String>,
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
    grant: Option<(EnrollAction, Zeroizing<String>)>,
    qr: Option<Qr>,
    totp: Entity<CodeState>,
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
            grant: None,
            qr: None,
            totp,
            codes: None,
            busy: false,
            confirm_error: None,
            setup_error: None,
            leaving: false,
            _subscriptions: subscriptions,
        };
        this.load_status(cx);
        if this.step == Step::Setup {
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

    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.setup_error = None;
        self.step = Step::Setup;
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
        if self.step != Step::Setup || self.unlocked() || !self.can_confirm(cx) {
            return;
        }
        let Some(factors) = self.factors() else {
            return;
        };
        let code = Zeroizing::new(self.proof_code.read(cx).value().to_string());
        let proof = factors.needs_factor().then(|| match self.mode {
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
            async move { security::enroll_grant(&core, &account_id, &password, action, proof).await },
            move |this, result, window, cx| {
                this.busy = false;
                this.password.update(cx, |f, cx| f.set_disabled(false, cx));
                match result {
                    Ok(grant) => {
                        this.grant = Some((action, grant));
                        let state = this.password.read(cx).state().clone();
                        state.update(cx, |s, cx| s.set_value("", window, cx));
                        this.proof_code.update(cx, |s, cx| s.set_value("", window, cx));
                        if this.method == Method::Totp {
                            this.load_totp(window, cx);
                        }
                    }
                    Err(err) => {
                        tracing::warn!("twofa: step-up failed: {err}");
                        this.confirm_error = Some(error_text(err));
                        if err == thelemail_core::signin::StepUpError::NotVerified {
                            this.proof_code.update(cx, |s, cx| s.set_value("", window, cx));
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
                    IconName::UsbDrive,
                    m::settings_ceremony_twofa_key_title(),
                    m::settings_ceremony_twofa_key_desc(),
                    true,
                    unsupported,
                ),
                tile(
                    "totp",
                    IconName::Mobile,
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
            .child(div().child(if needs_factor {
                m::settings_ceremony_twofa_confirm_lede_factor()
            } else {
                m::settings_ceremony_twofa_confirm_lede()
            }))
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
                factors
                    .as_ref()
                    .is_some_and(|f| f.needs_factor() && !f.needs_code()),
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
                                .rounded(px(RADIUS_MD))
                                .bg(gpui_kit::white())
                                .child(img(qr.image.clone()).size(px(160.0))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .child(div().child(m::settings_ceremony_twofa_scan_instruct()))
                                .when(!qr.secret.is_empty(), |el| {
                                    let copy = this.clone();
                                    el.child(
                                        div()
                                            .font_family(FONT_MONO.name)
                                            .text_size(px(13.0 * FONT_MONO.size_adjust))
                                            .text_color(theme.color(ColorToken::FgStrong))
                                            .child(SharedString::from(secret_groups(&qr.secret))),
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
                .child(div().child(m::settings_ceremony_twofa_lede()))
                .child(self.tiles(theme, cx))
                .into_any_element(),
            Step::Setup if !self.unlocked() => self.identity(theme, cx),
            Step::Setup => match self.method {
                Method::Totp => self.totp_pane(theme, cx),
                Method::Device | Method::Key => pane()
                    .children(
                        self.setup_error
                            .map(|text| error_line("tfc-setup-error", text, theme)),
                    )
                    .into_any_element(),
            },
            Step::Backup => pane()
                .child(div().child(m::settings_ceremony_twofa_backup_instruct_totp()))
                .children(self.codes.clone())
                .into_any_element(),
            Step::Done => done_screen(
                IconName::ShieldCheck,
                m::settings_ceremony_twofa_on_totp(),
                m::settings_ceremony_twofa_done_desc_totp(),
                theme,
            )
            .into_any_element(),
        }
    }

    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let back = {
            let this = this.clone();
            let (label, icon) = if self.initial.is_some() {
                (m::common_cancel(), None)
            } else {
                (m::common_back(), Some(IconName::ArrowLeft))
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
                        .trailing(IconName::ArrowRight)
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
                    .trailing(IconName::ArrowRight)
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
                        .trailing(IconName::ArrowRight)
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
            IconName::ShieldCheck,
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
