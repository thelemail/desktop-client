use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, ParentElement, Styled,
    Window, div, px,
};
use thelemail_core::lifecycle::scheduled_line;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;

use super::parts::body;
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

fn refuse(slot: u8, window: &mut Window, cx: &mut App) {
    Toasts::push(
        window,
        cx,
        Toast::info(m::lc_readonly_toast()).action(m::lc_readonly_restore(), move |_, cx| {
            super::go(slot, LifecyclePage::Restore, cx)
        }),
    );
}

pub fn banner(account_id: &str, slot: u8, theme: Theme, cx: &App) -> Option<AnyElement> {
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
    let small = |id: &'static str, icon: IconName, label: &'static str| {
        Button::new(id)
            .variant(Variant::Neutral)
            .size(Size::Sm)
            .icon(icon)
            .label(label)
            .theme(theme)
    };
    Some(
        div()
            .id("lc-grace-banner")
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(10.0))
            .bg(theme.color(ColorToken::Warning100))
            .border_b_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .child(
                Icon::hidden(IconName::Eye)
                    .size(15.0)
                    .color(theme.color(ColorToken::Warning700)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(220.0))
                    .child(
                        body(13.0, ColorToken::FgStrong, theme)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(body(12.5, ColorToken::FgMuted, theme).child(detail)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(8.0))
                    .child(
                        Button::new("lc-grace-restore")
                            .primary()
                            .size(Size::Sm)
                            .icon(IconName::RotateLeft)
                            .label(m::lc_grace_restore())
                            .theme(theme)
                            .on_click(move |_, _, cx| super::go(slot, LifecyclePage::Restore, cx)),
                    )
                    .when(free, |el| {
                        el.child(
                            small(
                                "lc-grace-free",
                                IconName::CircleArrowDown,
                                m::lc_grace_move_to_free(),
                            )
                            .on_click(move |_, _, cx| {
                                super::go(slot, LifecyclePage::Downgrade, cx)
                            }),
                        )
                    })
                    .child(
                        small("lc-grace-export", IconName::Download, m::lc_grace_export())
                            .on_click(move |_, _, cx| super::go(slot, LifecyclePage::Export, cx)),
                    ),
            )
            .into_any_element(),
    )
}
