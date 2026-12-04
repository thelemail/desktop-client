pub mod codes;
pub mod contact;
pub mod keys;
pub mod log;
pub mod password;
pub mod privacy;
pub mod recovery;
pub mod rotate;
pub mod sessions;
pub mod signin;
pub mod twofactor;

use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement,
    Render, Styled, Subscription, Window, div, px,
};
use thelemail_core::CoreEvent;
use thelemail_core::account;
use thelemail_core::account::draft::Draft;
use thelemail_core::api::{ApiError, ErrorCode};
use thelemail_i18n::dates::{DateStyle, format_date_long};
use thelemail_i18n::m;
use thelemail_ui::settings::{GROUP_GAP, SettingsGroup};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use self::contact::ImportKey;
use self::keys::Keys;
use self::log::Log;
use self::password::PasswordCeremony;
use self::recovery::RecoveryCeremony;
use self::rotate::KeysCeremony;
use self::sessions::Sessions;
use self::signin::SignIn;
use self::twofactor::TwoFactorCeremony;
use super::ceremony::{CeremonyHost, HostEvent, Kind};
use crate::bridge::{Hub, HubEvent};
use crate::services::Services;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Device,
    Key,
    Totp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Password,
    TwoFactor(Option<Method>),
    Recovery,
    Keys,
    ImportKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecurityEvent {
    Touched,
}

#[derive(Clone)]
pub struct Ctx {
    pub account_id: String,
    pub email: String,
    pub host: Entity<CeremonyHost>,
    pub draft: Arc<Draft>,
}

impl Ctx {
    pub fn launch(&self, launch: Launch, window: &mut Window, cx: &mut App) {
        let account_id = self.account_id.clone();
        let email = self.email.clone();
        match launch {
            Launch::Password => {
                let view = cx.new(|cx| PasswordCeremony::new(account_id, window, cx));
                self.host
                    .update(cx, |host, cx| host.launch(Kind::Password, view, cx));
            }
            Launch::TwoFactor(method) => {
                let view =
                    cx.new(|cx| TwoFactorCeremony::new(account_id, email, method, window, cx));
                self.host
                    .update(cx, |host, cx| host.launch(Kind::TwoFactor, view, cx));
            }
            Launch::Recovery => {
                let regenerating = recovery::state_of(
                    &cx.global::<Services>()
                        .core()
                        .account()
                        .profile(&account_id),
                ) == recovery::State::Set;
                let view =
                    cx.new(|cx| RecoveryCeremony::new(account_id, email, regenerating, window, cx));
                self.host
                    .update(cx, |host, cx| host.launch(Kind::Recovery, view, cx));
            }
            Launch::Keys => {
                let view = cx.new(|cx| KeysCeremony::new(account_id, cx));
                self.host
                    .update(cx, |host, cx| host.launch(Kind::Keys, view, cx));
            }
            Launch::ImportKey => {
                let view = cx.new(|cx| ImportKey::new(account_id, window, cx));
                self.host
                    .update(cx, |host, cx| host.launch(Kind::ImportKey, view, cx));
            }
        }
    }
}

pub fn declined(err: &ApiError) -> bool {
    matches!(err.code(), Some(ErrorCode::ReauthenticationRequired))
}

pub fn action_error(err: &ApiError, fallback: &'static str) -> &'static str {
    match err {
        ApiError::RateLimited { .. } => m::settings_security_rate_limited(),
        _ => fallback,
    }
}

pub fn millis(iso: &str) -> Option<i64> {
    iso.parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_millisecond())
}

pub fn date_style(account_id: &str, cx: &App) -> DateStyle {
    let localization = cx
        .global::<Services>()
        .core()
        .account()
        .settings(account_id)
        .data()
        .map(|s| s.localization)
        .unwrap_or_default();
    DateStyle::current(localization.date_format, localization.time_format)
}

pub fn fmt_date(iso: Option<&str>, style: &DateStyle) -> String {
    iso.and_then(millis)
        .map(|ms| format_date_long(ms, style))
        .unwrap_or_default()
}

