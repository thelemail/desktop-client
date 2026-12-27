use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, Text, div, relative,
};
use thelemail_i18n::{Rich, m};
use thelemail_ui::auth::AuthShell;
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL, RADIUS_PILL};
use thelemail_ui::zoom::px;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sev {
    Plain,
    Warn,
}

pub struct Badge {
    pub label: &'static str,
    pub sev: Sev,
}

pub fn frame(
    theme: Theme,
    badge: Option<Badge>,
    back: Option<u8>,
    card: impl IntoElement,
    cx: &mut App,
) -> AuthShell {
    crate::auth_shell::bare(theme, cx)
        .children(badge.map(|badge| state_badge(badge, theme)))
        .child(card)
        .children(back.map(|slot| {
            Link::new("lc-back", m::lc_shell_back_to_mailbox())
                .muted()
                .theme(theme)
                .on_click(move |_, _, cx| super::inbox(slot, cx))
        }))
}

fn state_badge(badge: Badge, theme: Theme) -> impl IntoElement {
    let dot = match badge.sev {
        Sev::Plain => ColorToken::Brass500,
        Sev::Warn => ColorToken::Warning500,
    };
    div()
        .flex()
        .items_center()
        .gap(px(7.0))
        .px(px(12.0))
        .py(px(5.0))
        .rounded(px(RADIUS_PILL))
        .border_1()
        .border_color(theme.color(ColorToken::BorderStrong))
        .bg(theme.color(ColorToken::Surface))
        .font_family(FONT_SANS.name)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(11.5 * FONT_SANS.size_adjust))
        .text_color(theme.color(ColorToken::FgMuted))
        .child(
            div()
                .size(px(7.0))
                .rounded(px(RADIUS_PILL))
                .bg(theme.color(dot)),
        )
        .child(Text::new("lc-badge".into(), badge.label.into()))
}

pub fn rich(id: impl Into<ElementId>, text: &Rich, theme: Theme) -> AnyElement {
    Spans::new(text).text(id, &theme).into_any_element()
}

pub fn body(size: f32, color: ColorToken, theme: Theme) -> gpui_kit::Div {
    div()
        .min_w_0()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
        .line_height(relative(1.5))
        .text_color(theme.color(color))
}

pub fn listing(
    id: impl Into<ElementId>,
    heading: Option<SharedString>,
    rows: Vec<(IconName, AnyElement)>,
    theme: Theme,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(px(11.0))
        .px(px(18.0))
        .py(px(16.0))
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .border_color(theme.color(ColorToken::BorderStrong))
        .bg(theme.color(ColorToken::Surface))
        .when_some(heading, |el, heading| {
            el.child(
                body(12.0, ColorToken::FgMuted, theme)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(Text::new("heading".into(), heading)),
            )
        })
        .children(rows.into_iter().map(|(icon, line)| {
            div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(
                    div().flex_none().pt(px(2.0)).child(
                        Icon::hidden(icon)
                            .size(16.0)
                            .color(theme.color(ColorToken::FgFaint)),
                    ),
                )
                .child(body(13.5, ColorToken::Fg, theme).flex_1().child(line))
        }))
        .into_any_element()
}

pub fn reassure(icon: IconName, text: impl Into<SharedString>, theme: Theme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(
            Icon::hidden(icon)
                .size(16.0)
                .color(theme.color(ColorToken::Success700)),
        )
        .child(
            body(13.0, ColorToken::Success700, theme)
                .font_weight(FontWeight::MEDIUM)
                .child(Text::new("reassure".into(), text.into())),
        )
        .into_any_element()
}

pub fn summary(
    id: impl Into<ElementId>,
    icon: IconName,
    name: impl Into<SharedString>,
    sub: impl Into<SharedString>,
    right: Option<AnyElement>,
    theme: Theme,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.0))
        .px(px(15.0))
        .py(px(13.0))
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .border_color(theme.color(ColorToken::BorderStrong))
        .bg(theme.color(ColorToken::BgRaised))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(34.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(theme.color(ColorToken::Pine100))
                .child(
                    Icon::hidden(icon)
                        .size(17.0)
                        .color(theme.color(ColorToken::Pine700)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    body(14.0, ColorToken::FgStrong, theme)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(Text::new("name".into(), name.into())),
                )
                .child(
                    body(12.5, ColorToken::FgMuted, theme)
                        .child(Text::new("sub".into(), sub.into())),
                ),
        )
        .children(right)
        .into_any_element()
}

pub fn price(text: impl Into<SharedString>, theme: Theme) -> AnyElement {
    div()
        .flex_none()
        .font_family(FONT_MONO.name)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(13.0 * FONT_MONO.size_adjust))
        .text_color(theme.color(ColorToken::FgStrong))
        .child(Text::new("price".into(), text.into()))
        .into_any_element()
}

pub fn offer(
    icon: IconName,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    theme: Theme,
) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(16.0))
        .px(px(22.0))
        .py(px(20.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(theme.color(ColorToken::Pine100))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(46.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(theme.color(ColorToken::Surface))
                .child(
                    Icon::hidden(icon)
                        .size(22.0)
                        .color(theme.color(ColorToken::Pine700)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(6.0))
                .child(
                    body(18.0, ColorToken::FgStrong, theme)
                        .font_weight(FontWeight::MEDIUM)
                        .child(Text::new("offer-title".into(), title.into())),
                )
                .child(
                    body(13.0, ColorToken::FgMuted, theme)
                        .child(Text::new("offer-text".into(), text.into())),
                ),
        )
        .into_any_element()
}

pub fn confirmed(icon: IconName, line: AnyElement, theme: Theme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(11.0))
        .px(px(15.0))
        .py(px(13.0))
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .border_color(theme.color(ColorToken::BorderStrong))
        .bg(theme.color(ColorToken::BgRaised))
        .child(
            Icon::hidden(icon)
                .size(18.0)
                .color(theme.color(ColorToken::Pine600)),
        )
        .child(body(13.0, ColorToken::Fg, theme).flex_1().child(line))
        .into_any_element()
}

pub fn lock_note(text: impl Into<SharedString>, theme: Theme) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(7.0))
        .px(px(11.0))
        .py(px(9.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(theme.color(ColorToken::Danger100))
        .child(
            div().flex_none().pt(px(1.0)).child(
                Icon::hidden(IconName::Secure)
                    .size(14.0)
                    .color(theme.color(ColorToken::Danger700)),
            ),
        )
        .child(
            body(11.5, ColorToken::Danger700, theme)
                .flex_1()
                .child(Text::new("lock-note".into(), text.into())),
        )
        .into_any_element()
}

pub fn legal(text: impl Into<SharedString>, theme: Theme) -> AnyElement {
    body(12.0, ColorToken::FgFaint, theme)
        .text_center()
        .child(Text::new("legal".into(), text.into()))
        .into_any_element()
}

pub fn actions(children: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .children(children)
        .into_any_element()
}

pub fn button_row(children: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .children(children)
        .into_any_element()
}
