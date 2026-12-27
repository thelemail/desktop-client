use std::sync::Arc;
use thelemail_ui::artwork::Artwork;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::InputState;
use gpui_kit::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, Styled, Window, div,
};
use thelemail_core::drafts::row::{DraftRow, matches};
use thelemail_core::{Core, drafts};
use thelemail_i18n::dates::{DateStyle, format_row_time};
use thelemail_i18n::m;
use thelemail_ui::avatar::initials;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::queue_row::QueueRow;
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;

use super::compose::ComposeHost;
use super::queue;
use crate::services::Services;

pub struct DraftsView {
    account_id: String,
    search: Entity<InputState>,
    compose: Entity<ComposeHost>,
    scroll: ScrollHandle,
}

pub fn new(
    account_id: String,
    search: Entity<InputState>,
    compose: Entity<ComposeHost>,
    cx: &mut App,
) -> Entity<DraftsView> {
    cx.new(|_| DraftsView {
        account_id,
        search,
        compose,
        scroll: ScrollHandle::new(),
    })
}

fn core(cx: &App) -> Arc<Core> {
    cx.global::<Services>().core().clone()
}

pub(super) fn date_style(core: &Core, account_id: &str) -> DateStyle {
    core.account().date_style(account_id)
}

impl DraftsView {
    fn reload(&self, cx: &mut App) {
        let core = core(cx);
        let account = self.account_id.clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { drafts::load(&core, &account).await });
    }

    fn refresh(&self, cx: &mut App) {
        let core = core(cx);
        let _guard = cx.global::<Services>().runtime().enter();
        drafts::refresh(&core, &self.account_id);
    }

    fn more(&self, window: &mut Window, cx: &mut Context<Self>) {
        let core = core(cx);
        let account = self.account_id.clone();
        let work = cx
            .global::<Services>()
            .runtime()
            .spawn(async move { drafts::load_more(&core, &account).await });
        cx.spawn_in(window, async move |_, cx| {
            if !matches!(work.await, Ok(Ok(()))) {
                cx.update(|window, cx| {
                    Toasts::push(window, cx, Toast::error(m::mail_drafts_load_failed()));
                })
                .ok();
            }
        })
        .detach();
    }

    fn open(&self, id: String, window: &mut Window, cx: &mut App) {
        self.compose
            .update(cx, |host, cx| host.open_draft(id, window, cx));
    }

    fn discard(&self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if crate::lifecycle::grace::blocked(&self.account_id, window, cx) {
            return;
        }
        self.compose
            .update(cx, |host, cx| host.close_draft(&id, cx));
        let core = core(cx);
        let account = self.account_id.clone();
        let work = cx
            .global::<Services>()
            .runtime()
            .spawn(async move { drafts::discard(&core, &account, &id).await });
        cx.spawn_in(window, async move |_, cx| {
            let toast = match work.await {
                Ok(Ok(())) => Toast::success(m::mail_drafts_discarded()),
                _ => Toast::error(m::mail_drafts_discard_failed()),
            };
            cx.update(|window, cx| {
                Toasts::push(window, cx, toast);
            })
            .ok();
        })
        .detach();
    }

    fn row(
        &self,
        row: &DraftRow,
        now_ms: i64,
        style: &DateStyle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> QueueRow {
        let id = row.id.clone();
        let this = cx.entity().downgrade();
        let open = self.compose.read(cx).is_draft_open(&row.id, cx);
        let (subject, subject_muted) = if row.unreadable {
            (m::store_drafts_fallback_subject().to_owned(), true)
        } else if row.subject.is_empty() {
            (m::mail_compose_no_subject().to_owned(), true)
        } else {
            (crate::mail::list::one_line(&row.subject, &[]).0, false)
        };
        let preview = if row.unreadable {
            m::store_preview_fallback_snippet().to_owned()
        } else if row.snippet.trim().is_empty() {
            m::mail_drafts_no_content().to_owned()
        } else {
            crate::mail::list::one_line(&row.snippet, &[]).0
        };
        let to_empty = row.to.is_empty();
        let initials = if row.unreadable {
            "!".to_owned()
        } else if row.subject.trim().is_empty() {
            "D".to_owned()
        } else {
            initials(Some(&row.subject), None)
        };
        let (time, tone) = if row.local {
            (
                m::mail_compose_not_saved().to_owned(),
                ColorToken::Danger700,
            )
        } else {
            (
                format_row_time(row.epoch_ms, now_ms, style),
                ColorToken::FgMuted,
            )
        };
        let trash = {
            let this = this.clone();
            let id = id.clone();
            Button::new(SharedString::from(format!("draft-discard-{}", row.id)))
                .variant(Variant::GhostDanger)
                .size(Size::IconSm)
                .tooltip(m::mail_drafts_discard())
                .accessibility_label(m::mail_drafts_discard())
                .theme(theme)
                .locked(crate::lifecycle::grace::readonly_tip(&self.account_id, cx))
                .content(
                    Icon::hidden(IconName::Trash)
                        .size(16.0)
                        .color(theme.color(ColorToken::Danger700)),
                )
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let id = id.clone();
                    this.update(cx, |v, cx| v.discard(id, window, cx)).ok();
                })
        };
        QueueRow::new(SharedString::from(format!("draft-{}", row.id)))
            .avatar(initials, ColorToken::Brass100, ColorToken::Brass700)
            .to(
                if to_empty {
                    m::mail_no_recipients().to_owned()
                } else {
                    row.to.clone()
                },
                to_empty,
            )
            .time(time, tone)
            .tag(m::mail_drafts_tag(), ColorToken::Danger700)
            .subject(subject.clone(), subject_muted)
            .preview(preview, ColorToken::FgMuted)
            .attachments(row.attachment_count)
            .trailing(trash)
            .reveal_trailing_on_hover()
            .active(open)
            .accessibility_label(subject)
            .theme(theme)
            .on_click(move |_, window, cx| {
                let id = id.clone();
                this.update(cx, |v, cx| v.open(id, window, cx)).ok();
            })
    }
}

