use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Text, accesskit, div, relative,
};
use thelemail_i18n::m;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::artwork::Artwork;
use thelemail_ui::choice::{Chip, ChipSize, SegmentOption, Segmented};
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::text::marked;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

use thelemail_core::search::{
    CoverageView, DimensionCoverage, Gap, SHOWN_DIMENSIONS, Similar, SimilarStatus, worst,
};
use thelemail_embed::Failure;
use thelemail_search::types::dimension;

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

fn dimension_label(dim: i64) -> &'static str {
    match dim {
        dimension::METADATA => m::mail_search_dim_metadata(),
        dimension::BODY => m::mail_search_dim_body(),
        dimension::ATTACHMENT_METADATA => m::mail_search_dim_attachment_names(),
        dimension::SEMANTIC => m::mail_search_dim_meaning(),
        dimension::OCR => m::desktop_search_dim_ocr(),
        _ => m::mail_search_dim_attachment_text(),
    }
}

fn gap_label(gap: Gap, count: i64) -> String {
    let count = count.to_string();
    match gap {
        Gap::Waiting => m::mail_search_gap_waiting(count),
        Gap::Locked => m::mail_search_gap_locked(count),
        Gap::Failed => m::mail_search_gap_failed(count),
        Gap::TooLarge => m::mail_search_gap_too_large(count),
        Gap::Unsupported => m::mail_search_gap_unsupported(count),
        Gap::Password => m::mail_search_gap_password(count),
        Gap::Partial => m::mail_search_gap_partial(count),
        Gap::Timeout => m::mail_search_gap_timeout(count),
    }
}

fn dimension_line(d: &DimensionCoverage) -> String {
    m::mail_search_coverage(
        dimension_label(d.dimension),
        d.done.to_string(),
        d.total.to_string(),
    )
}

pub fn coverage_line(view: &CoverageView) -> Option<String> {
    if !view.inventory_done {
        return Some(m::mail_search_inventory().to_owned());
    }
    worst(view).map(dimension_line)
}

fn retryable(view: &CoverageView) -> bool {
    view.dimensions.iter().any(|d| {
        d.gaps
            .iter()
            .any(|(g, n)| *n > 0 && matches!(g, Gap::Failed | Gap::Timeout))
    })
}

fn coverage_rows(
    list: &MessageList,
    view: &CoverageView,
    theme: Theme,
    cx: &mut Context<MessageList>,
) -> Option<gpui_kit::Div> {
    let line = coverage_line(view)?;
    let this = cx.entity().downgrade();
    let shown: Vec<DimensionCoverage> = view
        .dimensions
        .iter()
        .filter(|d| SHOWN_DIMENSIONS.contains(&d.dimension))
        .cloned()
        .collect();
    let open = list.coverage_open;
    let toggle = this.clone();
    let head = row(theme)
        .pb(px(8.0))
        .child(
            Icon::hidden(IconName::Privacy)
                .size(13.0)
                .color(theme.color(ColorToken::FgMuted)),
        )
        .child(
            text(13.0, theme, ColorToken::FgMuted)
                .min_w_0()
                .child(Text::new("mail-search-coverage".into(), line.into())),
        )
        .when(!shown.is_empty(), |el| {
            el.child(
                Link::new(
                    "mail-search-coverage-details",
                    m::mail_search_coverage_details(),
                )
                .theme(theme)
                .on_click(move |_, _, cx| {
                    toggle
                        .update(cx, |l, cx| {
                            l.coverage_open = !l.coverage_open;
                            cx.notify();
                        })
                        .ok();
                }),
            )
            .child(
                Icon::hidden(if open {
                    IconName::Collapse
                } else {
                    IconName::Expand
                })
                .size(12.0)
                .color(theme.color(ColorToken::Link)),
            )
        });
    let details = open.then(|| {
        let account = list.account_id.clone();
        let retry = retryable(view).then(|| {
            let this = this.clone();
            Link::new("mail-search-coverage-retry", m::common_retry())
                .theme(theme)
                .on_click(move |_, window, cx| {
                    let account = account.clone();
                    this.update(cx, |l, cx| {
                        let core = MessageList::core(cx);
                        if let Err(err) = thelemail_core::attachment_text::retry(&core, &account) {
                            tracing::warn!("search: retrying the index failed: {err}");
                        }
                        thelemail_core::attachment_text::kick(&core, &account);
                        thelemail_core::mirror::request_backfill(&core, &account);
                        l.retry(window, cx);
                    })
                    .ok();
                })
        });
        div()
            .id("mail-search-coverage-list")
            .role(Role::List)
            .flex()
            .flex_col()
            .gap(px(4.0))
            .px(px(31.0))
            .pb(px(10.0))
            .children(shown.into_iter().map(|d| {
                div()
                    .id(("mail-search-dim-row", d.dimension as usize))
                    .role(Role::ListItem)
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(text(12.5, theme, ColorToken::Fg).child(Text::new(
                        ("mail-search-dim", d.dimension as usize).into(),
                        dimension_line(&d).into(),
                    )))
                    .children(d.gaps.iter().filter(|(_, n)| *n > 0).map(|(gap, n)| {
                        text(12.5, theme, ColorToken::FgMuted).child(Text::new(
                            ("mail-search-gap", *gap as usize).into(),
                            gap_label(*gap, *n).into(),
                        ))
                    }))
            }))
            .children(retry)
    });
    Some(div().flex().flex_col().child(head).children(details))
}

