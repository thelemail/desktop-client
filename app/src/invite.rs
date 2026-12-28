use std::sync::Arc;
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Task, Text, Window, div, relative,
};
use thelemail_core::api::workspaces::{self, InviteKind, InvitePreview};
use thelemail_core::api::{ApiError, ErrorCode};
use thelemail_core::members::{self, rules};
use thelemail_core::password::{self, Confirmation, Requirements};
use thelemail_core::register::{self, Created, NewAccount, Proofs, RegisterError, Stage, Via};
use thelemail_i18n::m;
use thelemail_ui::auth::{
    AuthStep, Gate, PasswordChecks, StepPills, StepWidth, WorkSteps, link_row,
};
use thelemail_ui::avatar::{Avatar, sender};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::Checkbox;
use thelemail_ui::feedback::{Fine, Link, Note, Status, Tone};
use thelemail_ui::field::{FieldLabel, FieldSize, PasswordField, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::rich::Spans;
use thelemail_ui::state::Latest;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::gate::gate;
use crate::nav::navigator;
use crate::recover::strength_label;
use crate::router::{Entry, Route};
use crate::services::Services;

const MIN_NAME: usize = 2;
const MAX_NAME: usize = 64;
const AVATAR: f32 = 40.0;
const TERM_FONT: f32 = 13.5;
const TERM_ICON: f32 = 16.0;
const ROW_FONT: f32 = 14.0;

enum Preview {
    Loading,
    Unavailable(SharedString),
    Unreachable,
    Ready(InvitePreview),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Account,
    Password,
    Working,
    Done,
}

impl Step {
    fn view(self) -> &'static str {
        match self {
            Step::Account => "account",
            Step::Password => "password",
            Step::Working => "working",
            Step::Done => "done",
        }
    }
}

enum Standing {
    Ready { account_id: String, slot: u8 },
    Locked { slot: u8 },
    Elsewhere,
    Nobody,
}

