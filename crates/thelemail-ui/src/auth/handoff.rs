use crate::zoom::px;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Text,
    Window, div,
};
use thelemail_i18n::messages as m;

use super::card::AuthCard;
use crate::feedback::{Link, Status, Tone};
use crate::icons::{IconName, glyph};
use crate::motion::travel;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_MONO, RADIUS_PILL};

pub const SLOW_AFTER: Duration = Duration::from_secs(10);
const HOST_H: f32 = 30.0;
const HOST_PAD: f32 = 11.0;
const HOST_FONT: f32 = 12.0;
const HOST_MAX: f32 = 168.0;
const LOCK: f32 = 12.0;
const TRACK_W: f32 = 56.0;
const TRACK_H: f32 = 2.0;
const RUNNER_W: f32 = 18.0;
const ROUTE_GAP: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Secure {
    #[default]
    To,
    From,
}

type Retry = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct HandoffCard {
    id: ElementId,
    title: SharedString,
    lede: AnyElement,
    from: SharedString,
    to: SharedString,
    secure: Secure,
    retry: Option<Retry>,
    theme: Option<Theme>,
}

impl HandoffCard {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        lede: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            lede: lede.into_any_element(),
            from: SharedString::default(),
            to: SharedString::default(),
            secure: Secure::default(),
            retry: None,
            theme: None,
        }
    }

    pub fn route(mut self, from: impl Into<SharedString>, to: impl Into<SharedString>) -> Self {
        self.from = from.into();
        self.to = to.into();
        self
    }

    pub fn secure(mut self, secure: Secure) -> Self {
        self.secure = secure;
        self
    }

    pub fn on_retry(mut self, retry: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.retry = Some(Rc::new(retry));
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    fn child_id(&self, name: &'static str) -> ElementId {
        ElementId::NamedChild(self.id.clone().into(), name.into())
    }
}

fn host(label: SharedString, secure: bool, theme: Theme) -> impl IntoElement {
    let (border, bg, ink) = if secure {
        (
            theme.color(ColorToken::Primary).opacity(0.45),
            theme.color(ColorToken::Pine100),
            theme.color(ColorToken::Pine700),
        )
    } else {
        (
            theme.color(ColorToken::Border),
            theme.color(ColorToken::BgRaised),
            theme.color(ColorToken::FgMuted),
        )
    };
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .min_w_0()
        .max_w(px(HOST_MAX))
        .h(px(HOST_H))
        .px(px(HOST_PAD))
        .rounded(px(RADIUS_PILL))
        .border_1()
        .border_color(border)
        .bg(bg)
        .font_family(FONT_MONO.name)
        .text_size(px(HOST_FONT * FONT_MONO.size_adjust))
        .text_color(ink)
        .whitespace_nowrap()
        .overflow_hidden()
        .when(secure, |el| {
            el.child(glyph(IconName::Lock, px(LOCK), ink).flex_none())
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(Text::new("host".into(), label.into())),
        )
}

impl RenderOnce for HandoffCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let now = cx.background_executor().now();
        let started = *window
            .use_keyed_state(self.child_id("started"), cx, |_, _| now)
            .read(cx);
        let slow = now.saturating_duration_since(started) >= SLOW_AFTER;
        if !slow {
            window.request_animation_frame();
        }
        let run = travel(self.child_id("travel"), window, cx);
        let offset = -RUNNER_W + run * (TRACK_W + RUNNER_W);
        let track = div()
            .relative()
            .flex_none()
            .w(px(TRACK_W))
            .h(px(TRACK_H))
            .rounded(px(1.0))
            .bg(theme.color(ColorToken::Border))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(offset))
                    .w(px(RUNNER_W))
                    .h_full()
                    .rounded(px(1.0))
                    .bg(theme.color(ColorToken::Primary)),
            );
        let route = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(ROUTE_GAP))
            .min_w_0()
            .child(host(self.from.clone(), self.secure == Secure::From, theme))
            .child(track)
            .child(host(self.to.clone(), self.secure == Secure::To, theme));
        let retry = self.retry.clone().filter(|_| slow).map(|retry| {
            div()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(px(6.0))
                .text_size(px(13.5))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(m::handoff_slow())
                .child(
                    Link::new(self.child_id("retry"), m::handoff_retry())
                        .theme(theme)
                        .on_click(move |_, window, cx| retry(window, cx)),
                )
        });
        let status = Status::new(self.child_id("status"))
            .tone(Tone::Busy)
            .text(m::handoff_redirecting())
            .theme(theme);
        AuthCard::new(self.id.clone(), self.title)
            .lede_content(self.lede)
            .theme(theme)
            .child(route)
            .child(status)
            .children(retry)
    }
}
