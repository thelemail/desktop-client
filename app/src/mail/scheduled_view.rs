use std::sync::Arc;
use thelemail_ui::artwork::Artwork;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::InputState;
use gpui_kit::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, Styled, Text, Window, div,
};
use thelemail_core::api::scheduled::ScheduledKind;
use thelemail_core::drafts::row::{ScheduledRow, matches};
use thelemail_core::{Core, scheduled};
use thelemail_i18n::dates::DateStyle;
use thelemail_i18n::m;
use thelemail_ui::avatar::initials;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{ConfirmDialog, Toast, Toasts};
use thelemail_ui::queue_row::QueueRow;
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use super::queue;
use crate::services::Services;
use thelemail_i18n::dates::format_when_long;

pub struct ScheduledView {
    account_id: String,
    search: Entity<InputState>,
    scroll: ScrollHandle,
    pending: Option<ScheduledRow>,
    cancelling: bool,
    error: Option<SharedString>,
}

pub fn new(account_id: String, search: Entity<InputState>, cx: &mut App) -> Entity<ScheduledView> {
    cx.new(|_| ScheduledView {
        account_id,
        search,
        scroll: ScrollHandle::new(),
        pending: None,
        cancelling: false,
        error: None,
    })
}

fn core(cx: &App) -> Arc<Core> {
    cx.global::<Services>().core().clone()
}