pub fn keys_supported() -> bool {
    crate::webauthn::supported()
}

pub struct Security {
    ctx: Ctx,
    signin: Entity<SignIn>,
    sessions: Entity<Sessions>,
    log: Entity<Log>,
    keys: Entity<Keys>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, window: &mut Window, cx: &mut App) -> Entity<Security> {
    cx.new(|cx| Security::new(ctx, window, cx))
}

impl Security {
    fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let signin = cx.new(|cx| SignIn::new(ctx.clone(), window, cx));
        let sessions = cx.new(|cx| Sessions::new(ctx.account_id.clone(), cx));
        let log = cx.new(|cx| Log::new(ctx.account_id.clone(), cx));
        let keys = cx.new(|cx| Keys::new(ctx.clone(), cx));
        let touched = cx.subscribe(&signin, |this: &mut Self, _, _: &SecurityEvent, cx| {
            this.touched(cx);
        });
        let done = cx.subscribe(&ctx.host, |this: &mut Self, _, event: &HostEvent, cx| {
            let HostEvent::Completed(_) = event;
            this.signin.update(cx, |signin, cx| signin.load(cx));
            this.keys.update(cx, |keys, cx| keys.load(cx));
            this.touched(cx);
        });
        let hub = cx.global::<Hub>().0.clone();
        let profile = cx.subscribe(&hub, |this: &mut Self, _, event, cx| {
            if let HubEvent::Core(CoreEvent::ProfileChanged { account_id }) = event
                && *account_id == this.ctx.account_id
            {
                this.keys.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
        });
        let core = cx.global::<Services>().core().clone();
        let account_id = ctx.account_id.clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { account::load_profile(&core, &account_id).await });
        Self {
            ctx,
            signin,
            sessions,
            log,
            keys,
            _subscriptions: vec![touched, done, profile],
        }
    }

    fn touched(&mut self, cx: &mut Context<Self>) {
        self.sessions.update(cx, |sessions, cx| sessions.load(cx));
        self.log.update(cx, |log, cx| log.load(cx));
    }
}

impl EventEmitter<SecurityEvent> for Security {}

fn group(id: &'static str, heading: &'static str, cards: Vec<AnyElement>) -> SettingsGroup {
    SettingsGroup::new(id).heading(heading).children(cards)
}

impl Render for Security {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let state = recovery::state_of(
            &cx.global::<Services>()
                .core()
                .account()
                .profile(&self.ctx.account_id),
        );
        let launch = self.ctx.clone();
        let reload = self.ctx.account_id.clone();
        let recovery = recovery::card(
            state,
            theme,
            move |window, cx| launch.launch(Launch::Recovery, window, cx),
            move |cx| {
                let core = cx.global::<Services>().core().clone();
                let account_id = reload.clone();
                cx.global::<Services>()
                    .runtime()
                    .spawn(async move { account::load_profile(&core, &account_id).await });
            },
        );
        div()
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP))
            .child(
                div()
                    .font_family(FONT_SANS.name)
                    .text_size(px(13.5 * FONT_SANS.size_adjust))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(m::settings_security_desc()),
            )
            .child(group(
                "sec-access",
                m::settings_security_group_access(),
                vec![
                    recovery,
                    self.signin.clone().into_any_element(),
                    self.sessions.clone().into_any_element(),
                ],
            ))
            .child(group(
                "sec-encryption",
                m::settings_security_group_encryption(),
                vec![self.keys.clone().into_any_element(), {
                    let ctx = self.ctx.clone();
                    contact::card(theme, move |window, cx| {
                        ctx.launch(Launch::ImportKey, window, cx)
                    })
                    .into_any_element()
                }],
            ))
            .child(group(
                "sec-privacy",
                m::settings_security_group_privacy(),
                vec![
                    privacy::card(&self.ctx.draft, theme).into_any_element(),
                    self.log.clone().into_any_element(),
                ],
            ))
    }
}
