pub mod privacy;
pub mod sessions;

use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, div, px,
};
use thelemail_core::account::draft::Draft;
use thelemail_core::api::{ApiError, ErrorCode};
use thelemail_i18n::dates::{DateStyle, format_date_spelled};
use thelemail_i18n::m;
use thelemail_ui::settings::{GROUP_GAP, SettingsGroup};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use self::sessions::Sessions;
use crate::services::Services;

#[derive(Clone)]
pub struct Ctx {
    pub account_id: String,
    pub draft: Arc<Draft>,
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
        .map(|ms| format_date_spelled(ms, style))
        .unwrap_or_default()
}

pub struct Security {
    ctx: Ctx,
    sessions: Entity<Sessions>,
}

pub fn new(ctx: Ctx, window: &mut Window, cx: &mut App) -> Entity<Security> {
    cx.new(|cx| Security::new(ctx, window, cx))
}

impl Security {
    fn new(ctx: Ctx, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sessions = cx.new(|cx| Sessions::new(ctx.account_id.clone(), cx));
        Self { ctx, sessions }
    }
}

fn group(id: &'static str, heading: &'static str, cards: Vec<AnyElement>) -> SettingsGroup {
    SettingsGroup::new(id).heading(heading).children(cards)
}

impl Render for Security {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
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
                vec![self.sessions.clone().into_any_element()],
            ))
            .child(group(
                "sec-privacy",
                m::settings_security_group_privacy(),
                vec![privacy::card(&self.ctx.draft, theme).into_any_element()],
            ))
    }
}
