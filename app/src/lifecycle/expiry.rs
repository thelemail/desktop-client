use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    Styled, Task, Text, Window, div, relative,
};
use thelemail_core::api::lifecycle as api;
use thelemail_core::guard::Stage;
use thelemail_core::lifecycle::{Context as Ladder, timeline_fill, timeline_here};
use thelemail_i18n::{DateStyle, Rich, m};
use thelemail_ui::auth::AuthCard;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_MD, RADIUS_PILL};
use thelemail_ui::zoom::px;

use super::parts::{self, Badge, Sev, body, listing};
use crate::router::LifecyclePage;
use crate::settings::task;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    Restore,
    Downgrade,
    Export,
    Inbox,
}

pub struct Expiry {
    slot: u8,
    busy: bool,
    failed: bool,
    _task: Option<Task<()>>,
    _watch: gpui_kit::Subscription,
    _leave: gpui_kit::Subscription,
}

impl Expiry {
    pub fn new(slot: u8, cx: &mut Context<Self>) -> Self {
        Self {
            slot,
            busy: false,
            failed: false,
            _task: None,
            _watch: super::watch(slot, cx),
            _leave: super::leave_when_not(slot, LifecyclePage::Expired, Stage::Expired, cx),
        }
    }

    fn leave(&mut self, exit: Exit, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(id) = super::account_id(self.slot, cx) else {
            return;
        };
        self.busy = true;
        self.failed = false;
        cx.notify();
        let core = super::core(cx);
        let slot = self.slot;
        self._task = Some(task::run(
            cx,
            async move {
                api::mark_expiry_shown(core.api(), &id).await?;
                thelemail_core::account::load_profile(&core, &id).await;
                Ok::<_, thelemail_core::api::ApiError>(())
            },
            move |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(()) => match exit {
                        Exit::Restore => super::go(slot, LifecyclePage::Restore, cx),
                        Exit::Downgrade => super::go(slot, LifecyclePage::Downgrade, cx),
                        Exit::Export => super::go(slot, LifecyclePage::Export, cx),
                        Exit::Inbox => super::inbox(slot, cx),
                    },
                    Err(err) => {
                        tracing::warn!("lifecycle: expiry shown failed: {err}");
                        this.failed = true;
                    }
                }
                cx.notify();
            },
        ));
    }
}

pub(super) fn timeline(ctx: &Ladder, style: &DateStyle, theme: Theme) -> AnyElement {
    let day = ctx.ladder.day;
    let fill = timeline_fill(day);
    let here = timeline_here(day);
    let nodes = [
        (
            0,
            ctx.dates.end,
            m::lc_timeline_ends_title(),
            m::lc_timeline_ends_sub(),
            false,
        ),
        (
            30,
            ctx.dates.suspend,
            m::lc_timeline_inactive_title(),
            m::lc_timeline_inactive_sub(),
            false,
        ),
        (
            90,
            ctx.dates.remove,
            m::lc_timeline_deleted_title(),
            m::lc_timeline_deleted_sub(),
            true,
        ),
    ];
    let track = div()
        .relative()
        .h(px(6.0))
        .rounded(px(RADIUS_PILL))
        .bg(theme.color(ColorToken::Border))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(relative(fill / 100.0))
                .rounded(px(RADIUS_PILL))
                .bg(theme.color(ColorToken::Pine600)),
        );
    let row =
        div()
            .flex()
            .justify_between()
            .gap(px(8.0))
            .children(
                nodes
                    .into_iter()
                    .enumerate()
                    .map(|(i, (at, ms, name, sub, danger))| {
                        let past = day >= at;
                        let dot = match (danger, past) {
                            (true, true) => ColorToken::Danger500,
                            (_, true) => ColorToken::Pine600,
                            _ => ColorToken::BorderStrong,
                        };
                        let align_end = i == 2;
                        let centre = i == 1;
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(px(2.0))
                            .when(centre, |el| el.items_center())
                            .when(align_end, |el| el.items_end())
                            .child(
                                div()
                                    .size(px(10.0))
                                    .rounded(px(RADIUS_PILL))
                                    .bg(theme.color(dot))
                                    .when(here == Some(i), |el| {
                                        el.border_2().border_color(theme.color(ColorToken::Pine100))
                                    }),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO.name)
                                    .text_size(px(11.5 * FONT_MONO.size_adjust))
                                    .text_color(theme.color(ColorToken::FgMuted))
                                    .child(Text::new(
                                        ("date", i).into(),
                                        super::medium(ms, style).into(),
                                    )),
                            )
                            .child(
                                body(
                                    13.0,
                                    if danger {
                                        ColorToken::Danger700
                                    } else {
                                        ColorToken::FgStrong
                                    },
                                    theme,
                                )
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(Text::new(("name", i).into(), name.into())),
                            )
                            .child(
                                body(12.0, ColorToken::FgMuted, theme)
                                    .child(Text::new(("sub", i).into(), sub.into())),
                            )
                    }),
            );
    let phase = |key: &'static str, icon: IconName, text: Rich, tint: ColorToken| {
        let title: String = text
            .runs()
            .iter()
            .filter(|run| run.tag.is_some())
            .map(|run| run.text.as_str())
            .collect();
        let detail: String = text
            .runs()
            .iter()
            .filter(|run| run.tag.is_none())
            .map(|run| run.text.as_str())
            .collect();
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(theme.color(ColorToken::Border))
            .bg(theme.color(ColorToken::Surface))
            .child(Icon::hidden(icon).size(15.0).color(theme.color(tint)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        body(12.0, ColorToken::FgStrong, theme)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Text::new((key, 0usize).into(), title.into())),
                    )
                    .child(body(11.5, ColorToken::FgMuted, theme).child(Text::new(
                        (key, 1usize).into(),
                        detail.trim().to_owned().into(),
                    ))),
            )
    };
    div()
        .id("lc-timeline")
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::hidden(IconName::Route)
                        .size(14.0)
                        .color(theme.color(ColorToken::FgFaint)),
                )
                .child(
                    body(12.0, ColorToken::FgMuted, theme)
                        .child(Text::new("caption".into(), m::lc_timeline_caption().into())),
                ),
        )
        .child(track)
        .child(row)
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(phase(
                    "read-only",
                    IconName::Inbox,
                    m::lc_timeline_phase_read_only(),
                    ColorToken::Success700,
                ))
                .child(phase(
                    "inactive",
                    IconName::Ban,
                    m::lc_timeline_phase_inactive(),
                    ColorToken::Warning700,
                )),
        )
        .into_any_element()
}

