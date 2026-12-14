use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Task, Text, Window, div,
};
use thelemail_core::CoreEvent;
use thelemail_core::semantic::{self, ModelStatus};
use thelemail_embed::Failure;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::choice::Switch;
use thelemail_ui::progress::ProgressBar;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use crate::bridge::{Hub, HubEvent};
use crate::services::Services;
use crate::settings::page::page;

const MB: u64 = 1_000_000;

fn megabytes(bytes: u64) -> String {
    bytes.div_ceil(MB).to_string()
}

pub fn status_text(status: ModelStatus) -> Option<String> {
    match status {
        ModelStatus::Off => None,
        ModelStatus::Missing => Some(m::settings_search_meaning_loading().to_owned()),
        ModelStatus::Fetching { loaded, total } => Some(m::settings_search_meaning_downloading(
            loaded / MB,
            megabytes(total),
        )),
        ModelStatus::Waiting => Some(m::settings_search_meaning_download_failed().to_owned()),
        ModelStatus::Ready => Some(m::desktop_search_meaning_ready(megabytes(
            semantic::model_size(),
        ))),
        ModelStatus::Unavailable(Failure::Memory) => {
            Some(m::settings_search_meaning_no_memory().to_owned())
        }
        ModelStatus::Unavailable(_) => Some(m::desktop_search_meaning_unsupported().to_owned()),
    }
}

fn retryable(status: ModelStatus) -> bool {
    matches!(status, ModelStatus::Unavailable(_) | ModelStatus::Waiting)
}

pub struct Search {
    account_id: String,
    status: ModelStatus,
    _watch: Task<()>,
    _events: gpui_kit::Subscription,
}

pub fn new(account_id: String, cx: &mut App) -> Entity<Search> {
    cx.new(|cx| Search::new(account_id, cx))
}

impl Search {
    fn new(account_id: String, cx: &mut Context<Self>) -> Self {
        let core = cx.global::<Services>().core().clone();
        let mut changes = core.search().semantic().subscribe();
        let status = if semantic::enabled(&core) {
            *changes.borrow_and_update()
        } else {
            ModelStatus::Off
        };
        let watch = cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                let status = *changes.borrow_and_update();
                if this
                    .update(cx, |this, cx| {
                        this.status = status;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        let hub = cx.global::<Hub>().0.clone();
        let events = cx.subscribe(&hub, |_, _, event, cx| {
            if let HubEvent::Core(CoreEvent::SettingsChanged { .. }) = event {
                cx.notify();
            }
        });
        Self {
            account_id,
            status,
            _watch: watch,
            _events: events,
        }
    }

    fn set_meaning(&mut self, on: bool, cx: &mut Context<Self>) {
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let _guard = services.runtime().enter();
        semantic::set_enabled(&core, on);
        self.status = core.search().semantic().status();
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let _guard = services.runtime().enter();
        if let Err(err) = semantic::retry(&core, &self.account_id) {
            tracing::warn!("search: retrying meaning search failed: {err}");
        }
        self.status = core.search().semantic().status();
        cx.notify();
    }
}

impl Render for Search {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let current = cx.global::<Services>().core().settings().current();
        let meaning = current.meaning_search;
        let status = if meaning {
            self.status
        } else {
            ModelStatus::Off
        };
        let fetching = match status {
            ModelStatus::Fetching { loaded, total } if total > 0 => {
                Some(loaded as f32 / total as f32)
            }
            _ => None,
        };
        let this = cx.weak_entity();
        let toggle = this.clone();
        let meaning_row = SettingsRow::new("search-meaning-row")
            .title(m::settings_search_meaning())
            .description(if meaning {
                m::settings_search_meaning_on_desc()
            } else {
                m::settings_search_meaning_off_desc()
            })
            .control(
                Switch::new("search-meaning-switch")
                    .checked(meaning)
                    .accessibility_label(m::settings_search_meaning())
                    .theme(theme)
                    .on_change(move |on, _, cx| {
                        toggle.update(cx, |this, cx| this.set_meaning(on, cx)).ok();
                    }),
            )
            .when_some(status_text(status), |row, text| {
                row.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "search-meaning-status".into(),
                            SharedString::from(text),
                        )),
                )
            })
            .when_some(fetching, |row, fraction| {
                row.child(ProgressBar::new("search-meaning-progress", fraction).theme(theme))
            })
            .when(retryable(status), |row| {
                let retry = this.clone();
                row.child(
                    div().pt(px(6.0)).child(
                        Button::new("search-meaning-retry")
                            .size(Size::Sm)
                            .label(m::settings_search_retry_action())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                retry.update(cx, |this, cx| this.retry(cx)).ok();
                            }),
                    ),
                )
            })
            .theme(theme);
        let history_row = SettingsRow::new("search-history-row")
            .title(m::settings_search_history())
            .description(m::settings_search_history_desc())
            .control(
                Switch::new("search-history-switch")
                    .checked(current.recent_searches)
                    .accessibility_label(m::settings_search_history())
                    .theme(theme)
                    .on_change(move |on, _, cx| {
                        let core = cx.global::<Services>().core().clone();
                        thelemail_core::search::set_recent_searches(&core, on);
                        this.update(cx, |_, cx| cx.notify()).ok();
                    }),
            )
            .theme(theme);
        page(
            m::desktop_search_desc(),
            vec![
                SettingsCard::new("search-device-card")
                    .title(m::settings_search_device_title())
                    .theme(theme)
                    .child(meaning_row)
                    .into_any_element(),
                SettingsCard::new("search-history-card")
                    .title(m::settings_search_history_title())
                    .theme(theme)
                    .child(history_row)
                    .into_any_element(),
            ],
            theme,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_status_reads_like_the_web() {
        assert_eq!(status_text(ModelStatus::Off), None);
        assert_eq!(
            status_text(ModelStatus::Fetching {
                loaded: 40 * MB,
                total: 135 * MB + 1
            }),
            Some(m::settings_search_meaning_downloading(40, "136"))
        );
        assert_eq!(
            status_text(ModelStatus::Unavailable(Failure::Memory)).as_deref(),
            Some(m::settings_search_meaning_no_memory())
        );
        assert_eq!(
            status_text(ModelStatus::Unavailable(Failure::Runtime)).as_deref(),
            Some(m::desktop_search_meaning_unsupported())
        );
        assert!(retryable(ModelStatus::Unavailable(Failure::Runtime)));
        assert!(!retryable(ModelStatus::Ready));
    }
}
