use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Window, div,
};
use thelemail_core::account::draft::{Draft, Edit, Server};
use thelemail_core::account::settings::{MarkRead, ReplyDefault};
use thelemail_i18n::m;
use thelemail_ui::choice::{SegmentOption, Segmented};
use thelemail_ui::field::{Select, SelectChanged, SelectOption};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::ActiveTokens;

use crate::settings::page::{page, reload, set};

const SELECT_WIDTH: f32 = 220.0;

fn mark_read_value(value: MarkRead) -> &'static str {
    match value {
        MarkRead::Immediately => "immediately",
        MarkRead::After2s => "after_2s",
        MarkRead::Never => "never",
    }
}

pub fn mark_read_label(value: MarkRead) -> &'static str {
    match value {
        MarkRead::Immediately => m::settings_reading_mark_read_immediately(),
        MarkRead::After2s => m::settings_reading_mark_read_2s(),
        MarkRead::Never => m::settings_reading_mark_read_never(),
    }
}

fn mark_read_of(value: &str) -> Option<MarkRead> {
    MarkRead::ALL
        .into_iter()
        .find(|m| mark_read_value(*m) == value)
}

fn reply_value(value: ReplyDefault) -> &'static str {
    match value {
        ReplyDefault::Reply => "reply",
        ReplyDefault::All => "all",
    }
}

pub struct Reading {
    draft: Arc<Draft>,
    mark_read: Entity<Select>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(draft: Arc<Draft>, cx: &mut gpui_kit::App) -> Entity<Reading> {
    cx.new(|cx| Reading::new(draft, cx))
}

impl Reading {
    fn new(draft: Arc<Draft>, cx: &mut Context<Self>) -> Self {
        let options = MarkRead::ALL
            .into_iter()
            .map(|v| SelectOption::new(mark_read_value(v), mark_read_label(v)))
            .collect();
        let mark_read = cx.new(|cx| {
            Select::new("reading-mark-read", options, cx).label(m::settings_reading_mark_read())
        });
        let changed = cx.subscribe(&mark_read, |this, _, event: &SelectChanged, cx| {
            if let Some(value) = mark_read_of(&event.value) {
                set(&this.draft, Edit::MarkRead(value), cx);
            }
        });
        Self {
            draft,
            mark_read,
            _subscriptions: vec![changed],
        }
    }
}

impl Render for Reading {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let card = SettingsCard::new("reading-card")
            .title(m::settings_reading_open_title())
            .theme(theme);
        let card = match self.draft.server() {
            Server::Pending => card.child(
                LoadState::loading("reading-loading", m::common_loading())
                    .rows(2)
                    .theme(theme),
            ),
            Server::Failed => {
                let retry = self.draft.clone();
                card.child(
                    LoadState::error("reading-failed", m::settings_load_failed())
                        .on_retry(move |_, _, cx| reload(&retry, cx))
                        .theme(theme),
                )
            }
            Server::Loaded(values) => {
                let current = mark_read_value(values.open_message.mark_read);
                if self.mark_read.read(cx).selected_value().map(|v| v.as_ref()) != Some(current) {
                    self.mark_read
                        .update(cx, |select, cx| select.set_selected_value(current, cx));
                }
                let draft = self.draft.clone();
                card.child(
                    SettingsRow::new("reading-mark-read-row")
                        .title(m::settings_reading_mark_read())
                        .control(div().w(px(SELECT_WIDTH)).child(self.mark_read.clone()))
                        .theme(theme),
                )
                .child(
                    SettingsRow::new("reading-reply-row")
                        .title(m::settings_sending_reply_button())
                        .description(m::settings_sending_reply_button_desc())
                        .control(
                            Segmented::new(
                                "reading-reply",
                                vec![
                                    SegmentOption::new("reply", m::settings_sending_reply()),
                                    SegmentOption::new("all", m::settings_sending_reply_all()),
                                ],
                            )
                            .value(Some(SharedString::from(reply_value(
                                values.composing.reply_default,
                            ))))
                            .label(m::settings_sending_reply_button())
                            .theme(theme)
                            .on_change(move |value, _, cx| {
                                let reply = match value.as_ref() {
                                    "all" => ReplyDefault::All,
                                    _ => ReplyDefault::Reply,
                                };
                                set(&draft, Edit::ReplyDefault(reply), cx);
                            }),
                        )
                        .theme(theme),
                )
            }
        };
        page(
            m::settings_reading_desc(),
            vec![card.into_any_element()],
            theme,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mark_read_option_round_trips() {
        for value in MarkRead::ALL {
            assert_eq!(mark_read_of(mark_read_value(value)), Some(value));
        }
        assert_eq!(mark_read_of("soon"), None);
    }
}