impl Render for Expiry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let id = super::account_id(self.slot, cx).unwrap_or_default();
        let ctx = super::context(&id, cx);
        let style = super::date_style(&id, cx);
        let free = super::can_move_to_free(&id, cx);
        let busy = self.busy;
        let this = cx.weak_entity();
        let exit = move |exit: Exit| {
            let this = this.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| {
                this.update(cx, |this, cx| this.leave(exit, cx)).ok();
            }
        };
        let changed = listing(
            "lc-expiry-changed",
            Some(m::lc_expiry_changed_heading().into()),
            vec![
                (
                    IconName::PaperPlane,
                    parts::rich("sending", &m::lc_expiry_changed_sending(), theme),
                ),
                (
                    IconName::Share,
                    body(13.5, ColorToken::FgStrong, theme)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(Text::new(
                            "forwarding".into(),
                            m::lc_expiry_changed_forwarding().into(),
                        ))
                        .into_any_element(),
                ),
                (
                    IconName::Clock,
                    parts::rich("scheduled", &m::lc_expiry_changed_scheduled(), theme),
                ),
            ],
            theme,
        );
        let mut buttons = vec![
            Button::new("lc-expiry-restore")
                .primary()
                .size(Size::Lg)
                .block()
                .icon(IconName::Sparkles)
                .label(m::lc_expiry_choose_plan())
                .disabled(busy)
                .theme(theme)
                .on_click(exit(Exit::Restore))
                .into_any_element(),
        ];
        if free {
            buttons.push(
                Button::new("lc-expiry-free")
                    .tonal()
                    .size(Size::Lg)
                    .block()
                    .icon(IconName::CircleArrowDown)
                    .label(m::lc_expiry_move_to_free())
                    .disabled(busy)
                    .theme(theme)
                    .on_click(exit(Exit::Downgrade))
                    .into_any_element(),
            );
        }
        buttons.push(
            Button::new("lc-expiry-export")
                .variant(Variant::Neutral)
                .size(Size::Lg)
                .block()
                .icon(IconName::Download)
                .label(m::lc_download_my_data())
                .disabled(busy)
                .theme(theme)
                .on_click(exit(Exit::Export))
                .into_any_element(),
        );
        buttons.push(
            Button::new("lc-expiry-continue")
                .ghost()
                .size(Size::Lg)
                .block()
                .label(m::lc_expiry_continue_read_only())
                .disabled(busy)
                .theme(theme)
                .on_click(exit(Exit::Inbox))
                .into_any_element(),
        );
        let card = AuthCard::new("lc-expiry", m::lc_expiry_title())
            .eyebrow(m::lc_expiry_eyebrow())
            .wide()
            .theme(theme)
            .child(parts::reassure(
                IconName::ShieldCheck,
                m::lc_expiry_reassure(ctx.retention_days.max(0) as u64),
                theme,
            ))
            .child(timeline(&ctx, &style, theme))
            .child(changed)
            .child(parts::actions(buttons))
            .child(
                Status::new("lc-expiry-status")
                    .tone(Tone::Bad)
                    .text(if self.failed {
                        m::lc_expiry_failed()
                    } else {
                        ""
                    })
                    .theme(theme),
            )
            .child(parts::legal(m::lc_expiry_note(), theme));
        parts::frame(
            theme,
            Some(Badge {
                label: m::lc_badge_subscription_ended(),
                sev: Sev::Warn,
            }),
            None,
            card,
            cx,
        )
    }
}
