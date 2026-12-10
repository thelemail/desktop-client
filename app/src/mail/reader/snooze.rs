use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, ElementId, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, Subscription, Window,
    div,
};
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use thelemail_core::time_presets::{
    PresetId, TimeRangeError, snooze_bounds, snooze_presets, validate_when,
};
use thelemail_i18n::dates::{format_clock, format_weekday};
use thelemail_i18n::m;
use thelemail_ui::a11y::KeyRingExt as _;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::field::{FieldSize, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL};
use thelemail_ui::zoom::px;

use super::{Reader, actions};
use thelemail_i18n::dates::format_when_long;

#[derive(Default)]
pub struct Draft {
    custom: Option<Custom>,
}

struct Custom {
    date: Entity<InputState>,
    time: Entity<InputState>,
    _events: Vec<Subscription>,
}

pub(crate) fn preset_label(id: PresetId) -> &'static str {
    match id {
        PresetId::LaterToday => m::mailbox_preset_later_today(),
        PresetId::Tomorrow => m::mailbox_preset_tomorrow(),
        PresetId::ThisWeekend => m::mailbox_preset_this_weekend(),
        PresetId::NextWeek => m::mailbox_preset_next_week(),
        PresetId::TomorrowMorning => m::mailbox_preset_tomorrow_morning(),
        PresetId::TomorrowAfternoon => m::mailbox_preset_tomorrow_afternoon(),
        PresetId::MondayMorning => m::mailbox_preset_monday_morning(),
    }
}

pub(crate) fn now() -> ZonedDateTime {
    Timestamp::now().to_zoned_datetime(TimeZone::system())
}

pub(crate) fn parse(date: &str, time: &str) -> Option<ZonedDateTime> {
    let date: Date = date.trim().parse().ok()?;
    let time: Time = time.trim().parse().ok()?;
    date.to_datetime(time)
        .to_zoned_datetime(TimeZone::system())
        .ok()
}

fn error_text(err: TimeRangeError) -> &'static str {
    match err {
        TimeRangeError::Invalid => m::mail_time_invalid(),
        TimeRangeError::Past => m::mail_time_past(),
        TimeRangeError::TooSoon => m::mail_snooze_too_soon(),
        TimeRangeError::TooFar => m::mail_snooze_too_far(),
    }
}

impl Reader {
    fn open_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = snooze_presets(&now())
            .last()
            .map(|p| p.when.clone())
            .unwrap_or_else(|| {
                Timestamp::from_millisecond(snooze_bounds(now().timestamp()).min.as_millisecond())
                    .unwrap_or_else(|_| Timestamp::now())
                    .to_zoned_datetime(TimeZone::system())
            });
        let date_text = start.date().to_string();
        let time_text = format!("{:02}:{:02}", start.hour(), start.minute());
        let date = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("YYYY-MM-DD")
                .default_value(date_text)
        });
        let time = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("HH:MM")
                .default_value(time_text)
        });
        let watch = |this: &mut Self,
                     _: &Entity<InputState>,
                     event: &InputEvent,
                     window: &mut Window,
                     cx: &mut Context<Self>| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.confirm_custom(window, cx),
            _ => {}
        };
        let events = vec![
            cx.subscribe_in(&date, window, watch),
            cx.subscribe_in(&time, window, watch),
        ];
        date.update(cx, |s, cx| s.focus(window, cx));
        if let Some(picker) = self.picker.as_mut() {
            picker.snooze.custom = Some(Custom {
                date,
                time,
                _events: events,
            });
        }
        cx.notify();
    }

    fn custom_value(&self, cx: &Context<Self>) -> Option<Result<ZonedDateTime, TimeRangeError>> {
        let custom = self.picker.as_ref()?.snooze.custom.as_ref()?;
        let date = custom.date.read(cx).value();
        let time = custom.time.read(cx).value();
        let when = parse(&date, &time);
        let bounds = snooze_bounds(Timestamp::now());
        Some(
            match validate_when(when.as_ref().map(ZonedDateTime::timestamp), &bounds) {
                Ok(()) => Ok(when.expect("validated")),
                Err(err) => Err(err),
            },
        )
    }

    fn confirm_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Ok(when)) = self.custom_value(cx) {
            self.snooze_at(when, window, cx);
        }
    }

    fn snooze_at(&mut self, when: ZonedDateTime, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        actions::snooze(self, &picker.target, when, window, cx);
        cx.notify();
    }
}

