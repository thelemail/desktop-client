use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::account::EXPORT_TOOL_URL;
use thelemail_core::api::session;
use thelemail_core::api::twofactor::{self, Proof};
use thelemail_core::deletion::{self, DeletionError};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{Checkbox, Mark};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::field::{FieldLabel, PasswordField, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::Tone as DialogTone;
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::CeremonySteps;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, RADIUS_CONTROL};
use thelemail_ui::zoom::px;
use zeroize::Zeroizing;

use super::{membership, open_url, points};
use crate::reauth::{Factors, Mode, code_ready, normalize_code};
use crate::services::Services;
use crate::settings::addresses::text;
use crate::settings::ceremony::{CeremonyEvent, done_screen, pane, shell};
use crate::settings::security::{date_style, fmt_date};
use crate::webauthn;

const SCHEDULED: usize = 3;

enum Methods {
    Loading,
    Loaded(Factors),
    Failed,
}

fn error_text(err: DeletionError) -> &'static str {
    match err {
        DeletionError::Upgrade => m::settings_ceremony_twofa_err_upgrade(),
        DeletionError::Password => m::settings_ceremony_delete_err_password(),
        DeletionError::NotVerified => m::settings_ceremony_delete_err_not_verified(),
        DeletionError::AlreadyScheduled => m::settings_ceremony_delete_err_already_scheduled(),
        DeletionError::RateLimited => m::settings_ceremony_delete_err_rate_limited(),
        DeletionError::TransferRequired | DeletionError::Network => {
            m::settings_ceremony_delete_err_network()
        }
    }
}

fn any_factor(factors: &Factors) -> bool {
    factors.totp || factors.backup || factors.key
}

fn code_factor(factors: &Factors) -> bool {
    factors.totp || factors.backup
}

pub struct DeleteCeremony {
    account_id: String,
    email: String,
    step: usize,
    acknowledged: bool,
    exported: bool,
    confirm: Entity<InputState>,
    password: Entity<PasswordField>,
    code: Entity<InputState>,
    methods: Methods,
    mode: Mode,
    busy: bool,
    error: Option<SharedString>,
    server_blocked: bool,
    purge_at: String,
    signing_out: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for DeleteCeremony {}

impl DeleteCeremony {
    pub fn new(
        account_id: String,
        email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let confirm = cx.new(|cx| InputState::new(window, cx).placeholder(email.clone()));
        let password = cx.new(|cx| {
            PasswordField::new("delete-password", window, cx)
                .label(m::settings_ceremony_delete_current_password())
                .placeholder(m::settings_ceremony_delete_current_password_placeholder())
        });
        let code = cx.new(|cx| InputState::new(window, cx));
        let password_state = password.read(cx).state().clone();
        let subscriptions = vec![
            cx.subscribe(
                &confirm,
                |_: &mut Self, _, event: &InputEvent, cx: &mut Context<Self>| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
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
                |this, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let raw = state.read(cx).value();
                        let clean = normalize_code(this.mode, &raw);
                        if clean != raw.as_ref() {
                            state.update(cx, |s, cx| s.set_value(clean, window, cx));
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                },
            ),
        ];
        let mut this = Self {
            account_id,
            email,
            step: 0,
            acknowledged: false,
            exported: false,
            confirm,
            password,
            code,
            methods: Methods::Loading,
            mode: Mode::Totp,
            busy: false,
            error: None,
            server_blocked: false,
            purge_at: String::new(),
            signing_out: false,
            _subscriptions: subscriptions,
        };
        this.load_methods(cx);
        this
    }

