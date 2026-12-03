use std::time::SystemTime;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Window, div, px,
};
use thelemail_core::CoreEvent;
use thelemail_core::mirror::{self, ALL_MAIL};
use thelemail_i18n::dates::{DateStyle, format_date_spelled};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{RadioGroup, RadioItem};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::progress::ProgressBar;
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::ColorToken;

use crate::bridge::{Hub, HubEvent};
use crate::mirror_scope::{RECENT_DAYS, date_millis, floor_for};
use crate::services::Services;

const ALL: &str = "all";
const RECENT: &str = "recent";
const WIDTH: f32 = 560.0;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Floor {
    Loading,
    Unread,
    Ready(Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Failure {
    Read,
    Save(String),
    Sync,
}

pub struct OfflineSection {
    account_id: String,
    floor: Floor,
    pending: Option<String>,
    progress: Option<(u64, u64)>,
    widening: bool,
    failure: Option<Failure>,
    loading: bool,
    _events: Subscription,
    _gate: Subscription,
}

pub fn new(account_id: String, cx: &mut gpui_kit::App) -> Entity<OfflineSection> {
    cx.new(|cx| OfflineSection::new(account_id, cx))
}

fn choice(floor: Option<&str>) -> Option<&'static str> {
    match floor {
        None => None,
        Some(ALL_MAIL) => Some(ALL),
        Some(_) => Some(RECENT),
    }
}

impl OfflineSection {
    fn new(account_id: String, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<Hub>().0.clone();
        let events = cx.subscribe(&hub, |this: &mut Self, _, event, cx| {
            if let HubEvent::Core(event) = event {
                this.on_core(event, cx);
            }
        });
        let gate = cx.observe(&crate::gate::gate(cx), |this: &mut Self, _, cx| {
            if this.floor == Floor::Loading && !this.loading {
                this.load(cx);
            }
        });
        let mut section = Self {
            account_id,
            floor: Floor::Loading,
            pending: None,
            progress: None,
            widening: false,
            failure: None,
            loading: false,
            _events: events,
            _gate: gate,
        };
        section.load(cx);
        section
    }

    pub fn is_for(&self, account_id: &str) -> bool {
        self.account_id == account_id
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(mut opened) = crate::gate::gate(cx)
            .read(cx)
            .mirror_opened(&self.account_id)
        else {
            return;
        };
        self.loading = true;
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let runtime = services.runtime().clone();
        let id = self.account_id.clone();
        cx.spawn(async move |this, cx| {
            let floor = runtime
                .spawn(async move {
                    let open = opened
                        .wait_for(Option::is_some)
                        .await
                        .map(|v| *v == Some(true))
                        .unwrap_or(false);
                    if !open {
                        return Err("the mirror did not open".to_owned());
                    }
                    tokio::task::spawn_blocking(move || core.mirror().date_floor(&id))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match floor {
                    Ok(floor) => {
                        this.floor = Floor::Ready(floor);
                        if this.failure == Some(Failure::Read) {
                            this.failure = None;
                        }
                    }
                    Err(err) => {
                        tracing::warn!("offline scope: reading failed: {err}");
                        this.floor = Floor::Unread;
                        this.failure = Some(Failure::Read);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_core(&mut self, event: &CoreEvent, cx: &mut Context<Self>) {
        match event {
            CoreEvent::MirrorProgress(progress) if progress.account_id == self.account_id => {
                if self.floor == Floor::Loading && !self.loading {
                    self.load(cx);
                }
                if progress.complete {
                    self.progress = None;
                    self.widening = false;
                } else if progress.phase == "bodies" && progress.bodies_total > 0 {
                    self.progress = Some((progress.bodies_done, progress.bodies_total));
                }
                cx.notify();
            }
            CoreEvent::MirrorError { account_id, .. }
                if *account_id == self.account_id && self.widening =>
            {
                self.failure = Some(Failure::Sync);
                cx.notify();
            }
            _ => {}
        }
    }

    fn choose(&mut self, value: &str, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let days = (value == RECENT).then_some(RECENT_DAYS);
        let floor = floor_for(days, SystemTime::now());
        self.save(floor, cx);
    }

    fn save(&mut self, floor: String, cx: &mut Context<Self>) {
        self.pending = Some(floor.clone());
        self.failure = None;
        cx.notify();
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let runtime = services.runtime().clone();
        let id = self.account_id.clone();
        let wanted = floor.clone();
        cx.spawn(async move |this, cx| {
            let saved = runtime
                .spawn(mirror::change_scope(core, id, wanted))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                match saved {
                    Ok(()) => {
                        let old = match &this.floor {
                            Floor::Ready(old) => old.clone(),
                            _ => None,
                        };
                        this.widening = mirror::scope_change(old.as_deref(), &floor)
                            == mirror::ScopeChange::Wider;
                        this.floor = Floor::Ready(Some(floor));
                    }
                    Err(err) => {
                        tracing::warn!("offline scope: saving failed: {err}");
                        this.failure = Some(Failure::Save(floor));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        match self.failure.clone() {
            Some(Failure::Sync) => {
                self.failure = None;
                self.widening = true;
                let services = cx.global::<Services>();
                let core = services.core().clone();
                let id = self.account_id.clone();
                services
                    .runtime()
                    .spawn(async move { mirror::request_backfill(&core, &id) });
                cx.notify();
            }
            Some(Failure::Save(floor)) => self.save(floor, cx),
            Some(Failure::Read) => self.load(cx),
            None => {}
        }
    }

    fn since(&self, floor: &str, cx: &Context<Self>) -> Option<String> {
        let at = date_millis(floor)?;
        let core = cx.global::<Services>().core();
        let localization = core
            .account()
            .settings(&self.account_id)
            .data()
            .map(|s| s.localization)
            .unwrap_or_default();
        let style = DateStyle::current(localization.date_format, localization.time_format);
        Some(m::desktop_offline_since(format_date_spelled(at, &style)))
    }
}

impl Render for OfflineSection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let stored = match &self.floor {
            Floor::Ready(floor) => floor.clone(),
            _ => None,
        };
        let shown = self.pending.clone().or(stored);
        let since = shown
            .as_deref()
            .filter(|f| *f != ALL_MAIL)
            .and_then(|f| self.since(f, cx));
        let mut recent = RadioItem::new(RECENT, m::mail_mirror_scope_90_days());
        if let Some(since) = since {
            recent = recent.hint(since);
        }
        let items = vec![RadioItem::new(ALL, m::mail_mirror_scope_all()), recent];
        let this = cx.weak_entity();
        let ready = matches!(self.floor, Floor::Ready(_));

        let failure = self.failure.as_ref().map(|failure| {
            let text: SharedString = match failure {
                Failure::Read => m::common_something_went_wrong().into(),
                Failure::Save(_) => m::desktop_offline_save_failed().into(),
                Failure::Sync => m::desktop_offline_sync_failed().into(),
            };
            let retry = this.clone();
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    Status::new("offline-status")
                        .tone(Tone::Bad)
                        .text(text)
                        .theme(theme),
                )
                .child(
                    Button::new("offline-retry")
                        .variant(Variant::Neutral)
                        .size(Size::Sm)
                        .label(m::common_retry())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let _ = retry.update(cx, |this, cx| this.retry(cx));
                        }),
                )
        });
        let progress = self.progress.map(|(done, total)| {
            let label = m::desktop_offline_downloading(done, total);
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(label.clone()),
                )
                .child(
                    ProgressBar::new("offline-progress", done as f32 / total.max(1) as f32)
                        .label(label)
                        .theme(theme),
                )
        });

        div().size_full().flex().justify_center().child(
            div()
                .w_full()
                .max_w(px(WIDTH))
                .pt(px(40.0))
                .px(px(24.0))
                .flex()
                .flex_col()
                .gap(px(16.0))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.color(ColorToken::FgStrong))
                        .child(m::desktop_offline_title()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(m::desktop_offline_body()),
                )
                .when(ready, |el| {
                    let on_change = this.clone();
                    el.child(
                        RadioGroup::new("offline-scope", items)
                            .value(choice(shown.as_deref()))
                            .label(m::desktop_offline_title())
                            .disabled(self.pending.is_some())
                            .theme(theme)
                            .on_change(move |value, _, cx| {
                                let _ = on_change.update(cx, |this, cx| this.choose(&value, cx));
                            }),
                    )
                })
                .children(progress)
                .children(failure),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_floor_maps_to_its_choice() {
        assert_eq!(choice(None), None, "no choice yet selects nothing");
        assert_eq!(choice(Some("all")), Some(ALL));
        assert_eq!(choice(Some("2026-09-04")), Some(RECENT));
    }
}
