use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext, Context, ElementId, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, px,
};
use jiff::{Timestamp, ZonedDateTime};
use thelemail_core::send::preview::iso_millis;
use thelemail_core::time_presets::{
    PresetId, TimePreset, TimeRangeError, schedule_bounds, schedule_presets, validate_when,
};
use thelemail_i18n::dates::DateStyle;
use thelemail_i18n::m;
use thelemail_ui::field::{FieldSize, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL};

use crate::mail::list::when_long;
use crate::mail::reader::snooze::{now, parse, preset_label};
use crate::services::Services;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleEvent {
    Schedule(String),
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Preset(PresetId),
    Custom,
}

pub struct SchedulePicker {
    presets: Vec<TimePreset>,
    choice: Choice,
    date: Entity<InputState>,
    time: Entity<InputState>,
    style: DateStyle,
    _events: Vec<Subscription>,
}

impl EventEmitter<ScheduleEvent> for SchedulePicker {}

fn error_text(err: TimeRangeError) -> &'static str {
    match err {
        TimeRangeError::Invalid => m::mail_time_invalid(),
        TimeRangeError::Past => m::mail_time_past(),
        TimeRangeError::TooSoon => m::mail_schedule_too_soon(),
        TimeRangeError::TooFar => m::mail_schedule_too_far(),
    }
}

impl SchedulePicker {
    pub fn new(account_id: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let now = now();
        let presets = schedule_presets(&now);
        let start = presets.first().map(|p| p.when.clone()).unwrap_or_else(|| {
            schedule_bounds(now.timestamp())
                .min
                .to_zoned_datetime(now.time_zone().clone())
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
        let watch = |_: &mut Self,
                     _: &Entity<InputState>,
                     event: &InputEvent,
                     _: &mut Window,
                     cx: &mut Context<Self>| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        };
        let localization = cx
            .global::<Services>()
            .core()
            .account()
            .settings(account_id)
            .data()
            .map(|s| s.localization)
            .unwrap_or_default();
        let choice = presets
            .first()
            .map(|p| Choice::Preset(p.id))
            .unwrap_or(Choice::Custom);
        Self {
            presets,
            choice,
            _events: vec![
                cx.subscribe_in(&date, window, watch),
                cx.subscribe_in(&time, window, watch),
            ],
            date,
            time,
            style: DateStyle::current(localization.date_format, localization.time_format),
        }
    }

    fn when(&self, cx: &Context<Self>) -> Result<ZonedDateTime, TimeRangeError> {
        let when = match self.choice {
            Choice::Preset(id) => self
                .presets
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.when.clone()),
            Choice::Custom => parse(&self.date.read(cx).value(), &self.time.read(cx).value()),
        };
        let bounds = schedule_bounds(Timestamp::now());
        validate_when(when.as_ref().map(ZonedDateTime::timestamp), &bounds)?;
        when.ok_or(TimeRangeError::Invalid)
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Ok(when) = self.when(cx) {
            cx.emit(ScheduleEvent::Schedule(iso_millis(
                when.timestamp().as_millisecond(),
            )));
        }
    }

    fn pick(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.choice = choice;
        if choice == Choice::Custom {
            self.date.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }
}

impl Render for SchedulePicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let c = |t| theme.color(t);
        let now_ms = Timestamp::now().as_millisecond();
        let this = cx.entity().downgrade();
        let option = |id: ElementId, label: String, hint: Option<String>, choice: Choice| {
            let on = self.choice == choice;
            let this = this.clone();
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.0))
                .w_full()
                .min_h(px(40.0))
                .px(px(12.0))
                .rounded(px(RADIUS_CONTROL))
                .border_1()
                .border_color(c(if on {
                    ColorToken::Primary
                } else {
                    ColorToken::BorderSoft
                }))
                .when(on, |el| el.bg(c(ColorToken::Pine100)))
                .when(!on, |el| el.hover(|s| s.bg(c(ColorToken::GhostHover))))
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    this.update(cx, |p, cx| p.pick(choice, window, cx)).ok();
                })
                .child(
                    Icon::hidden(IconName::Clock)
                        .size(16.0)
                        .color(c(ColorToken::FgMuted)),
                )
                .child(
                    div()
                        .flex_1()
                        .font_family(FONT_SANS.name)
                        .text_size(px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(ColorToken::Fg))
                        .child(label),
                )
                .when_some(hint, |el, hint| {
                    el.child(
                        div()
                            .font_family(FONT_MONO.name)
                            .text_size(px(12.0 * FONT_MONO.size_adjust))
                            .text_color(c(ColorToken::FgMuted))
                            .child(hint),
                    )
                })
        };
        let presets: Vec<_> = self
            .presets
            .iter()
            .map(|p| {
                option(
                    ElementId::Name(format!("schedule-{}", p.id.as_str()).into()),
                    preset_label(p.id).to_owned(),
                    Some(when_long(
                        p.when.timestamp().as_millisecond(),
                        now_ms,
                        &self.style,
                    )),
                    Choice::Preset(p.id),
                )
            })
            .collect();
        let custom = option(
            "schedule-custom".into(),
            m::mail_pick_date_time().to_owned(),
            None,
            Choice::Custom,
        );
        let when = self.when(cx);
        let ok = when.is_ok();
        let hint = match &when {
            Ok(when) => m::mail_schedule_goes_out(
                when_long(when.timestamp().as_millisecond(), now_ms, &self.style).to_lowercase(),
            ),
            Err(err) => error_text(*err).to_owned(),
        };
        let fields = (self.choice == Choice::Custom).then(|| {
            div()
                .flex()
                .gap(px(6.0))
                .child(
                    div().flex_1().child(
                        TextField::new("schedule-date", &self.date)
                            .size(FieldSize::Sm)
                            .mono()
                            .invalid(!ok)
                            .label(m::mail_schedule_input_aria())
                            .theme(theme),
                    ),
                )
                .child(
                    div().w(px(84.0)).child(
                        TextField::new("schedule-time", &self.time)
                            .size(FieldSize::Sm)
                            .mono()
                            .invalid(!ok)
                            .theme(theme),
                    ),
                )
        });
        let confirm = this.clone();
        let close = this.clone();
        ConfirmDialog::new(
            "compose-schedule",
            m::mail_schedule_title(),
            m::mail_schedule_confirm(),
        )
        .open(true)
        .icon(IconName::Clock)
        .disabled(!ok)
        .theme(theme)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .font_family(FONT_SANS.name)
                        .text_size(px(14.0))
                        .text_color(c(ColorToken::FgMuted))
                        .child(m::mail_schedule_body()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .children(presets)
                        .child(custom),
                )
                .children(fields)
                .child(
                    div()
                        .min_h(px(18.0))
                        .font_family(FONT_SANS.name)
                        .text_size(px(12.5))
                        .text_color(c(if ok {
                            ColorToken::FgMuted
                        } else {
                            ColorToken::Danger700
                        }))
                        .child(hint),
                ),
        )
        .on_confirm(move |_, cx| {
            confirm.update(cx, |p, cx| p.confirm(cx)).ok();
        })
        .on_close(move |_, cx| {
            close.update(cx, |_, cx| cx.emit(ScheduleEvent::Close)).ok();
        })
    }
}
