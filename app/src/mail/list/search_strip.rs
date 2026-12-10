use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Text, accesskit, div, relative,
};
use thelemail_i18n::m;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::choice::{Chip, ChipSize, SegmentOption, Segmented};
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::text::marked;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

use super::{ListEvent, MessageList, SearchSort};
use crate::mail::search::logic;

const MIN_HEIGHT: f32 = 54.0;

fn sort_value(sort: SearchSort) -> &'static str {
    match sort {
        SearchSort::Relevance => "relevance",
        SearchSort::Newest => "newest",
        SearchSort::Oldest => "oldest",
    }
}

fn text(size: f32, theme: Theme, tone: ColorToken) -> gpui_kit::Div {
    div()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
        .line_height(relative(1.4))
        .text_color(theme.color(tone))
}

fn row(theme: Theme) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .min_w_0()
        .px(px(12.0))
        .text_color(theme.color(ColorToken::FgMuted))
}

pub fn render(list: &MessageList, theme: Theme, cx: &mut Context<MessageList>) -> AnyElement {
    let Some(committed) = list.search.clone() else {
        return div().into_any_element();
    };
    let core = MessageList::core(cx);
    let state = core.mailbox().search_state(&list.account_id, &list.view);
    let snap = &list.snapshot;
    let status: SharedString = match &state {
        Some(s) if s.error.is_some() => m::mail_search_query_invalid().into(),
        Some(s) if s.failed => m::mail_search_failed().into(),
        Some(s) if snap.loaded => {
            let groups = s.groups.max(0) as u64;
            m::mail_search_count(groups, groups.to_string()).into()
        }
        _ => m::mail_list_searching().into(),
    };
    let this = cx.entity().downgrade();
    let sort = Segmented::new(
        "mail-search-sort",
        vec![
            SegmentOption::new("relevance", m::mail_search_sort_relevance()),
            SegmentOption::new("newest", m::mail_search_sort_newest()),
            SegmentOption::new("oldest", m::mail_search_sort_oldest()),
        ],
    )
    .value(Some(sort_value(committed.sort)))
    .label(m::mail_search_sort_label())
    .theme(theme)
    .on_change({
        let this = this.clone();
        move |value, window, cx| {
            let sort = match value.as_ref() {
                "newest" => SearchSort::Newest,
                "oldest" => SearchSort::Oldest,
                _ => SearchSort::Relevance,
            };
            this.update(cx, |l, cx| l.search_sort(sort, window, cx))
                .ok();
        }
    });
    let head = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_h(px(MIN_HEIGHT))
        .pl(px(12.0))
        .pr(px(9.0))
        .child(
            Icon::hidden(IconName::MagnifyingGlass)
                .size(14.0)
                .color(theme.color(ColorToken::FgMuted)),
        )
        .child(
            text(13.5, theme, ColorToken::FgStrong)
                .id("mail-search-status")
                .role(Role::Status)
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(Text::new("text".into(), status))
                .a11y_state(false, false)
                .live(accesskit::Live::Polite),
        )
        .child(div().flex_none().child(sort));

    let query = committed.text.clone();
    let chips = state
        .as_ref()
        .and_then(|s| {
            s.parsed
                .as_ref()
                .map(|p| logic::chips(p, &query, &s.resolved))
        })
        .unwrap_or_default();
    let chip_row = (!chips.is_empty()).then(|| {
        row(theme)
            .pb(px(8.0))
            .overflow_x_hidden()
            .children(chips.into_iter().enumerate().map(|(i, chip)| {
                let next = logic::without(&query, chip.range);
                let emit = this.clone();
                let many = (chip.kind == logic::ChipKind::Label && chip.matches > 1).then(|| {
                    text(12.0, theme, ColorToken::FgMuted).child(Text::new(
                        ("mail-search-many", i).into(),
                        m::mail_search_label_many(chip.matches as u64, chip.matches.to_string())
                            .into(),
                    ))
                });
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        Chip::new(("mail-search-chip", i), chip.text.clone())
                            .size(ChipSize::Sm)
                            .danger(chip.negated)
                            .on_remove(m::mail_search_chip_remove(&chip.text), move |_, cx| {
                                let next = next.clone();
                                emit.update(cx, |_, cx| cx.emit(ListEvent::Search(next)))
                                    .ok();
                            })
                            .theme(theme),
                    )
                    .children(many)
            }))
    });

    let suggestions = state
        .as_ref()
        .map(|s| s.suggestions.clone())
        .unwrap_or_default();
    let suggest_row = (!suggestions.is_empty()).then(|| {
        row(theme)
            .pb(px(8.0))
            .flex_wrap()
            .child(text(13.0, theme, ColorToken::FgMuted).child(Text::new(
                "mail-search-did-you-mean".into(),
                m::mail_search_did_you_mean().into(),
            )))
            .children(suggestions.into_iter().enumerate().map(|(i, s)| {
                let next = logic::replace_range(&query, s.range, &s.replacement);
                let emit = this.clone();
                Link::new(("mail-search-suggest", i), s.replacement)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let next = next.clone();
                        emit.update(cx, |_, cx| cx.emit(ListEvent::Search(next)))
                            .ok();
                    })
            }))
    });

    let error_row = state.as_ref().and_then(|s| s.error.clone()).map(|error| {
        let bad = logic::bytes(&query, error.range);
        div()
            .id("mail-search-error")
            .role(Role::Alert)
            .flex()
            .flex_col()
            .gap(px(4.0))
            .px(px(12.0))
            .pb(px(8.0))
            .child(
                text(13.0, theme, ColorToken::Danger700)
                    .flex_1()
                    .min_w_0()
                    .child(Text::new(
                        "text".into(),
                        logic::error_message(&error).into(),
                    )),
            )
            .when(bad.end > bad.start, |el| {
                el.child(
                    text(13.0, theme, ColorToken::Fg)
                        .id("query")
                        .role(Role::Label)
                        .aria_value(query.clone())
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(marked(query.clone(), &[bad], &theme)),
                )
            })
            .a11y_state(false, false)
            .live(accesskit::Live::Assertive)
    });

    div()
        .flex_none()
        .flex()
        .flex_col()
        .border_b_1()
        .border_color(theme.color(ColorToken::BorderSoft))
        .bg(theme.color(ColorToken::Bg))
        .child(head)
        .children(chip_row)
        .children(suggest_row)
        .children(error_row)
        .into_any_element()
}

pub fn empty(list: &MessageList, theme: Theme, cx: &mut Context<MessageList>) -> AnyElement {
    let core = MessageList::core(cx);
    let state = core
        .mailbox()
        .search_state(&list.account_id, &list.view)
        .unwrap_or_default();
    if state.failed {
        let this = cx.entity().downgrade();
        return div()
            .flex_1()
            .child(
                LoadState::error("mail-search-failed", m::mail_search_failed())
                    .theme(theme)
                    .on_retry(move |_, window, cx| {
                        this.update(cx, |l, cx| l.retry(window, cx)).ok();
                    }),
            )
            .into_any_element();
    }
    let empty = match &state.error {
        Some(error) => EmptyState::new("mail-search-empty", m::mail_search_query_invalid())
            .description(logic::error_message(error)),
        None if state.incomplete > 0 => {
            EmptyState::new("mail-search-empty", m::mail_search_none_indexed())
                .description(m::mail_search_none_indexed_detail())
        }
        None => EmptyState::new("mail-search-empty", m::mail_no_matches())
            .description(m::mail_list_search_none()),
    };
    div()
        .flex_1()
        .child(empty.icon(IconName::MagnifyingGlass).theme(theme))
        .into_any_element()
}
