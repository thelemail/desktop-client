use gpui_kit::component::input::InputState;
use gpui_kit::{AnyElement, Context, Entity, IntoElement, ParentElement, Styled, div, px};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::field::SearchField;
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;

use super::MailShell;
use crate::menus::Help;
use crate::nav::navigator;
use crate::router::{AccountPage, Route, SettingsSection};

const HEIGHT: f32 = 54.0;
const PAD_LEFT: f32 = 16.0;
const PAD_RIGHT: f32 = 12.0;
const GAP: f32 = 6.0;
const SEARCH_MAX: f32 = 760.0;
const RULE_HEIGHT: f32 = 22.0;
const RULE_GAP: f32 = 6.0;
const MENU_PULL: f32 = 4.0;
const MENU_GAP: f32 = 2.0;

pub struct Data {
    pub narrow: bool,
    pub drawer_open: bool,
    pub slot: u8,
}

pub fn render(
    data: Data,
    search: &Entity<InputState>,
    theme: Theme,
    cx: &mut Context<MailShell>,
) -> AnyElement {
    let this = cx.entity().downgrade();
    let slot = data.slot;
    let menu = data.narrow.then(|| {
        div().flex_none().ml(px(-MENU_PULL)).mr(px(MENU_GAP)).child(
            Button::new("mail-menu")
                .ghost()
                .size(Size::IconSm)
                .icon(IconName::Bars)
                .accessibility_label(m::mail_menu())
                .expanded(data.drawer_open)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        let open = !this.drawer;
                        this.set_drawer(open, cx)
                    })
                    .ok();
                }),
        )
    });
    div()
        .flex_none()
        .h(px(HEIGHT))
        .flex()
        .items_center()
        .gap(px(GAP))
        .pl(px(PAD_LEFT))
        .pr(px(PAD_RIGHT))
        .bg(theme.color(ColorToken::Bg))
        .border_b_1()
        .border_color(theme.color(ColorToken::BorderSoft))
        .children(menu)
        .child(
            div().flex_1().min_w_0().max_w(px(SEARCH_MAX)).child(
                SearchField::new("mail-search", search)
                    .shortcut("/")
                    .label(m::mail_search_placeholder())
                    .theme(theme),
            ),
        )
        .child(
            div()
                .flex_none()
                .w(px(1.0))
                .h(px(RULE_HEIGHT))
                .ml_auto()
                .mr(px(RULE_GAP))
                .bg(theme.color(ColorToken::BorderSoft)),
        )
        .child(
            Button::new("mail-help")
                .ghost()
                .size(Size::IconSm)
                .icon(IconName::CircleQuestion)
                .tooltip(m::mail_top_help())
                .accessibility_label(m::mail_top_help())
                .theme(theme)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(Help), cx)),
        )
        .child(
            Button::new("mail-settings")
                .ghost()
                .size(Size::IconSm)
                .icon(IconName::Gear)
                .tooltip(m::mail_acct_settings())
                .accessibility_label(m::mail_acct_settings())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let route = Route::Account {
                        slot,
                        page: AccountPage::Settings(SettingsSection::Profile),
                    };
                    navigator(cx).update(cx, |nav, cx| nav.push(route, cx));
                }),
        )
        .into_any_element()
}
