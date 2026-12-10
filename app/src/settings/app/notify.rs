use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Text, Window, div, relative,
};
use thelemail_core::notify::{self, NotifyStatus};
use thelemail_core::{CoreEvent, shell};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::{ColorToken, FONT_MONO};
use thelemail_ui::zoom::px;

use crate::bridge::{Hub, HubEvent};
use crate::services::Services;
use crate::settings::page::page;

const WINDOWS: bool = cfg!(windows);

#[derive(Clone, Debug)]
enum Reading {
    Pending,
    Failed,
    Read(NotifyStatus),
}

fn status_text(reading: &Reading, windows: bool) -> &'static str {
    let status = match reading {
        Reading::Failed => return m::settings_notify_status_failed(),
        Reading::Pending if windows => return m::settings_notify_checking_windows(),
        Reading::Pending => return m::settings_notify_checking(),
        Reading::Read(status) => status,
    };
    if !status.supported {
        return m::settings_notify_unsupported();
    }
    if !status.bundled {
        return m::settings_notify_unbundled();
    }
    if status.translocated {
        return m::settings_notify_translocated();
    }
    match status.authorization.as_str() {
        "authorized" | "provisional" | "ephemeral" => m::settings_notify_authorized(),
        "denied" if windows => m::settings_notify_denied_windows(),
        "denied" => m::settings_notify_denied(),
        "notDetermined" => m::settings_notify_not_determined(),
        _ if windows => m::settings_notify_unknown_windows(),
        _ => m::settings_notify_unknown(),
    }
}

fn can_open_settings(reading: &Reading) -> bool {
    matches!(reading, Reading::Read(s)
        if s.supported && s.bundled && !s.translocated && s.authorization != "unbundled")
}

pub struct Notify {
    reading: Reading,
    checking: bool,
    _subscriptions: Vec<Subscription>,
}

pub fn new(window: &mut Window, cx: &mut App) -> Entity<Notify> {
    cx.new(|cx| Notify::new(window, cx))
}

impl Notify {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<Hub>().0.clone();
        let events = cx.subscribe(&hub, |this: &mut Self, _, event, cx| {
            if let HubEvent::Core(CoreEvent::NotifyStatus(status)) = event {
                this.reading = Reading::Read(status.clone());
                cx.notify();
            }
        });
        let activated = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.check(cx);
            }
        });
        let mut this = Self {
            reading: Reading::Pending,
            checking: false,
            _subscriptions: vec![events, activated],
        };
        this.check(cx);
        this
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        self.checking = true;
        cx.notify();
        let task = cx
            .global::<Services>()
            .runtime()
            .spawn(async { notify::status().await });
        cx.spawn(async move |this, cx| {
            let reading = match task.await {
                Ok(status) => Reading::Read(status),
                Err(_) => Reading::Failed,
            };
            let _ = this.update(cx, |this, cx| {
                this.checking = false;
                this.reading = reading;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Notify {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let last_error = match &self.reading {
            Reading::Read(status) => status.last_error.clone(),
            _ => None,
        };
        let open = can_open_settings(&self.reading);
        let controls = div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .pt(px(6.0))
            .child(
                Button::new("notify-check")
                    .size(Size::Sm)
                    .label(m::settings_notify_check_again())
                    .disabled(self.checking)
                    .theme(theme)
                    .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
            )
            .when(open, |el| {
                el.child(
                    Button::new("notify-open-settings")
                        .tonal()
                        .size(Size::Sm)
                        .label(if WINDOWS {
                            m::settings_notify_open_windows_settings()
                        } else {
                            m::settings_notify_open_system_settings()
                        })
                        .theme(theme)
                        .on_click(|_, _, _| {
                            crate::settings::account::open_url(shell::NOTIFICATION_SETTINGS_URL)
                        }),
                )
            });
        let row = SettingsRow::new("notify-os-row")
            .title(if WINDOWS {
                m::settings_notify_windows()
            } else {
                m::settings_notify_macos()
            })
            .description(status_text(&self.reading, WINDOWS))
            .when_some(last_error, |row, error| {
                row.child(
                    div()
                        .font_family(FONT_MONO.name)
                        .text_size(px(12.0 * FONT_MONO.size_adjust))
                        .line_height(relative(1.45))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new("notify-error".into(), SharedString::from(error))),
                )
            })
            .child(controls)
            .theme(theme);
        let card = SettingsCard::new("notify-card")
            .title(m::settings_notify_new_mail())
            .theme(theme)
            .child(row);
        page(
            m::settings_notify_desc(),
            vec![card.into_any_element()],
            theme,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(authorization: &str) -> Reading {
        Reading::Read(NotifyStatus {
            supported: true,
            bundled: true,
            translocated: false,
            bundle_path: None,
            authorization: authorization.to_owned(),
            alerts: true,
            sound: true,
            last_error: None,
        })
    }

    #[test]
    fn status_follows_the_web_order() {
        assert_eq!(
            status_text(&Reading::Failed, false),
            m::settings_notify_status_failed()
        );
        assert_eq!(
            status_text(&Reading::Pending, false),
            m::settings_notify_checking()
        );
        assert_eq!(
            status_text(&Reading::Pending, true),
            m::settings_notify_checking_windows()
        );
        for granted in ["authorized", "provisional", "ephemeral"] {
            assert_eq!(
                status_text(&read(granted), false),
                m::settings_notify_authorized()
            );
        }
        assert_eq!(
            status_text(&read("denied"), false),
            m::settings_notify_denied()
        );
        assert_eq!(
            status_text(&read("denied"), true),
            m::settings_notify_denied_windows()
        );
        assert_eq!(
            status_text(&read("notDetermined"), false),
            m::settings_notify_not_determined()
        );
        assert_eq!(
            status_text(&read("unknown"), true),
            m::settings_notify_unknown_windows()
        );

        let Reading::Read(mut status) = read("denied") else {
            unreachable!()
        };
        status.translocated = true;
        assert_eq!(
            status_text(&Reading::Read(status.clone()), false),
            m::settings_notify_translocated()
        );
        status.bundled = false;
        assert_eq!(
            status_text(&Reading::Read(status.clone()), false),
            m::settings_notify_unbundled()
        );
        status.supported = false;
        assert_eq!(
            status_text(&Reading::Read(status), false),
            m::settings_notify_unsupported()
        );
    }

    #[test]
    fn system_settings_open_only_for_a_registered_app() {
        assert!(can_open_settings(&read("denied")));
        assert!(!can_open_settings(&Reading::Pending));
        assert!(!can_open_settings(&Reading::Failed));
        let Reading::Read(mut status) = read("denied") else {
            unreachable!()
        };
        status.translocated = true;
        assert!(!can_open_settings(&Reading::Read(status)));
        let Reading::Read(mut status) = read("unbundled") else {
            unreachable!()
        };
        status.bundled = false;
        assert!(!can_open_settings(&Reading::Read(status)));
    }
}