    fn load_methods(&mut self, cx: &mut Context<Self>) {
        self.methods = Methods::Loading;
        self.error = None;
        let core = cx.global::<Services>().core().clone();
        let id = self.account_id.clone();
        crate::settings::task::run(
            cx,
            async move { session::two_factor_status(core.api(), &id).await },
            |this, result, cx| {
                match result {
                    Ok(status) => {
                        let factors = Factors::of(&status.methods());
                        this.mode = factors.first_mode();
                        this.methods = Methods::Loaded(factors);
                    }
                    Err(err) => {
                        tracing::warn!("delete: could not load sign-in methods: {err}");
                        this.methods = Methods::Failed;
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn blocked(&self, cx: &Context<Self>) -> bool {
        self.server_blocked
            || membership(cx, &self.account_id)
                .data()
                .is_some_and(|ws| ws.deletion_blocked(&self.account_id))
    }

    fn can_continue(&self, cx: &Context<Self>) -> bool {
        !self.email.is_empty()
            && self.acknowledged
            && self.exported
            && self.confirm.read(cx).value().trim() == self.email
    }

    fn password_entered(&self, cx: &Context<Self>) -> bool {
        !self.password.read(cx).state().read(cx).value().is_empty()
    }

    fn can_submit(&self, cx: &Context<Self>) -> bool {
        let Methods::Loaded(factors) = &self.methods else {
            return false;
        };
        let code = self.code.read(cx).value();
        !self.busy
            && self.password_entered(cx)
            && (!any_factor(factors) || (code_factor(factors) && code_ready(self.mode, &code)))
    }

    fn key_ready(&self, cx: &Context<Self>) -> bool {
        matches!(&self.methods, Methods::Loaded(f) if f.key)
            && webauthn::supported()
            && !self.busy
            && self.password_entered(cx)
    }

    fn go(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.error = None;
        if step == 1 {
            self.confirm.update(cx, |s, cx| s.focus(window, cx));
        } else if step == 2 {
            let state = self.password.read(cx).state().clone();
            state.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.step == SCHEDULED {
            self.sign_out(cx);
            return;
        }
        if !self.busy {
            cx.emit(CeremonyEvent::Closed);
        }
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.signing_out {
            return;
        }
        self.signing_out = true;
        cx.notify();
        let gate = crate::gate::gate(cx);
        gate.update(cx, |gate, cx| gate.sign_out(cx));
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != 2 || !self.can_submit(cx) {
            return;
        }
        let Methods::Loaded(factors) = &self.methods else {
            return;
        };
        let code = Zeroizing::new(self.code.read(cx).value().to_string());
        let proof = any_factor(factors).then(|| match self.mode {
            Mode::Totp => Proof::totp(&code),
            Mode::Backup => Proof::backup(&code),
        });
        drop(code);
        self.request(proof, window, cx);
    }

    fn submit_with_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.key_ready(cx) {
            return;
        }
        let anchor = match webauthn::anchor(window) {
            Ok(anchor) => anchor,
            Err(err) => {
                self.error = webauthn::message(&err).map(SharedString::from);
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.error = None;
        self.password.update(cx, |p, cx| p.set_disabled(true, cx));
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let id = self.account_id.clone();
        let password = Zeroizing::new(self.password.read(cx).state().read(cx).value().to_string());
        crate::settings::task::run(
            cx,
            async move {
                let challenge = twofactor::webauthn_proof_init(core.api(), &id)
                    .await
                    .map_err(|err| {
                        tracing::warn!("delete: key proof init failed: {err}");
                        Some(error_text(DeletionError::Network))
                    })?;
                let credential = webauthn::get(&challenge.public_key, anchor)
                    .await
                    .map_err(|err| webauthn::message(&err))?;
                let proof = Proof::webauthn(&challenge.registration_id, credential);
                deletion::request(&core, &id, &password, Some(proof))
                    .await
                    .map_err(|err| match err {
                        DeletionError::TransferRequired => None,
                        err => Some(error_text(err)),
                    })
                    .map(|scheduled| scheduled.purge_at)
            },
            |this, result, cx| {
                this.busy = false;
                this.password.update(cx, |p, cx| p.set_disabled(false, cx));
                match result {
                    Ok(purge_at) => this.scheduled(purge_at, cx),
                    Err(text) => this.error = text.map(SharedString::from),
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn request(&mut self, proof: Option<Proof>, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        self.password.update(cx, |p, cx| p.set_disabled(true, cx));
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let id = self.account_id.clone();
        let password = Zeroizing::new(self.password.read(cx).state().read(cx).value().to_string());
        crate::settings::task::run_in(
            window,
            cx,
            async move {
                let result = deletion::request(&core, &id, &password, proof).await;
                drop(password);
                result
            },
            |this, result, window, cx| {
                this.busy = false;
                this.password.update(cx, |p, cx| p.set_disabled(false, cx));
                match result {
                    Ok(scheduled) => this.scheduled(scheduled.purge_at, cx),
                    Err(DeletionError::TransferRequired) => this.server_blocked = true,
                    Err(err) => {
                        tracing::warn!("delete: request failed: {err}");
                        this.error = Some(error_text(err).into());
                        if err == DeletionError::NotVerified || err == DeletionError::Password {
                            this.code.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn scheduled(&mut self, purge_at: String, cx: &mut Context<Self>) {
        self.purge_at = purge_at;
        self.step = SCHEDULED;
        let id = self.account_id.clone();
        let gate = crate::gate::gate(cx);
        gate.update(cx, |gate, cx| gate.hold_deleted(&id, cx));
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

    fn blocked_pane(&self, theme: Theme) -> AnyElement {
        pane()
            .id("delete-blocked")
            .child(text(13.5, ColorToken::Fg, theme).child(Text::new(
                "lede".into(),
                m::settings_ceremony_delete_workspace_lede().into(),
            )))
            .child(points(
                "points",
                vec![(
                    IconName::Users,
                    m::settings_ceremony_delete_workspace_point().to_owned(),
                )],
                true,
                theme,
            ))
            .into_any_element()
    }

    fn warning(&self, theme: Theme) -> AnyElement {
        pane()
            .id("delete-warning")
            .child(div().child(
                Spans::new(&m::settings_ceremony_delete_lede(&self.email)).text("lede", &theme),
            ))
            .child(points(
                "points",
                vec![
                    (
                        IconName::TrashCan,
                        m::settings_ceremony_delete_point_erased().to_owned(),
                    ),
                    (
                        IconName::Globe,
                        m::settings_ceremony_delete_point_domains().to_owned(),
                    ),
                    (
                        IconName::CalendarClock,
                        m::settings_ceremony_delete_point_signed_out().to_owned(),
                    ),
                ],
                true,
                theme,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(15.0))
                    .py(px(13.0))
                    .rounded(px(RADIUS_CONTROL))
                    .border_1()
                    .border_color(theme.color(ColorToken::Pine500))
                    .bg(theme.color(ColorToken::Pine100))
                    .child(
                        Icon::hidden(IconName::Download)
                            .size(17.0)
                            .color(theme.color(ColorToken::Pine600)),
                    )
                    .child(
                        text(13.0, ColorToken::Fg, theme)
                            .flex_1()
                            .min_w(px(200.0))
                            .child(
                                Spans::new(&m::settings_ceremony_delete_export_nudge())
                                    .text("export-nudge", &theme),
                            ),
                    )
                    .child(
                        Button::new("delete-export")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .label(m::settings_ceremony_delete_export_archive())
                            .trailing(IconName::ArrowUpRightFromSquare)
                            .theme(theme)
                            .on_click(|_, _, _| open_url(EXPORT_TOOL_URL)),
                    ),
            )
            .into_any_element()
    }

    fn confirm_step(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let first = cx.weak_entity();
        let second = cx.weak_entity();
        let label = m::settings_ceremony_delete_type_to_confirm(&self.email);
        pane()
            .child(
                Checkbox::new("delete-ack-destroyed")
                    .checked(self.acknowledged)
                    .label(m::settings_ceremony_delete_ack_destroyed())
                    .theme(theme)
                    .on_change(move |mark, _, cx| {
                        let _ = first.update(cx, |this, cx| {
                            this.acknowledged = mark == Mark::On;
                            cx.notify();
                        });
                    }),
            )
            .child(
                Checkbox::new("delete-ack-exported")
                    .checked(self.exported)
                    .label(m::settings_ceremony_delete_ack_exported())
                    .theme(theme)
                    .on_change(move |mark, _, cx| {
                        let _ = second.update(cx, |this, cx| {
                            this.exported = mark == Mark::On;
                            cx.notify();
                        });
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(Spans::new(&label).styled(&theme)),
                    )
                    .child(
                        TextField::new("delete-confirm", &self.confirm)
                            .mono()
                            .label(label.plain())
                            .theme(theme),
                    ),
            )
            .into_any_element()
    }

    fn verify_step(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let factors = match &self.methods {
            Methods::Loaded(factors) => Some(factors.clone()),
            _ => None,
        };
        let mut body = pane()
            .id("delete-verify")
            .child(text(13.5, ColorToken::Fg, theme).child(Text::new(
                "lede".into(),
                m::settings_ceremony_delete_verify_lede().into(),
            )))
            .child(
                FieldLabel::new(m::settings_ceremony_delete_current_password())
                    .theme(theme)
                    .control(self.password.clone()),
            );
        if let Some(factors) = factors.as_ref().filter(|f| code_factor(f)) {
            let label = match self.mode {
                Mode::Totp => m::settings_ceremony_delete_authenticator_code(),
                Mode::Backup => m::settings_ceremony_delete_backup_code(),
            };
            body = body.child(
                FieldLabel::new(label).theme(theme).control(
                    TextField::new("delete-code", &self.code)
                        .mono()
                        .label(label)
                        .disabled(self.busy)
                        .theme(theme),
                ),
            );
            if factors.totp && factors.backup {
                let toggle = cx.weak_entity();
                body = body.child(
                    div().child(
                        Button::new("delete-mode")
                            .ghost()
                            .size(Size::Sm)
                            .label(match self.mode {
                                Mode::Totp => m::settings_ceremony_delete_use_backup(),
                                Mode::Backup => m::settings_ceremony_delete_use_authenticator(),
                            })
                            .disabled(self.busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = toggle.update(cx, |this, cx| this.toggle_mode(window, cx));
                            }),
                    ),
                );
            }
        }
        if factors.as_ref().is_some_and(|f| f.key) && webauthn::supported() {
            let key = cx.weak_entity();
            body = body.child(
                div().child(
                    Button::new("delete-key")
                        .variant(Variant::Neutral)
                        .size(Size::Sm)
                        .icon(IconName::Fingerprint)
                        .label(m::settings_ceremony_delete_use_security_key())
                        .disabled(!self.key_ready(cx))
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = key.update(cx, |this, cx| this.submit_with_key(window, cx));
                        }),
                ),
            );
        }
        let failed = matches!(self.methods, Methods::Failed);
        let error = if failed && self.error.is_none() {
            Some(SharedString::from(m::settings_ceremony_delete_err_network()))
        } else {
            self.error.clone()
        };
        body = body.child(
            Status::new("delete-status")
                .tone(Tone::Bad)
                .text(error.unwrap_or_default())
                .theme(theme),
        );
        if failed {
            let retry = cx.weak_entity();
            body = body.child(
                div().child(
                    Button::new("delete-retry")
                        .variant(Variant::Neutral)
                        .size(Size::Sm)
                        .label(m::common_retry())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let _ = retry.update(cx, |this, cx| this.load_methods(cx));
                        }),
                ),
            );
        }
        body.into_any_element()
    }
}

impl Render for DeleteCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let blocked = self.step < SCHEDULED && self.blocked(cx);
        let close = cx.weak_entity();
        let dialog = shell(
            "delete-ceremony",
            IconName::CircleExclamation,
            m::settings_ceremony_delete_eyebrow(),
            m::settings_ceremony_delete_title(),
            None,
            theme,
        )
        .tone(DialogTone::Danger)
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        })
        .child(
            div().pb(px(6.0)).child(
                CeremonySteps::new(
                    "delete-ceremony-steps",
                    vec![
                        m::settings_ceremony_delete_step_warning(),
                        m::settings_ceremony_delete_step_confirm(),
                        m::settings_ceremony_delete_step_verify(),
                        m::settings_ceremony_delete_step_scheduled(),
                    ],
                    self.step,
                )
                .danger(true)
                .theme(theme),
            ),
        );
        let this = cx.weak_entity();
        let back = cx.weak_entity();
        if blocked {
            let shut = this.clone();
            return dialog
                .child(self.blocked_pane(theme))
                .footer(
                    Button::new("delete-blocked-close")
                        .variant(Variant::Neutral)
                        .label(m::common_close())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let _ = shut.update(cx, |this, cx| this.close(cx));
                        }),
                )
                .footer(
                    Button::new("delete-blocked-members")
                        .primary()
                        .label(m::settings_ceremony_delete_open_settings())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| this.close(cx));
                        }),
                );
        }
        match self.step {
            0 => {
                let keep = this.clone();
                dialog
                    .child(self.warning(theme))
                    .footer(
                        Button::new("delete-keep")
                            .variant(Variant::Neutral)
                            .label(m::settings_ceremony_delete_keep())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = keep.update(cx, |this, cx| this.close(cx));
                            }),
                    )
                    .footer(
                        Button::new("delete-next-0")
                            .variant(Variant::Danger)
                            .label(m::common_continue())
                            .trailing(IconName::ArrowRight)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.go(1, window, cx));
                            }),
                    )
            }
            1 => {
                let ready = self.can_continue(cx);
                dialog
                    .child(self.confirm_step(theme, cx))
                    .footer(
                        Button::new("delete-back-1")
                            .variant(Variant::Neutral)
                            .icon(IconName::ArrowLeft)
                            .label(m::common_back())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = back.update(cx, |this, cx| this.go(0, window, cx));
                            }),
                    )
                    .footer(
                        Button::new("delete-next-1")
                            .variant(Variant::Danger)
                            .label(m::common_continue())
                            .trailing(IconName::ArrowRight)
                            .disabled(!ready)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.go(2, window, cx));
                            }),
                    )
            }
            2 => {
                let ready = self.can_submit(cx);
                dialog
                    .child(self.verify_step(theme, cx))
                    .footer(
                        Button::new("delete-back-2")
                            .variant(Variant::Neutral)
                            .icon(IconName::ArrowLeft)
                            .label(m::common_back())
                            .disabled(self.busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = back.update(cx, |this, cx| this.go(1, window, cx));
                            }),
                    )
                    .footer(
                        Button::new("delete-submit")
                            .variant(Variant::Danger)
                            .icon(IconName::TrashCan)
                            .label(m::settings_ceremony_delete_submit())
                            .busy(self.busy)
                            .busy_label(m::settings_ceremony_delete_verifying())
                            .disabled(!ready && !self.busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.submit(window, cx));
                            }),
                    )
            }
            _ => {
                let date = fmt_date(Some(&self.purge_at), &date_style(&self.account_id, cx));
                dialog
                    .child(done_screen(
                        IconName::CircleCheck,
                        m::settings_ceremony_delete_done_title(),
                        m::settings_ceremony_delete_done_desc(date),
                        theme,
                    ))
                    .footer(
                        Button::new("delete-sign-out")
                            .primary()
                            .icon(IconName::ArrowRightFromBracket)
                            .label(m::settings_ceremony_delete_sign_out())
                            .busy(self.signing_out)
                            .busy_label(m::settings_ceremony_delete_signing_out())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| this.sign_out(cx));
                            }),
                    )
            }
        }
    }
}
