use gpui_kit::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, px,
};
use thelemail_i18n::m;
use thelemail_ui::brand::Logo;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;

use crate::router::{AccountPage, Route};
use crate::switcher::AccountSwitcher;

const RAIL_WIDTH: f32 = 248.0;
const BRAND_HEIGHT: f32 = 54.0;

pub fn render(route: &Route, cx: &App) -> AnyElement {
    #[cfg(debug_assertions)]
    if let Route::Debug(crate::router::DebugPage::Tokens(tab)) = route {
        return crate::gallery::render(*tab, cx).into_any_element();
    }
    let _ = cx;
    placeholder(route).into_any_element()
}

pub fn is_mail(route: &Route) -> bool {
    matches!(
        route,
        Route::Account {
            page: AccountPage::Mail { .. },
            ..
        }
    )
}

pub fn mail(route: &Route, switcher: Entity<AccountSwitcher>, theme: Theme) -> AnyElement {
    div()
        .size_full()
        .flex()
        .child(
            div()
                .id("mail-rail")
                .w(px(RAIL_WIDTH))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .px(px(10.0))
                .pb(px(12.0))
                .bg(theme.color(ColorToken::BgRaised))
                .border_r_1()
                .border_color(theme.color(ColorToken::Border))
                .role(Role::Navigation)
                .aria_label(m::mail_sidebar_navigation())
                .child(
                    div()
                        .h(px(BRAND_HEIGHT))
                        .flex_none()
                        .flex()
                        .items_center()
                        .px(px(18.0))
                        .mx(px(-10.0))
                        .mb(px(14.0))
                        .border_b_1()
                        .border_color(theme.color(ColorToken::Border))
                        .child(Logo::new("rail-logo").theme(theme)),
                )
                .child(div().flex_1())
                .child(div().mt(px(12.0)).child(switcher)),
        )
        .child(div().flex_1().min_w_0().child(placeholder(route)))
        .into_any_element()
}

fn placeholder(route: &Route) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .child(route.path())
}