impl ScheduledView {
    fn reload(&self, cx: &mut App) {
        let core = core(cx);
        let account = self.account_id.clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { scheduled::load(&core, &account).await });
    }

    fn refresh(&self, cx: &mut App) {
        let core = core(cx);
        let _guard = cx.global::<Services>().runtime().enter();
        scheduled::refresh(&core, &self.account_id);
    }

    fn ask(&mut self, row: ScheduledRow, window: &mut Window, cx: &mut Context<Self>) {
        if crate::lifecycle::grace::blocked(&self.account_id, window, cx) {
            return;
        }
        self.error = None;
        self.pending = Some(row);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.cancelling {
            return;
        }
        self.pending = None;
        self.error = None;
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.pending.clone() else {
            return;
        };
        if self.cancelling {
            return;
        }
        self.cancelling = true;
        self.error = None;
        cx.notify();
        let core = core(cx);
        let account = self.account_id.clone();
        let work = cx
            .global::<Services>()
            .runtime()
            .spawn(async move { scheduled::cancel(&core, &account, &row.id).await });
        cx.spawn_in(window, async move |this, cx| {
            let done = matches!(work.await, Ok(Ok(())));
            this.update_in(cx, |this, window, cx| {
                this.cancelling = false;
                if done {
                    this.pending = None;
                    Toasts::push(window, cx, Toast::success(m::mail_scheduled_cancelled()));
                } else {
                    this.error = Some(m::mail_scheduled_cancel_failed().into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn row(
        &self,
        row: &ScheduledRow,
        now_ms: i64,
        style: &DateStyle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> QueueRow {
        let this = cx.entity().downgrade();
        let (subject, subject_muted) = if row.unreadable {
            (m::store_scheduled_fallback_subject().to_owned(), true)
        } else if row.subject.is_empty() {
            (m::mail_compose_no_subject().to_owned(), true)
        } else {
            (crate::mail::list::one_line(&row.subject, &[]).0, false)
        };
        let preview = if row.unreadable {
            m::store_preview_fallback_snippet().to_owned()
        } else if row.snippet.trim().is_empty() {
            m::mail_scheduled_no_preview().to_owned()
        } else {
            crate::mail::list::one_line(&row.snippet, &[]).0
        };
        let initials = if row.unreadable {
            "!".to_owned()
        } else {
            initials(Some(&row.subject), None)
        };
        let to_empty = row.to.is_empty();
        let tag = match row.kind {
            ScheduledKind::External => m::mail_scheduled_tag_external(),
            _ => m::mail_scheduled_tag_internal(),
        };
        let cancel = {
            let row = row.clone();
            Button::new(SharedString::from(format!("scheduled-cancel-{}", row.id)))
                .variant(Variant::Danger)
                .size(Size::Sm)
                .label(m::common_cancel())
                .theme(theme)
                .locked(crate::lifecycle::grace::readonly_tip(&self.account_id, cx))
                .on_click(move |_, window, cx| {
                    let row = row.clone();
                    this.update(cx, |v, cx| v.ask(row, window, cx)).ok();
                })
        };
        QueueRow::new(SharedString::from(format!("scheduled-{}", row.id)))
            .avatar(initials, ColorToken::Pine100, ColorToken::Pine700)
            .to(
                if to_empty {
                    m::mail_no_recipients().to_owned()
                } else {
                    row.to.clone()
                },
                to_empty,
            )
            .time(
                format_when_long(row.epoch_ms, now_ms, style),
                ColorToken::Brass700,
            )
            .tag(tag, ColorToken::Pine700)
            .subject(subject.clone(), subject_muted)
            .preview(preview, ColorToken::FgMuted)
            .trailing(cancel)
            .accessibility_label(subject)
            .theme(theme)
    }

    fn dialog(&self, theme: Theme, cx: &mut Context<Self>) -> Option<ConfirmDialog> {
        let row = self.pending.as_ref()?;
        let confirm = cx.listener(|this, _: &(), window, cx| this.confirm(window, cx));
        let close = cx.listener(|this, _: &(), _, cx| this.close(cx));
        let subject = if row.subject.is_empty() {
            m::mail_compose_no_subject().to_owned()
        } else {
            row.subject.clone()
        };
        Some(
            ConfirmDialog::new(
                "scheduled-cancel-confirm",
                m::mail_scheduled_cancel_title(),
                m::mail_scheduled_cancel_confirm(),
            )
            .open(true)
            .danger()
            .icon(IconName::Snoozed)
            .subtitle(subject)
            .cancel_label(m::mail_scheduled_cancel_keep())
            .busy(self.cancelling)
            .error(self.error.clone())
            .child(
                div()
                    .font_family(FONT_SANS.name)
                    .text_size(px(14.0))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(Text::new(
                        "body".into(),
                        m::mail_scheduled_cancel_body().into(),
                    )),
            )
            .theme(theme)
            .on_confirm(move |window, cx| confirm(&(), window, cx))
            .on_close(move |window, cx| close(&(), window, cx)),
        )
    }
}

impl Render for ScheduledView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let core = core(cx);
        let resource = core.scheduled().get(&self.account_id);
        let query = self.search.read(cx).value().to_string();
        let searching = !query.trim().is_empty();
        let count = core.scheduled().count(&self.account_id);
        let refreshing = resource.is_busy() && resource.data().is_some();
        let this = cx.entity().downgrade();
        let header = queue::header(
            "scheduled",
            m::mailbox_folder_scheduled(),
            count,
            refreshing,
            {
                let this = this.clone();
                move |_, cx| {
                    this.update(cx, |v, cx| v.refresh(cx)).ok();
                }
            },
            theme,
        );
        let body = match resource.data() {
            None => match resource.error() {
                Some(err) => queue::failed(
                    "scheduled-error",
                    m::mail_scheduled_load_failed(),
                    Some(err.to_string()),
                    {
                        let this = this.clone();
                        move |_, cx| {
                            this.update(cx, |v, cx| v.reload(cx)).ok();
                        }
                    },
                    theme,
                ),
                None => queue::loading(
                    "scheduled-skeleton",
                    self.account_id.clone(),
                    window,
                    cx,
                    theme,
                ),
            },
            Some(list) => {
                let rows: Vec<&ScheduledRow> = list
                    .iter()
                    .filter(|r| matches(&query, &[&r.subject, &r.snippet, &r.to]))
                    .collect();
                if rows.is_empty() {
                    queue::empty(
                        "scheduled-empty",
                        searching,
                        Artwork::Scheduled,
                        m::mail_scheduled_empty(),
                        m::mail_scheduled_empty_detail(),
                        m::mail_scheduled_no_matches(),
                        theme,
                    )
                } else {
                    let now_ms = jiff::Timestamp::now().as_millisecond();
                    let style = super::drafts_view::date_style(&core, &self.account_id);
                    let items: Vec<QueueRow> = rows
                        .iter()
                        .map(|r| self.row(r, now_ms, &style, theme, cx))
                        .collect();
                    ScrollArea::vertical("scheduled-scroll")
                        .track(&self.scroll)
                        .flex_1()
                        .min_h_0()
                        .theme(theme)
                        .child(div().flex().flex_col().children(items))
                        .into_any_element()
                }
            }
        };
        let dialog = self.dialog(theme, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .children(dialog)
    }
}
