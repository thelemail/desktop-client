use gpui_kit::{AnyElement, App, IntoElement, ParentElement, Styled, Text, div};

use crate::router::{AccountPage, Route};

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

fn placeholder(route: &Route) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .child(Text::new("route".into(), route.path().into()))
}
