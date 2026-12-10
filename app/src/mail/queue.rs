use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement as _, Styled, Text, Window, div,
};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::empty_state::{EmptyState, EmptyTone};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::indicator;
use thelemail_ui::skeleton::ListSkeleton;
use thelemail_ui::spinner::{BUTTON_PERIOD, Spinner};
use thelemail_ui::state::INDICATOR_MIN;
use thelemail_ui::text::tabular;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS};
use thelemail_ui::zoom::px;

const MIN_HEIGHT: f32 = 54.0;

pub(super) fn header(
    id: &'static str,
    title: &'static str,
    count: Option<u64>,
    refreshing: bool,
    on_refresh: impl Fn(&mut Window, &mut App) + 'static,
    theme: Theme,
) -> AnyElement {
    let c = |t| theme.color(t);
    let count = count.filter(|n| *n > 0).map(|n| {
        div()
            .flex_none()
            .font_family(FONT_MONO.name)
            .font_features(tabular())
            .text_size(px(12.0 * FONT_MONO.size_adjust))
            .font_weight(FontWeight(500.0))
            .text_color(c(ColorToken::FgMuted))
            .child(Text::new("count".into(), n.to_string().into()))
    });
    let refresh = Button::new(SharedString::from(format!("{id}-refresh")))
        .ghost()
        .size(Size::IconSm)
        .tooltip(m::mail_refresh())
        .accessibility_label(m::mail_refresh())
        .busy(refreshing)
        .theme(theme)
        .content(if refreshing {
            Spinner::new(
                SharedString::from(format!("{id}-refresh-spin")),
                16.0,
                c(ColorToken::FgMuted),
            )
            .period(BUTTON_PERIOD)
            .into_any_element()
        } else {
            Icon::hidden(IconName::ArrowsRotate)
                .size(16.0)
                .color(c(ColorToken::FgMuted))
                .into_any_element()
        })
        .on_click(move |_, window, cx| on_refresh(window, cx));
    div()
        .id(SharedString::from(format!("{id}-header")))
        .flex_none()
        .min_h(px(MIN_HEIGHT))
        .flex()
        .items_center()
        .gap(px(4.0))
        .py(px(6.0))
        .pl(px(10.0))
        .pr(px(9.0))
        .border_b_1()
        .border_color(c(ColorToken::BorderSoft))
        .bg(c(ColorToken::Bg))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.0))
                .min_w_0()
                .flex_1()
                .pl(px(5.0))
                .font_family(FONT_SANS.name)
                .text_size(px(19.0 * FONT_SANS.size_adjust))
                .font_weight(FontWeight(580.0))
                .text_color(c(ColorToken::FgStrong))
                .child(
                    div()
                        .id("title")
                        .role(Role::Heading)
                        .aria_level(1)
                        .aria_label(title)
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(title),
                )
                .children(count),
        )
        .child(div().flex_none().child(refresh))
        .into_any_element()
}

pub(super) fn failed(
    id: &'static str,
    title: &'static str,
    detail: Option<String>,
    on_retry: impl Fn(&mut Window, &mut App) + 'static,
    theme: Theme,
) -> AnyElement {
    let mut state = EmptyState::new(id, title)
        .icon(IconName::CircleExclamation)
        .tone(EmptyTone::Error)
        .action(
            Button::new(SharedString::from(format!("{id}-retry")))
                .variant(Variant::Neutral)
                .size(Size::Sm)
                .label(m::mail_retry())
                .theme(theme)
                .on_click(move |_, window, cx| on_retry(window, cx)),
        );
    if let Some(detail) = detail {
        state = state.description(detail);
    }
    div().flex_1().child(state.theme(theme)).into_any_element()
}

pub(super) fn loading(
    id: &'static str,
    key: String,
    window: &mut Window,
    cx: &mut App,
    theme: Theme,
) -> AnyElement {
    let shown = indicator(
        SharedString::from(format!("{id}-wait")).into(),
        true,
        key,
        INDICATOR_MIN,
        window,
        cx,
    );
    div()
        .flex_1()
        .when(shown, |el| {
            el.child(
                ListSkeleton::new(id)
                    .rows(4)
                    .label(m::common_loading())
                    .theme(theme),
            )
        })
        .into_any_element()
}

pub(super) fn empty(
    id: &'static str,
    searching: bool,
    icon: IconName,
    title: &'static str,
    detail: &'static str,
    no_matches: &'static str,
    theme: Theme,
) -> AnyElement {
    let state = if searching {
        EmptyState::new(id, m::mail_no_matches())
            .icon(IconName::MagnifyingGlass)
            .description(no_matches)
    } else {
        EmptyState::new(id, title).icon(icon).description(detail)
    };
    div().flex_1().child(state.theme(theme)).into_any_element()
}

pub(super) fn side(
    id: &'static str,
    icon: IconName,
    title: &'static str,
    theme: Theme,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.color(ColorToken::BgRaised))
        .child(EmptyState::new(id, title).icon(icon).theme(theme))
        .into_any_element()
}
