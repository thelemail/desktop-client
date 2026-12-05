use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, IntoElement, Window};
use thelemail_core::lifecycle::scheduled_line;
use thelemail_i18n::m;
use thelemail_ui::alert::{Alert, AlertTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::theme::Theme;

use crate::mail::banners::Banner;
use crate::router::LifecyclePage;

pub fn blocked(account_id: &str, window: &mut Window, cx: &mut App) -> bool {
    if !super::read_only(account_id, cx) {
        return false;
    }
    let slot = cx
        .global::<crate::services::Services>()
        .core()
        .accounts()
        .by_id(account_id)
        .map(|record| record.slot);
    if let Some(slot) = slot {
        refuse(slot, window, cx);
    }
    true
}

pub fn readonly_tip(account_id: &str, cx: &App) -> Option<String> {
    if !super::read_only(account_id, cx) {
        return None;
    }
    let ctx = super::context(account_id, cx);
    let style = super::date_style(account_id, cx);
    Some(m::lc_readonly_tip(super::full(ctx.dates.remove, &style)).plain())
}

fn refuse(slot: u8, window: &mut Window, cx: &mut App) {
    Toasts::push(
        window,
        cx,
        Toast::info(m::lc_readonly_toast()).action(m::lc_readonly_restore(), move |_, cx| {
            super::go(slot, LifecyclePage::Restore, cx)
        }),
    );
}

pub fn banner(account_id: &str, slot: u8, cx: &App) -> Option<Banner> {
    if !super::read_only(account_id, cx) {
        return None;
    }
    let ctx = super::context(account_id, cx);
    let style = super::date_style(account_id, cx);
    let sub = super::subscription(account_id, cx);
    let scheduled = scheduled_line(sub.as_ref(), &style);
    let free = scheduled.is_none() && super::can_move_to_free(account_id, cx);
    let (title, detail) = match scheduled {
        Some(line) => (line, m::lc_grace_scheduled_detail().to_owned()),
        None => (
            m::lc_grace_title().to_owned(),
            m::lc_grace_detail(
                ctx.ladder.to_suspend.max(0) as u64,
                super::medium(ctx.dates.suspend, &style),
                super::medium(ctx.dates.remove, &style),
            ),
        ),
    };
    Some(Banner::new("grace", move |theme| {
        render(title.clone(), detail.clone(), free, slot, theme)
    }))
}

fn render(title: String, detail: String, free: bool, slot: u8, theme: Theme) -> AnyElement {
    let small = |id: &'static str, icon: IconName, label: &'static str| {
        Button::new(id)
            .variant(Variant::Neutral)
            .size(Size::Sm)
            .icon(icon)
            .label(label)
            .theme(theme)
    };
    Alert::new("lc-grace-banner", AlertTone::Warning, IconName::Eye, title)
        .detail(detail)
        .pulse()
        .action(
            Button::new("lc-grace-restore")
                .primary()
                .size(Size::Sm)
                .icon(IconName::RotateLeft)
                .label(m::lc_grace_restore())
                .theme(theme)
                .on_click(move |_, _, cx| super::go(slot, LifecyclePage::Restore, cx)),
        )
        .when(free, |alert| {
            alert.action(
                small(
                    "lc-grace-free",
                    IconName::CircleArrowDown,
                    m::lc_grace_move_to_free(),
                )
                .on_click(move |_, _, cx| super::go(slot, LifecyclePage::Downgrade, cx)),
            )
        })
        .action(
            small("lc-grace-export", IconName::Download, m::lc_grace_export())
                .on_click(move |_, _, cx| super::go(slot, LifecyclePage::Export, cx)),
        )
        .theme(theme)
        .into_any_element()
}
