use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
};
use thelemail_core::api::messages::MailboxCounts;
use thelemail_i18n::m;
use thelemail_ui::brand::Logo;
use thelemail_ui::button::Button;
use thelemail_ui::icons::Morph;
use thelemail_ui::nav_row::NavRow;
use thelemail_ui::squircle;
use thelemail_ui::storage_meter::StorageMeter;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::collections::CollectionsPane;
use super::folders::{self, MORE, PRIMARY, Tally};
use super::{MailShell, NewMessage};
use crate::router::{MailFolder, SystemFolder};
use crate::switcher::AccountSwitcher;

pub const RAIL_WIDTH: f32 = 248.0;
pub const RAIL_INSET: f32 = 8.0;
pub const RAIL_SPAN: f32 = RAIL_WIDTH + RAIL_INSET * 2.0;
const WINDOW_RADIUS: f32 = 16.0;
pub const RAIL_RADIUS: f32 = WINDOW_RADIUS - RAIL_INSET;
const BRAND_HEIGHT: f32 = 54.0;
const BRAND_PAD_X: f32 = 18.0;
const BRAND_GAP: f32 = 14.0;
const LOGO_HEIGHT: f32 = 13.0;
const PAD_X: f32 = 10.0;
const PAD_BOTTOM: f32 = 12.0;
const COMPOSE_GAP: f32 = 16.0;
const ROW_GAP: f32 = 1.0;
const SWITCHER_GAP: f32 = 12.0;

pub struct Data {
    pub folder: Option<MailFolder>,
    pub counts: Option<MailboxCounts>,
    pub scheduled: Option<u64>,
    pub storage: Option<(u64, u64)>,
    pub show_more: bool,
    pub composed: usize,
    pub touch: bool,
    pub lock: Option<String>,
}

pub fn render(
    data: Data,
    switcher: Entity<AccountSwitcher>,
    collections: Entity<CollectionsPane>,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<MailShell>,
) -> AnyElement {
    let shown: Vec<SystemFolder> = PRIMARY
        .into_iter()
        .chain(MORE.into_iter().filter(|_| data.show_more))
        .collect();
    let rows: Vec<AnyElement> = shown
        .into_iter()
        .map(|folder| row(folder, &data, theme, cx))
        .collect();
    let storage = data.storage.map(|(used, limit)| {
        StorageMeter::new("mail-storage", m::mail_sidebar_storage(), used, limit).theme(theme)
    });
    div()
        .id("mail-rail")
        .key_context("MailNav")
        .w(px(RAIL_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .px(px(PAD_X))
        .pb(px(PAD_BOTTOM))
        .bg(theme.color(ColorToken::Bg))
        .when(!data.touch, |el| el.relative())
        .role(Role::Navigation)
        .aria_label(m::mail_sidebar_navigation())
        .when(data.touch, |el| {
            el.child(
                brand("rail-brand", window, cx)
                    .mx(px(-PAD_X))
                    .mb(px(BRAND_GAP)),
            )
        })
        .when(!data.touch, |el| el.pt(px(BRAND_GAP)))
        .child(
            div().flex_none().mb(px(COMPOSE_GAP)).child(
                Button::new("mail-compose")
                    .primary()
                    .block()
                    .morph(Morph::Compose, data.composed)
                    .label(m::mail_compose())
                    .theme(theme)
                    .locked(data.lock.clone())
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(NewMessage), cx)),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(ROW_GAP))
                        .children(rows)
                        .child(more_toggle(data.show_more, data.touch, theme, cx)),
                )
                .child(collections),
        )
        .children(storage)
        .child(div().flex_none().mt(px(SWITCHER_GAP)).child(switcher))
        .when(!data.touch, |el| {
            el.child(squircle::mask(
                RAIL_RADIUS,
                theme.color(ColorToken::BgSunken),
            ))
        })
        .into_any_element()
}

pub fn brand(id: &'static str, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    crate::chrome::drag(id, window, cx)
        .h(px(BRAND_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .pl(px(BRAND_PAD_X + crate::chrome::leading()))
        .pr(px(BRAND_PAD_X))
        .child(Logo::new(SharedString::from(format!("{id}-logo"))).height(LOGO_HEIGHT))
}

fn row(folder: SystemFolder, data: &Data, theme: Theme, cx: &mut Context<MailShell>) -> AnyElement {
    let name = folders::name(folder);
    let count = folders::count(folder, data.counts.as_ref(), data.scheduled);
    let active = data.folder.as_ref() == Some(&MailFolder::System(folder));
    let label = match count {
        Some((n, Tally::Unread)) => format!("{name}, {}", m::mail_sidebar_unread(n)),
        Some((n, Tally::Total)) => format!("{name}, {n}"),
        None => name.to_string(),
    };
    let this = cx.entity().downgrade();
    NavRow::new(
        SharedString::from(format!("mail-folder-{}", folder.slug())),
        folders::morph(folder),
        name,
    )
    .count(count.map(|(n, _)| n))
    .inbox(folder == SystemFolder::Inbox)
    .active(active)
    .touch(data.touch)
    .accessibility_label(label)
    .theme(theme)
    .on_click(move |_, _, cx| {
        this.update(cx, |this, cx| {
            this.open_folder(MailFolder::System(folder), cx)
        })
        .ok();
    })
    .into_any_element()
}

fn more_toggle(
    open: bool,
    touch: bool,
    theme: Theme,
    cx: &mut Context<MailShell>,
) -> impl IntoElement + use<> {
    let this = cx.entity().downgrade();
    NavRow::new(
        "mail-more",
        Morph::More,
        if open {
            m::mail_sidebar_less()
        } else {
            m::mail_sidebar_more()
        },
    )
    .expanded(open)
    .touch(touch)
    .theme(theme)
    .on_click(move |_, _, cx| {
        this.update(cx, |this, cx| this.toggle_more(cx)).ok();
    })
}
