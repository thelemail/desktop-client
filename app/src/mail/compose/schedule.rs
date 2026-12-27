use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext, Context, ElementId, Entity, EventEmitter, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, StatefulInteractiveElement,
    Styled, Subscription, Toggled, Window, div,
};
use jiff::{Timestamp, ZonedDateTime};
use thelemail_core::send::preview::iso_millis;
use thelemail_core::time_presets::{
    PresetId, TimePreset, TimeRangeError, schedule_bounds, schedule_presets, validate_when,
};
use thelemail_i18n::dates::DateStyle;
use thelemail_i18n::m;
use thelemail_ui::a11y::{KeyRingExt as _, keyed_focus};
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::field::{FieldSize, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL};
use thelemail_ui::zoom::px;

use crate::mail::reader::snooze::{now, parse, preset_label};
use crate::services::Services;
use thelemail_i18n::dates::format_when_long;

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
        let style = cx
            .global::<Services>()
            .core()
            .account()
            .date_style(account_id);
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
            style,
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let c = |t| theme.color(t);
        let now_ms = Timestamp::now().as_millisecond();
        let this = cx.entity().downgrade();
        let mut focus = |id: &ElementId| {
            keyed_focus(
                ElementId::NamedChild(id.clone().into(), "focus".into()),
                window,
                cx,
            )
        };
        let preset_focus: Vec<_> = self
            .presets
            .iter()
            .map(|p| {
                focus(&ElementId::Name(
                    format!("schedule-{}", p.id.as_str()).into(),
                ))
            })
            .collect();
        let custom_focus = focus(&"schedule-custom".into());
        let option = |id: ElementId,
                      label: String,
                      hint: Option<String>,
                      choice: Choice,
                      focus: FocusHandle| {
            let on = self.choice == choice;
            let this = this.clone();
            let spoken = match &hint {
                Some(hint) => format!("{label}, {hint}"),
                None => label.clone(),
            };
            div()
                .id(id)
                .role(Role::RadioButton)
                .aria_label(spoken)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .key_ring(&focus.tab_index(0), RADIUS_CONTROL, &theme)
                .flex()
                .items_center()
                .gap(px(10.0))
                .w_full()
                .min_h(px(40.0))
                .px(px(12.0))
                .face(
                    Face::new(if on {
                        c(ColorToken::Pine100)
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .edge(c(if on {
                        ColorToken::Primary
                    } else {
                        ColorToken::BorderSoft
                    })),
                )
                .when(!on, |el| el.hover(|s| s.bg(c(ColorToken::GhostHover))))
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    this.update(cx, |p, cx| p.pick(choice, window, cx)).ok();
                })
                .child(
                    Icon::hidden(IconName::Snoozed)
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
            .zip(preset_focus)
            .map(|(p, focus)| {
                option(
                    ElementId::Name(format!("schedule-{}", p.id.as_str()).into()),
                    preset_label(p.id).to_owned(),
                    Some(format_when_long(
                        p.when.timestamp().as_millisecond(),
                        now_ms,
                        &self.style,
                    )),
                    Choice::Preset(p.id),
                    focus,
                )
            })
            .collect();
        let custom = option(
            "schedule-custom".into(),
            m::mail_pick_date_time().to_owned(),
            None,
            Choice::Custom,
            custom_focus,
        );
        let when = self.when(cx);
        let ok = when.is_ok();
        let hint = match &when {
            Ok(when) => m::mail_schedule_goes_out(
                format_when_long(when.timestamp().as_millisecond(), now_ms, &self.style)
                    .to_lowercase(),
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
                            .label(format!(
                                "{}, {}",
                                m::mail_schedule_input_aria(),
                                m::desktop_a11y_date()
                            ))
                            .theme(theme),
                    ),
                )
                .child(
                    div().w(px(84.0)).child(
                        TextField::new("schedule-time", &self.time)
                            .size(FieldSize::Sm)
                            .mono()
                            .invalid(!ok)
                            .label(format!(
                                "{}, {}",
                                m::mail_schedule_input_aria(),
                                m::desktop_a11y_time()
                            ))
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
        .icon(IconName::Snoozed)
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