pub fn similar_line(similar: &Similar) -> Option<&'static str> {
    match similar.status {
        SimilarStatus::TooLong => return Some(m::mail_search_related_too_long()),
        SimilarStatus::Preparing => return Some(m::mail_search_related_preparing()),
        SimilarStatus::Failed => return Some(m::mail_search_related_failed()),
        SimilarStatus::Unavailable(Failure::Memory) => {
            return Some(m::settings_search_meaning_no_memory());
        }
        SimilarStatus::Unavailable(_) => return Some(m::desktop_search_meaning_unsupported()),
        SimilarStatus::Ready => {}
    }
    if similar.rebuilding {
        return Some(m::mail_search_related_rebuilding());
    }
    if similar.capped > 0 {
        return Some(m::mail_search_related_capped());
    }
    if similar.incomplete > 0 {
        return Some(m::mail_search_related_incomplete());
    }
    match (similar.main, similar.groups > 0) {
        (true, true) => Some(m::mail_search_related_similar()),
        (true, false) => Some(m::mail_search_related_empty()),
        (false, true) => Some(m::mail_search_related_note()),
        (false, false) => None,
    }
}

fn similar_retry(similar: &Similar) -> bool {
    !matches!(
        similar.status,
        SimilarStatus::Ready | SimilarStatus::TooLong
    )
}

fn similar_row(
    list: &MessageList,
    similar: &Similar,
    theme: Theme,
    cx: &mut Context<MessageList>,
) -> Option<gpui_kit::Div> {
    let line = similar_line(similar)?;
    let retry = similar_retry(similar).then(|| {
        let this = cx.entity().downgrade();
        let account = list.account_id.clone();
        let unavailable = matches!(similar.status, SimilarStatus::Unavailable(_));
        Link::new("mail-search-similar-retry", m::common_retry())
            .theme(theme)
            .on_click(move |_, window, cx| {
                let account = account.clone();
                this.update(cx, |l, cx| {
                    if unavailable {
                        let core = MessageList::core(cx);
                        let _guard = cx.global::<crate::services::Services>().runtime().enter();
                        if let Err(err) = thelemail_core::semantic::retry(&core, &account) {
                            tracing::warn!("search: retrying meaning search failed: {err}");
                        }
                    }
                    l.retry(window, cx);
                })
                .ok();
            })
    });
    Some(
        row(theme)
            .pb(px(8.0))
            .flex_wrap()
            .child(
                Icon::hidden(IconName::Info)
                    .size(13.0)
                    .color(theme.color(ColorToken::FgMuted)),
            )
            .child(
                text(13.0, theme, ColorToken::FgMuted)
                    .id("mail-search-similar")
                    .role(Role::Status)
                    .min_w_0()
                    .child(Text::new("text".into(), line.into()))
                    .a11y_state(false, false)
                    .live(accesskit::Live::Polite),
            )
            .children(retry),
    )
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
        Some(s) if snap.loaded && s.groups == 0 && s.similar.as_ref().is_some_and(|r| r.main) => {
            m::mail_search_related_no_exact().into()
        }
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
            Icon::hidden(IconName::Search)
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

    let coverage = state
        .as_ref()
        .filter(|s| s.error.is_none() && !s.failed)
        .and_then(|s| s.coverage.clone())
        .and_then(|view| coverage_rows(list, &view, theme, cx));
    let similar = state
        .as_ref()
        .filter(|s| s.error.is_none() && !s.failed && snap.loaded)
        .and_then(|s| s.similar.clone())
        .and_then(|similar| similar_row(list, &similar, theme, cx));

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
        .children(coverage)
        .children(similar)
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
        None if state.incomplete > 0 || state.coverage.as_ref().is_some_and(|c| !c.complete) => {
            EmptyState::new("mail-search-empty", m::mail_search_none_indexed())
                .description(m::mail_search_none_indexed_detail())
        }
        None => EmptyState::new("mail-search-empty", m::mail_no_matches())
            .description(m::mail_list_search_none()),
    };
    div()
        .flex_1()
        .child(empty.artwork(Artwork::Search).theme(theme))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use thelemail_core::search::coverage_of;
    use thelemail_search::types::coverage;

    #[test]
    fn listing_comes_before_any_count() {
        let view = coverage_of(&[(dimension::METADATA, coverage::COMPLETE, 3)], false);
        assert_eq!(
            coverage_line(&view).as_deref(),
            Some(m::mail_search_inventory())
        );
    }

    #[test]
    fn the_dimension_missing_most_is_named() {
        let view = coverage_of(
            &[
                (dimension::METADATA, coverage::COMPLETE, 10),
                (dimension::BODY, coverage::COMPLETE, 4),
                (dimension::BODY, coverage::PENDING, 6),
                (dimension::ATTACHMENT_TEXT, coverage::FAILED, 1),
            ],
            true,
        );
        assert_eq!(
            coverage_line(&view),
            Some(m::mail_search_coverage(
                m::mail_search_dim_body(),
                "4",
                "10"
            ))
        );
        assert!(retryable(&view));
    }

    #[test]
    fn full_coverage_shows_no_line() {
        let view = coverage_of(&[(dimension::BODY, coverage::COMPLETE, 2)], true);
        assert_eq!(coverage_line(&view), None);
        assert!(!retryable(&view));
    }
}