pub fn content(reader: &mut Reader, theme: Theme, cx: &mut Context<Reader>) -> AnyElement {
    let c = |t| theme.color(t);
    let this = cx.entity().downgrade();
    let now = now();
    let now_ms = now.timestamp().as_millisecond();
    let today = now.date();
    let list = snooze_presets(&now);
    let wanted = list.len() + 1;
    if reader.pick_focus.len() < wanted {
        reader.pick_focus.resize_with(wanted, || cx.focus_handle());
    }
    let focus = reader.pick_focus.clone();
    let custom_focus = focus[list.len()].clone();
    let presets = list.into_iter().enumerate().map(|(i, preset)| {
        let epoch = preset.when.timestamp().as_millisecond();
        let clock = format_clock(epoch, &reader.style);
        let hint = if preset.when.date() == today {
            clock
        } else {
            format!("{} {}", format_weekday(epoch, false, &reader.style), clock)
        };
        let this = this.clone();
        let when = preset.when.clone();
        div()
            .id(ElementId::Name(preset.id.as_str().into()))
            .role(Role::Button)
            .aria_label(format!("{}, {hint}", preset_label(preset.id)))
            .track_focus(&focus[i].clone().tab_index(0))
            .key_ring(RADIUS_CONTROL, &theme)
            .flex()
            .items_center()
            .h(px(32.0))
            .px(px(8.0))
            .rounded(px(RADIUS_CONTROL))
            .cursor_pointer()
            .hover(|s| s.bg(c(ColorToken::GhostHover)))
            .on_click(move |_, window, cx| {
                let when = when.clone();
                this.update(cx, |r, cx| r.snooze_at(when, window, cx)).ok();
            })
            .child(
                div()
                    .flex_1()
                    .font_family(FONT_SANS.name)
                    .text_size(px(13.0))
                    .text_color(c(ColorToken::Fg))
                    .child(preset_label(preset.id)),
            )
            .child(
                div()
                    .font_family(FONT_MONO.name)
                    .text_size(px(11.5 * FONT_MONO.size_adjust))
                    .text_color(c(ColorToken::FgMuted))
                    .child(hint),
            )
    });
    let custom = reader
        .picker
        .as_ref()
        .and_then(|p| p.snooze.custom.as_ref())
        .map(|c| (c.date.clone(), c.time.clone()));
    let value = reader.custom_value(cx);
    let custom_el = match custom {
        None => {
            let this = this.clone();
            div()
                .id("reader-snooze-custom")
                .role(Role::Button)
                .aria_label(m::mail_pick_date_time())
                .aria_expanded(false)
                .track_focus(&custom_focus.tab_index(0))
                .key_ring(RADIUS_CONTROL, &theme)
                .flex()
                .items_center()
                .gap(px(8.0))
                .h(px(32.0))
                .px(px(8.0))
                .rounded(px(RADIUS_CONTROL))
                .cursor_pointer()
                .hover(|s| s.bg(c(ColorToken::GhostHover)))
                .on_click(move |_, window, cx| {
                    this.update(cx, |r, cx| r.open_custom(window, cx)).ok();
                })
                .child(
                    Icon::hidden(IconName::CalendarClock)
                        .size(13.0)
                        .color(c(ColorToken::FgMuted)),
                )
                .child(
                    div()
                        .font_family(FONT_SANS.name)
                        .text_size(px(13.0))
                        .text_color(c(ColorToken::Fg))
                        .child(m::mail_pick_date_time()),
                )
                .into_any_element()
        }
        Some((date, time)) => {
            let (message, tone, ok) = match &value {
                Some(Ok(when)) => (
                    m::mail_snooze_comes_back(
                        format_when_long(when.timestamp().as_millisecond(), now_ms, &reader.style)
                            .to_lowercase(),
                    ),
                    ColorToken::FgMuted,
                    true,
                ),
                Some(Err(err)) => (error_text(*err).to_owned(), ColorToken::Danger700, false),
                None => (String::new(), ColorToken::FgMuted, false),
            };
            let this = this.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .pt(px(6.0))
                .border_t_1()
                .border_color(c(ColorToken::BorderSoft))
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(
                            div().flex_1().child(
                                TextField::new("reader-snooze-date", &date)
                                    .size(FieldSize::Sm)
                                    .mono()
                                    .invalid(!ok)
                                    .label(format!(
                                        "{}, {}",
                                        m::mail_snooze_input_aria(),
                                        m::desktop_a11y_date()
                                    ))
                                    .theme(theme),
                            ),
                        )
                        .child(
                            div().w(px(84.0)).child(
                                TextField::new("reader-snooze-time", &time)
                                    .size(FieldSize::Sm)
                                    .mono()
                                    .invalid(!ok)
                                    .label(format!(
                                        "{}, {}",
                                        m::mail_snooze_input_aria(),
                                        m::desktop_a11y_time()
                                    ))
                                    .theme(theme),
                            ),
                        ),
                )
                .child(
                    div()
                        .min_h(px(16.0))
                        .font_family(FONT_SANS.name)
                        .text_size(px(12.0))
                        .text_color(c(tone))
                        .child(message),
                )
                .child(
                    div().flex().justify_end().child(
                        Button::new("reader-snooze-confirm")
                            .primary()
                            .size(Size::Sm)
                            .label(m::mail_snooze_confirm())
                            .disabled(!ok)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |r, cx| r.confirm_custom(window, cx)).ok();
                            }),
                    ),
                )
                .into_any_element()
        }
    };
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .px(px(8.0))
                .pb(px(4.0))
                .font_family(FONT_SANS.name)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(ColorToken::FgMuted))
                .child(m::mail_snooze_until()),
        )
        .children(presets)
        .child(custom_el)
        .into_any_element()
}