impl Render for DraftsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let core = core(cx);
        let resource = core.drafts().get(&self.account_id);
        let query = self.search.read(cx).value().to_string();
        let searching = !query.trim().is_empty();
        let count = core.counts().data(&self.account_id).map(|c| c.drafts);
        let refreshing = resource.is_busy() && resource.data().is_some();
        let this = cx.entity().downgrade();
        let header = queue::header(
            "drafts",
            m::mailbox_folder_drafts(),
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
                    "drafts-error",
                    m::mail_drafts_load_failed(),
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
                    "drafts-skeleton",
                    self.account_id.clone(),
                    window,
                    cx,
                    theme,
                ),
            },
            Some(list) => {
                let rows: Vec<&DraftRow> = list
                    .rows
                    .iter()
                    .filter(|r| matches(&query, &[&r.subject, &r.snippet, &r.to]))
                    .collect();
                if rows.is_empty() {
                    queue::empty(
                        "drafts-empty",
                        searching,
                        Artwork::Drafts,
                        m::mail_drafts_empty(),
                        m::mail_drafts_empty_detail(),
                        m::mail_drafts_no_matches(),
                        theme,
                    )
                } else {
                    let now_ms = jiff::Timestamp::now().as_millisecond();
                    let style = date_style(&core, &self.account_id);
                    let items: Vec<QueueRow> = rows
                        .iter()
                        .map(|r| self.row(r, now_ms, &style, theme, cx))
                        .collect();
                    let more = list.next_cursor.is_some().then(|| {
                        let this = this.clone();
                        div().flex().justify_center().p(px(14.0)).child(
                            Button::new("drafts-more")
                                .variant(Variant::Neutral)
                                .size(Size::Sm)
                                .label(m::mail_load_more())
                                .busy(core.drafts().loading_more(&self.account_id))
                                .theme(theme)
                                .on_click(move |_, window, cx| {
                                    this.update(cx, |v, cx| v.more(window, cx)).ok();
                                }),
                        )
                    });
                    ScrollArea::vertical("drafts-scroll")
                        .track(&self.scroll)
                        .flex_1()
                        .min_h_0()
                        .theme(theme)
                        .child(div().flex().flex_col().children(items).children(more))
                        .into_any_element()
                }
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
    }
}
