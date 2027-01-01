pub mod codes;
pub mod contact;
pub mod keys;
pub mod log;
pub mod passkey_ceremony;
pub mod passkeys;
pub mod password;
pub mod phrase;
pub mod privacy;
pub mod recovery;
pub mod rotate;
pub mod sessions;
pub mod signin;
pub mod twofactor;

use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window,
};
use thelemail_core::CoreEvent;
use thelemail_core::account;
use thelemail_core::account::draft::Draft;
use thelemail_core::api::me::Me;
use thelemail_core::api::{ApiError, ErrorCode};
use thelemail_i18n::dates::{DateStyle, format_date_long};
use thelemail_i18n::m;
use thelemail_ui::state::Resource;
use thelemail_ui::theme::ActiveTokens;

use self::contact::ImportKey;
use self::log::Log;
use self::passkey_ceremony::PasskeyCeremony;
use self::passkeys::PasskeysCard;
use self::password::PasswordCeremony;
use self::recovery::RecoveryCard;
use self::rotate::KeysCeremony;
use self::sessions::Sessions;
use self::signin::SignIn;
use self::twofactor::TwoFactorCeremony;
use super::ceremony::{CeremonyHost, HostEvent, Kind};
use super::page::page;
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
    Passkey,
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
    pub fn profile(&self, cx: &App) -> Resource<Me, ApiError> {
        cx.global::<Services>()
            .core()
            .account()
            .profile(&self.account_id)
    }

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
            Launch::Passkey => {
                let ctx = self.clone();
                let view = cx.new(|cx| PasskeyCeremony::new(ctx, window, cx));
                self.host
                    .update(cx, |host, cx| host.launch(Kind::Passkey, view, cx));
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
    cx.global::<Services>()
        .core()
        .account()
        .date_style(account_id)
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
    recovery: Entity<RecoveryCard>,
    signin: Entity<SignIn>,
    passkeys: Entity<PasskeysCard>,
    sessions: Entity<Sessions>,
    log: Entity<Log>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, window: &mut Window, cx: &mut App) -> Entity<Security> {
    cx.new(|cx| Security::new(ctx, window, cx))
}

impl Security {
    fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let recovery = cx.new(|cx| RecoveryCard::new(ctx.clone(), cx));
        let signin = cx.new(|cx| SignIn::new(ctx.clone(), window, cx));
        let passkeys = cx.new(|cx| PasskeysCard::new(ctx.clone(), cx));
        let sessions = cx.new(|cx| Sessions::new(ctx.account_id.clone(), cx));
        let log = cx.new(|cx| Log::new(ctx.account_id.clone(), cx));
        let touched = cx.subscribe(&signin, |this: &mut Self, _, _: &SecurityEvent, cx| {
            this.touched(cx);
        });
        let removed = cx.subscribe(&passkeys, |this: &mut Self, _, _: &SecurityEvent, cx| {
            this.touched(cx);
        });
        let kit = cx.subscribe(&recovery, |this: &mut Self, _, _: &SecurityEvent, cx| {
            this.touched(cx);
        });
        let done = cx.subscribe(&ctx.host, |this: &mut Self, _, event: &HostEvent, cx| {
            let HostEvent::Completed(_) = event;
            this.signin.update(cx, |signin, cx| signin.load(cx));
            this.passkeys.update(cx, |passkeys, cx| passkeys.load(cx));
            this.touched(cx);
        });
        let hub = cx.global::<Hub>().0.clone();
        let profile = cx.subscribe(&hub, |this: &mut Self, _, event, cx| {
            if let HubEvent::Core(CoreEvent::ProfileChanged { account_id }) = event
                && *account_id == this.ctx.account_id
            {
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
            recovery,
            signin,
            passkeys,
            sessions,
            log,
            _subscriptions: vec![touched, removed, kit, done, profile],
        }
    }

    fn touched(&mut self, cx: &mut Context<Self>) {
        self.sessions.update(cx, |sessions, cx| sessions.load(cx));
        self.log.update(cx, |log, cx| log.load(cx));
    }
}

impl EventEmitter<SecurityEvent> for Security {}

impl Render for Security {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        page(
            m::settings_signin_desc(),
            vec![
                self.recovery.clone().into_any_element(),
                self.signin.clone().into_any_element(),
                self.passkeys.clone().into_any_element(),
                self.sessions.clone().into_any_element(),
                self.log.clone().into_any_element(),
            ],
            theme,
        )
    }
}