pub struct InvitePage {
    token: String,
    preview: Preview,
    step: Step,
    name: Entity<InputState>,
    password: Entity<PasswordField>,
    confirm: Entity<PasswordField>,
    terms: bool,
    submitting: bool,
    stage: usize,
    error: Option<SharedString>,
    landing: Option<u8>,
    joining: bool,
    joined: Option<u8>,
    join_error: Option<SharedString>,
    proofs: Arc<Proofs>,
    attempt: Latest,
    cancel: Option<watch::Sender<bool>>,
    _load: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(token: String, window: &mut Window, cx: &mut App) -> Entity<InvitePage> {
    cx.new(|cx| InvitePage::new(token, window, cx))
}

fn preview_error(err: &ApiError) -> Preview {
    if err.code() == Some(&ErrorCode::InviteNotAcceptable) {
        return Preview::Unavailable(m::auth_invite_no_longer_valid().into());
    }
    match err {
        ApiError::Request => Preview::Unavailable(m::auth_invite_no_longer_valid().into()),
        _ if err
            .status()
            .is_some_and(|s| (400..500).contains(&s) && s != 429) =>
        {
            Preview::Unavailable(m::auth_invite_unavailable_body().into())
        }
        _ => Preview::Unreachable,
    }
}

impl InvitePage {
    fn new(token: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder(m::auth_invite_name_placeholder()));
        let password = cx.new(|cx| {
            PasswordField::new("invite-password", window, cx)
                .size(FieldSize::Lg)
                .label(m::common_password())
        });
        let confirm = cx.new(|cx| {
            PasswordField::new("invite-confirm", window, cx)
                .size(FieldSize::Lg)
                .label(m::auth_register_confirm_label())
        });
        crate::language::follow(&name, window, cx, |n, window, cx| {
            n.set_placeholder(m::auth_invite_name_placeholder(), window, cx)
        });
        crate::language::follow(&password, window, cx, |p, _, cx| {
            p.set_label(m::common_password(), cx)
        });
        crate::language::follow(&confirm, window, cx, |p, _, cx| {
            p.set_label(m::auth_register_confirm_label(), cx)
        });
        let mut subscriptions = vec![cx.subscribe_in(
            &name,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let raw = state.read(cx).value().to_string();
                    if raw.chars().count() > MAX_NAME {
                        let cut: String = raw.chars().take(MAX_NAME).collect();
                        state.update(cx, |s, cx| s.set_value(cut, window, cx));
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.open_password(window, cx),
                _ => {}
            },
        )];
        for field in [&password, &confirm] {
            let input = field.read(cx).state().clone();
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.password_edited(cx),
                    InputEvent::PressEnter { .. } => this.create(window, cx),
                    _ => {}
                },
            ));
        }
        let mut page = Self {
            token,
            preview: Preview::Loading,
            step: Step::Account,
            name,
            password,
            confirm,
            terms: false,
            submitting: false,
            stage: 0,
            error: None,
            landing: None,
            joining: false,
            joined: None,
            join_error: None,
            proofs: Arc::new(Proofs::default()),
            attempt: Latest::new(),
            cancel: None,
            _load: None,
            _subscriptions: subscriptions,
        };
        page._load = Some(page.load(window, cx));
        page
    }

    pub fn is_for(&self, token: &str) -> bool {
        self.token == token
    }

    fn load(&self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let token = self.token.clone();
        cx.spawn_in(window, async move |this, cx| {
            let usable = thelemail_core::links::usable(&token);
            let result = if usable {
                runtime
                    .spawn(async move { workspaces::preview_invite(core.api(), &token).await })
                    .await
                    .unwrap_or(Err(ApiError::Network))
            } else {
                Err(ApiError::Request)
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.preview = match result {
                    Ok(preview)
                        if matches!(preview.kind, InviteKind::Join | InviteKind::Provision) =>
                    {
                        Preview::Ready(preview)
                    }
                    Ok(_) => Preview::Unavailable(m::auth_invite_no_longer_valid().into()),
                    Err(err) => preview_error(&err),
                };
                if matches!(&this.preview, Preview::Ready(p) if p.kind == InviteKind::Provision) {
                    this.name.update(cx, |s, cx| s.focus(window, cx));
                }
                cx.notify();
            });
        })
    }

    fn redirect(&self) -> String {
        format!("/invite/{}", self.token)
    }

    fn standing(&self, email: &str, cx: &App) -> Standing {
        let core = cx.global::<Services>().core();
        let records = core.accounts().list();
        let Some(record) = records.iter().find(|r| r.email.eq_ignore_ascii_case(email)) else {
            return if records.is_empty() {
                Standing::Nobody
            } else {
                Standing::Elsewhere
            };
        };
        let unlocked = core
            .keystore()
            .status()
            .accounts
            .iter()
            .any(|a| a.account_id == record.account_id && a.unlocked);
        if unlocked && !core.auth().is_lost(&record.account_id) {
            Standing::Ready {
                account_id: record.account_id.clone(),
                slot: record.slot,
            }
        } else {
            Standing::Locked { slot: record.slot }
        }
    }

    fn signed_in_email(&self, cx: &App) -> Option<String> {
        let active = gate(cx).read(cx).active()?.to_owned();
        cx.global::<Services>()
            .core()
            .accounts()
            .list()
            .into_iter()
            .find(|r| r.account_id == active)
            .map(|r| r.email)
    }

    fn sign_in(&self, entry: Entry, cx: &mut App) {
        navigator(cx).update(cx, |nav, cx| nav.push(Route::login(entry), cx));
    }

    fn join(
        &mut self,
        account_id: String,
        slot: u8,
        inviter: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.joining {
            return;
        }
        self.joining = true;
        self.join_error = None;
        cx.notify();
        let attempt = self.attempt.begin();
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let token = self.token.clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let result = members::accept_invite(&core, &account_id, &token).await;
            let _ = done_tx.send(result).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = done_rx.recv().await.unwrap_or(Err(ApiError::Network));
            let _ = this.update(cx, |this, cx| {
                if !this.attempt.is_current(attempt) {
                    return;
                }
                this.joining = false;
                match result {
                    Ok(()) => this.joined = Some(slot),
                    Err(err) => {
                        tracing::warn!("invite: accept failed: {err}");
                        this.join_error = Some(rules::accept_invite_error(&err, &inviter).into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn full_name(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn name_ready(&self, cx: &App) -> bool {
        self.full_name(cx).chars().count() >= MIN_NAME
    }

    fn open_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Preview::Ready(preview) = &self.preview else {
            return;
        };
        if self.step != Step::Account || !self.name_ready(cx) {
            return;
        }
        let email = preview.invitee_email.clone();
        self.step = Step::Password;
        self.error = None;
        let runtime = cx.global::<Services>().runtime().clone();
        let core = cx.global::<Services>().core().clone();
        self.proofs.prepare(&runtime, &core, &email);
        let input = self.password.read(cx).state().clone();
        input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        self.step = Step::Account;
        self.error = None;
        self.name.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn password_value(field: &Entity<PasswordField>, cx: &App) -> Zeroizing<String> {
        Zeroizing::new(field.read(cx).state().read(cx).value().to_string())
    }

    fn password_edited(&mut self, cx: &mut Context<Self>) {
        let password = Self::password_value(&self.password, cx);
        let confirm = Self::password_value(&self.confirm, cx);
        let bad = password::confirmation(&password, &confirm) == Confirmation::Mismatch;
        self.error = None;
        self.confirm.update(cx, |f, cx| f.set_invalid(bad, cx));
        cx.notify();
    }

    fn password_ready(&self, cx: &App) -> bool {
        let password = Self::password_value(&self.password, cx);
        let confirm = Self::password_value(&self.confirm, cx);
        Requirements::of(&password).all_met()
            && password::confirmation(&password, &confirm) == Confirmation::Matches
    }

    fn set_fields_disabled(&self, disabled: bool, cx: &mut Context<Self>) {
        for field in [&self.password, &self.confirm] {
            field.update(cx, |f, cx| f.set_disabled(disabled, cx));
        }
    }

    fn clear_passwords(&self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.password, &self.confirm] {
            let state = field.read(cx).state().clone();
            state.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Preview::Ready(preview) = &self.preview else {
            return;
        };
        if self.step != Step::Password
            || self.submitting
            || !self.terms
            || !self.password_ready(cx)
            || !self.name_ready(cx)
        {
            return;
        }
        let account = NewAccount {
            email: preview.invitee_email.clone(),
            full_name: self.full_name(cx),
            password: Self::password_value(&self.password, cx),
            plan: None,
            remember: false,
        };
        self.submitting = true;
        self.error = None;
        self.stage = 0;
        self.step = Step::Working;
        self.set_fields_disabled(true, cx);
        cx.notify();
        let attempt = self.attempt.begin();
        let (cancel, cancelled) = watch::channel(false);
        self.cancel = Some(cancel);
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let proofs = self.proofs.clone();
        let token = self.token.clone();
        let (stage_tx, stage_rx) = async_channel::unbounded::<Stage>();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let on_stage = move |stage: Stage| {
                let _ = stage_tx.try_send(stage);
            };
            let result = register::create(
                &core,
                &proofs,
                &account,
                Via::Invite { token: &token },
                cancelled,
                &on_stage,
            )
            .await;
            drop(account);
            let _ = done_tx.send(result).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(stage) = stage_rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    if this.attempt.is_current(attempt) {
                        this.stage = match stage {
                            Stage::Keys => 0,
                            Stage::Account => 1,
                            Stage::Opening => 2,
                        };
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
            let Ok(result) = done_rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.attempt.is_current(attempt) {
                    this.cancel = None;
                    this.created(result, window, cx);
                }
            });
        })
        .detach();
    }

    fn created(
        &mut self,
        result: Result<Created, RegisterError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submitting = false;
        match result {
            Ok(Created::SignedIn(signed)) => {
                self.clear_passwords(window, cx);
                self.landing = Some(signed.slot);
                self.step = Step::Done;
                let id = signed.account_id.clone();
                gate(cx).update(cx, |gate, cx| gate.signed_in(&id, cx));
            }
            Ok(Created::SignIn) => {
                self.clear_passwords(window, cx);
                self.step = Step::Done;
            }
            Err(RegisterError::Cancelled) => {}
            Err(err) => {
                tracing::warn!("invite: create failed: {err}");
                self.set_fields_disabled(false, cx);
                self.error = Some(match err {
                    RegisterError::InviteUnavailable => m::auth_invite_unavailable_body().into(),
                    RegisterError::Paused => m::desktop_policy_keys_paused().into(),
                    RegisterError::KeysFailed => m::auth_register_keys_failed().into(),
                    RegisterError::Busy => m::auth_register_busy_error().into(),
                    RegisterError::Refused(message) if !message.is_empty() => message.into(),
                    _ => m::auth_register_failed().into(),
                });
                self.step = Step::Password;
            }
        }
        cx.notify();
    }

    fn stop(&mut self) {
        self.attempt.invalidate();
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(true);
        }
    }
}

impl Drop for InvitePage {
    fn drop(&mut self) {
        self.stop();
        self.proofs.clear();
    }
}

fn inviter_row(preview: &InvitePreview, theme: Theme) -> impl IntoElement {
    let inviter = inviter_name(preview);
    let who = sender(preview.inviter_display_name.trim(), "", None);
    div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .p(px(12.0))
        .face(Face::new(theme.color(ColorToken::BgSunken)))
        .font_family(FONT_SANS.name)
        .child(
            Avatar::of("invite-inviter", &who)
                .size(AVATAR)
                .tones(ColorToken::Pine100, ColorToken::Pine700)
                .theme(theme),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(ROW_FONT * FONT_SANS.size_adjust))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.color(ColorToken::FgStrong))
                        .child(Text::new(
                            "invited-you".into(),
                            m::auth_invite_invited_you(&inviter).into(),
                        )),
                )
                .child(
                    div()
                        .text_size(px(13.0 * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(
                            Spans::new(&m::auth_invite_to_join(&preview.workspace_name))
                                .text("to-join", &theme),
                        ),
                ),
        )
}

fn inviter_name(preview: &InvitePreview) -> String {
    let name = preview.inviter_display_name.trim();
    if name.is_empty() {
        m::auth_family_invite_someone().to_owned()
    } else {
        name.to_owned()
    }
}

fn term(
    index: usize,
    icon: IconName,
    text: String,
    caveat: bool,
    theme: Theme,
) -> impl IntoElement {
    let (fg, tint) = if caveat {
        (ColorToken::FgMuted, ColorToken::FgFaint)
    } else {
        (ColorToken::Fg, ColorToken::Primary)
    };
    div()
        .flex()
        .items_start()
        .gap(px(10.0))
        .font_family(FONT_SANS.name)
        .text_size(px(TERM_FONT * FONT_SANS.size_adjust))
        .line_height(relative(1.5))
        .text_color(theme.color(fg))
        .child(
            div()
                .flex_none()
                .mt(px(2.0))
                .child(Icon::hidden(icon).size(TERM_ICON).color(tint)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Text::new(("term", index).into(), text.into())),
        )
}

impl InvitePage {
    fn loading_card(&self, theme: Theme) -> AnyElement {
        AuthStep::new("invite-verifying", m::auth_invite_verifying_title())
            .gate(Gate::Closed)
            .theme(theme)
            .into_any_element()
    }

    fn unavailable_card(&self, reason: &SharedString, theme: Theme) -> AnyElement {
        AuthStep::new("invite-unavailable", m::auth_invite_unavailable_title())
            .gate(Gate::Closed)
            .lede(reason.clone())
            .theme(theme)
            .child(
                Button::new("invite-go-sign-in")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::auth_invite_go_to_sign_in())
                    .theme(theme)
                    .on_click(|_, _, cx| {
                        navigator(cx).update(cx, |nav, cx| nav.reset(Route::chooser(), cx));
                    }),
            )
            .into_any_element()
    }

    fn unreachable_card(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        AuthStep::new("invite-unreachable", m::mail_send_err_network_title())
            .gate(Gate::Closed)
            .lede(m::settings_ceremony_delete_err_network())
            .theme(theme)
            .child(
                Button::new("invite-retry")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::common_retry())
                    .theme(theme)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.preview = Preview::Loading;
                        this._load = Some(this.load(window, cx));
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn join_card(
        &self,
        preview: &InvitePreview,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let workspace = preview.workspace_name.clone();
        if let Some(slot) = self.joined {
            return AuthStep::new(
                "invite-joined",
                m::auth_family_invite_joined_title(&workspace),
            )
            .lede(m::auth_family_invite_joined_body())
            .theme(theme)
            .child(
                Button::new("invite-open")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::auth_family_invite_open())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        navigator(cx).update(cx, |nav, cx| nav.reset(Route::inbox(slot), cx));
                    }),
            )
            .into_any_element();
        }
        let email = preview.invitee_email.clone();
        let inviter = inviter_name(preview);
        let redirect = Some(self.redirect());
        match self.standing(&email, cx) {
            Standing::Ready { account_id, slot } => {
                let this = cx.entity().downgrade();
                let join_inviter = inviter.clone();
                let error = self.join_error.clone();
                AuthStep::new("invite-join", m::auth_family_invite_join_title(&workspace))
                    .gate(Gate::Half)
                    .lede(m::auth_family_invite_join_lede(&workspace))
                    .theme(theme)
                    .child(inviter_row(preview, theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .pt(px(18.0))
                            .border_t_1()
                            .border_color(theme.color(ColorToken::Border))
                            .child(term(
                                0,
                                IconName::Tray,
                                m::auth_family_invite_term_keep(&email),
                                false,
                                theme,
                            ))
                            .child(term(
                                1,
                                IconName::CalendarDays,
                                m::auth_family_invite_term_calendar().to_owned(),
                                false,
                                theme,
                            ))
                            .child(term(
                                2,
                                IconName::Wallet,
                                m::auth_family_invite_term_free().to_owned(),
                                false,
                                theme,
                            ))
                            .child(term(
                                3,
                                IconName::Profile,
                                m::auth_family_invite_term_privacy(&inviter),
                                true,
                                theme,
                            ))
                            .child(term(
                                4,
                                IconName::SignOut,
                                m::auth_family_invite_term_dissolve().to_owned(),
                                true,
                                theme,
                            )),
                    )
                    .children(thelemail_ui::motion::unfold(
                        "invite-join-error",
                        error.is_some(),
                        Note::error("invite-join-error-note")
                            .theme(theme)
                            .child(Text::new("text".into(), error.unwrap_or_default())),
                        window,
                        cx,
                    ))
                    .child(
                        Button::new("invite-join-button")
                            .primary()
                            .size(Size::Lg)
                            .block()
                            .label(m::auth_family_invite_join(&workspace))
                            .busy(self.joining)
                            .busy_label(m::auth_family_invite_joining())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let account_id = account_id.clone();
                                let inviter = join_inviter.clone();
                                this.update(cx, |this, cx| {
                                    this.join(account_id, slot, inviter, window, cx)
                                })
                                .ok();
                            }),
                    )
                    .child(
                        link_row(&theme).child(
                            Link::new("invite-not-now", m::auth_family_invite_not_now())
                                .disabled(self.joining)
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    navigator(cx)
                                        .update(cx, |nav, cx| nav.reset(Route::inbox(slot), cx));
                                }),
                        ),
                    )
                    .into_any_element()
            }
            standing => {
                let lede: String = match self.signed_in_email(cx) {
                    Some(current) if !current.eq_ignore_ascii_case(&email) => {
                        m::auth_family_invite_switch_account(&current, &email)
                    }
                    _ => m::auth_family_invite_sign_in_to_accept().to_owned(),
                };
                let (label, entry): (String, Entry) = match standing {
                    Standing::Locked { slot } => (
                        m::auth_family_invite_unlock(&email),
                        Entry {
                            add_account: false,
                            slot: Some(slot),
                            redirect,
                        },
                    ),
                    Standing::Elsewhere => (
                        m::auth_family_invite_add(&email),
                        Entry {
                            add_account: true,
                            slot: None,
                            redirect,
                        },
                    ),
                    _ => (
                        m::auth_family_invite_sign_in().to_owned(),
                        Entry {
                            add_account: false,
                            slot: None,
                            redirect,
                        },
                    ),
                };
                let this = cx.entity().downgrade();
                AuthStep::new(
                    "invite-wrong-account",
                    m::auth_family_invite_wrong_account_title(&email),
                )
                .lede(lede)
                .theme(theme)
                .child(inviter_row(preview, theme))
                .child(
                    Button::new("invite-sign-in")
                        .primary()
                        .size(Size::Lg)
                        .block()
                        .label(label)
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let entry = entry.clone();
                            this.update(cx, |this, cx| this.sign_in(entry, cx)).ok();
                        }),
                )
                .into_any_element()
            }
        }
    }

    fn account_card(
        &self,
        preview: &InvitePreview,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        let signed_in = self.signed_in_email(cx);
        let email_state = preview.invitee_email.clone();
        let locked = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.5 * FONT_SANS.size_adjust))
            .text_color(theme.color(ColorToken::FgMuted))
            .child(
                Icon::hidden(IconName::Secure)
                    .size(13.0)
                    .color(ColorToken::FgMuted),
            )
            .child(Text::new(
                "set-by-admin".into(),
                m::auth_invite_set_by_admin().into(),
            ));
        let email_box = div()
            .flex()
            .items_center()
            .h(px(48.0))
            .px(px(14.0))
            .face(
                Face::new(theme.color(ColorToken::BgSunken)).edge(theme.color(ColorToken::Border)),
            )
            .font_family(thelemail_ui::tokens::FONT_MONO.name)
            .text_size(px(14.0))
            .text_color(theme.color(ColorToken::Fg))
            .child(Text::new("invitee-email".into(), email_state.into()));
        let next = this.clone();
        let sign_in = this.clone();
        let ready = self.name_ready(cx);
        AuthStep::new("invite-account", m::auth_invite_setup_title())
            .gate(Gate::Closed)
            .lede(m::auth_invite_setup_lede())
            .theme(theme)
            .pills(StepPills::new("invite-pills", 3, 0).theme(theme))
            .when_some(signed_in, |card, email| {
                card.child(
                    Note::new("invite-alongside").theme(theme).child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                Spans::new(&m::auth_invite_signed_in_as(&email))
                                    .text("signed-in-as", &theme),
                            )
                            .child(Text::new(
                                "alongside".into(),
                                m::auth_invite_add_alongside().into(),
                            )),
                    ),
                )
            })
            .child(inviter_row(preview, theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::auth_invite_email_label())
                            .aux(locked)
                            .theme(theme)
                            .control(email_box),
                    )
                    .child(Fine::new().theme(theme).child(Text::new(
                        "email-hint".into(),
                        m::auth_invite_email_hint().into(),
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::auth_invite_name_label())
                            .theme(theme)
                            .control(
                                TextField::new("invite-name", &self.name)
                                    .size(FieldSize::Lg)
                                    .label(m::auth_invite_name_label())
                                    .theme(theme),
                            ),
                    )
                    .child(Fine::new().theme(theme).child(Text::new(
                        "name-hint".into(),
                        m::auth_invite_name_hint().into(),
                    ))),
            )
            .child(
                Button::new("invite-account-next")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::common_continue())
                    .trailing(IconName::Right)
                    .disabled(!ready)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        next.update(cx, |this, cx| this.open_password(window, cx))
                            .ok();
                    }),
            )
            .child(link_row(&theme).child(
                Spans::new(&m::auth_register_have_account()).interactive(
                    "invite-have-account",
                    &theme,
                    move |_, _, cx| {
                        let entry = Entry {
                            add_account: true,
                            slot: None,
                            redirect: None,
                        };
                        sign_in.update(cx, |this, cx| this.sign_in(entry, cx)).ok();
                    },
                ),
            ))
            .into_any_element()
    }

    fn password_card(
        &self,
        preview: &InvitePreview,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        let password = Self::password_value(&self.password, cx);
        let confirm = Self::password_value(&self.confirm, cx);
        let requirements = Requirements::of(&password);
        let strength = password::strength(&password);
        let (tone, text): (Tone, SharedString) = if let Some(error) = &self.error {
            (Tone::Bad, error.clone())
        } else {
            match password::confirmation(&password, &confirm) {
                Confirmation::Mismatch => (Tone::Bad, m::auth_register_passwords_mismatch().into()),
                Confirmation::Matches => (Tone::Ok, m::auth_register_passwords_match().into()),
                Confirmation::Empty | Confirmation::Typing => {
                    (Tone::Hint, m::auth_s_confirm_hint().into())
                }
            }
        };
        let terms = {
            let this = this.clone();
            Checkbox::new("invite-terms")
                .checked(self.terms)
                .label_content(
                    m::auth_payment_accept_terms().plain(),
                    Spans::new(&m::auth_payment_accept_terms()).interactive(
                        "invite-terms-text",
                        &theme,
                        |tag, _, cx| crate::register::open_legal(tag, cx),
                    ),
                )
                .disabled(self.submitting)
                .theme(theme)
                .on_change(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        this.terms = !this.terms;
                        cx.notify();
                    })
                    .ok();
                })
        };
        let ready = self.terms && self.password_ready(cx);
        let back = this.clone();
        let submit = this.clone();
        AuthStep::new("invite-password", m::auth_register_password_title())
            .gate(Gate::Ajar)
            .lede_content(
                Spans::new(&m::auth_register_password_securing(&preview.invitee_email))
                    .text("lede", &theme),
            )
            .theme(theme)
            .pills(StepPills::new("invite-pills", 3, 1).theme(theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        FieldLabel::new(m::common_password())
                            .theme(theme)
                            .control(self.password.clone()),
                    )
                    .child(
                        PasswordChecks::new(
                            "invite-checks",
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
                        FieldLabel::new(m::auth_register_confirm_label())
                            .theme(theme)
                            .control(self.confirm.clone()),
                    )
                    .child(
                        Status::new("invite-confirm-status")
                            .tone(tone)
                            .text(text)
                            .theme(theme),
                    ),
            )
            .child(terms)
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        Button::new("invite-back")
                            .variant(Variant::Neutral)
                            .size(Size::Lg)
                            .icon(IconName::Back)
                            .accessibility_label(m::common_back())
                            .disabled(self.submitting)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                back.update(cx, |this, cx| this.back(window, cx)).ok();
                            }),
                    )
                    .child(
                        div().flex_1().child(
                            Button::new("invite-create")
                                .primary()
                                .size(Size::Lg)
                                .block()
                                .label(m::auth_invite_create_account())
                                .busy(self.submitting)
                                .busy_label(m::auth_invite_setting_up())
                                .disabled(!ready)
                                .theme(theme)
                                .on_click(move |_, window, cx| {
                                    submit.update(cx, |this, cx| this.create(window, cx)).ok();
                                }),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn working_card(&self, preview: &InvitePreview, theme: Theme) -> AnyElement {
        let lines: Vec<SharedString> = vec![
            m::auth_s_work_keys().into(),
            m::auth_s_work_account().into(),
            m::auth_s_work_open().into(),
        ];
        AuthStep::new("invite-working", m::auth_invite_setting_up())
            .width(StepWidth::Narrow)
            .gate(Gate::Half)
            .lede_content(
                Spans::new(&m::auth_register_password_securing(&preview.invitee_email))
                    .text("lede", &theme),
            )
            .theme(theme)
            .pills(StepPills::new("invite-pills", 3, 2).theme(theme))
            .child(WorkSteps::new("invite-work", lines, self.stage).theme(theme))
            .child(
                Fine::new()
                    .theme(theme)
                    .child(Text::new("work-note".into(), m::auth_s_work_note().into())),
            )
            .into_any_element()
    }

    fn done_card(&self, preview: &InvitePreview, theme: Theme) -> AnyElement {
        let landing = self.landing;
        let email = preview.invitee_email.clone();
        AuthStep::new("invite-done", m::auth_invite_done_title())
            .lede(m::auth_invite_done_body(&preview.workspace_name))
            .theme(theme)
            .pills(StepPills::new("invite-pills", 3, 3).theme(theme))
            .child(
                div()
                    .flex()
                    .justify_center()
                    .font_family(thelemail_ui::tokens::FONT_MONO.name)
                    .text_size(px(14.0))
                    .text_color(theme.color(ColorToken::Fg))
                    .child(Text::new("email".into(), email.clone().into())),
            )
            .child(
                Button::new("invite-enter")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .icon(IconName::Inbox)
                    .label(m::auth_invite_enter())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let route = match landing {
                            Some(slot) => Route::inbox(slot),
                            None => Route::login(Entry::add_account(None)),
                        };
                        navigator(cx).update(cx, |nav, cx| nav.reset(route, cx));
                    }),
            )
            .into_any_element()
    }
}

impl Render for InvitePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        self.password
            .update(cx, |p, cx| p.set_label(m::common_password(), cx));
        self.confirm.update(cx, |p, cx| {
            p.set_label(m::auth_register_confirm_label(), cx)
        });
        let (view, card) = match &self.preview {
            Preview::Loading => ("verifying", self.loading_card(theme)),
            Preview::Unavailable(reason) => ("unavailable", self.unavailable_card(reason, theme)),
            Preview::Unreachable => ("unreachable", self.unreachable_card(theme, cx)),
            Preview::Ready(preview) => {
                let preview = preview.clone();
                match preview.kind {
                    InviteKind::Join => {
                        let view = if self.joined.is_some() {
                            "joined"
                        } else {
                            "join"
                        };
                        (view, self.join_card(&preview, theme, window, cx))
                    }
                    _ => {
                        let card = match self.step {
                            Step::Account => self.account_card(&preview, theme, cx),
                            Step::Password => self.password_card(&preview, theme, cx),
                            Step::Working => self.working_card(&preview, theme),
                            Step::Done => self.done_card(&preview, theme),
                        };
                        (self.step.view(), card)
                    }
                }
            }
        };
        crate::auth_shell::bare(theme, cx).view(view).child(card)
    }
}
