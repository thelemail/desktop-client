use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement as _, Styled, Text, accesskit,
    div,
};
use thelemail_core::api::messages::Sort;
use thelemail_core::mailbox::present::{BulkAction, bulk_actions, caps_for};
use thelemail_core::mailbox::{MailFolder, SystemFolder};
use thelemail_i18n::m;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{Checkbox, Chip, Mark, SegmentOption, Segmented, SegmentedSize};
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{Align, DropdownMenu, MenuEntry, MenuItem, Placement, Popover};
use thelemail_ui::skeleton::Skeleton;
use thelemail_ui::spinner::Spinner;
use thelemail_ui::text::TextTokens as _;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS, RADIUS_CONTROL};
use thelemail_ui::zoom::px;

use super::MessageList;
use crate::mail::picker::{self, Kind};

const MIN_HEIGHT: f32 = 54.0;
const NARROW: f32 = 400.0;
const TIGHT: f32 = 340.0;
const FILTER_WIDTH: f32 = 256.0;

fn bulk_icon(action: BulkAction) -> (IconName, &'static str) {
    match action {
        BulkAction::Read => (IconName::Read, m::mail_list_mark_read()),
        BulkAction::Restore => (IconName::Undo, m::mail_action_restore()),
        BulkAction::Archive => (IconName::Archive, m::mail_action_archive()),
        BulkAction::Move => (IconName::FolderMove, m::mail_reader_move_to()),
        BulkAction::Labels => (IconName::Label, m::mail_list_labels()),
        BulkAction::Spam => (IconName::Spam, m::mail_action_report_spam()),
        BulkAction::Trash => (IconName::Trash, m::mail_action_trash()),
        BulkAction::Delete => (IconName::Trash, m::mail_action_delete_forever()),
    }
}

fn bulk_bar(list: &MessageList, theme: Theme, cx: &mut Context<MessageList>) -> AnyElement {
    let c = |t| theme.color(t);
    let this = cx.entity().downgrade();
    let ids = list
        .layout
        .row_ids(&list.snapshot.rows, list.sticky_row.as_ref());
    let mark = list.selection.mark(ids);
    let matching = list.selection.matching();
    let count = match matching {
        Some(found) => m::mail_list_selected_all_matching(found.count.units, list.view_name(cx)),
        None => m::mail_list_selected(list.selection.len() as u64),
    };
    let toggle = {
        let this = this.clone();
        Checkbox::new("mail-bulk-all")
            .mark(if mark == Mark::On {
                Mark::On
            } else {
                Mark::Mixed
            })
            .accessibility_label(if mark == Mark::On {
                m::mail_list_clear_selection()
            } else {
                m::mail_list_select_all()
            })
            .theme(theme)
            .on_change(move |_, _, cx| {
                this.update(cx, |l, cx| l.toggle_all(cx)).ok();
            })
    };
    let lock = crate::lifecycle::grace::readonly_tip(&list.account_id, cx);
    let actions = bulk_actions(caps_for(&list.folder), matching.is_some()).map(|action| {
        let (icon, label) = bulk_icon(action);
        let danger = action == BulkAction::Delete;
        let button = Button::new(ElementId::Name(format!("mail-bulk-{action:?}").into()))
            .variant(if danger {
                Variant::GhostDanger
            } else {
                Variant::Ghost
            })
            .size(Size::IconSm)
            .tooltip(label)
            .accessibility_label(label)
            .theme(theme)
            .locked(lock.clone().filter(|_| action != BulkAction::Read))
            .content(Icon::hidden(icon).size(16.0).color(c(if danger {
                ColorToken::Danger700
            } else {
                ColorToken::FgMuted
            })));
        let kind = match action {
            BulkAction::Move => Some(Kind::Move),
            BulkAction::Labels => Some(Kind::Label),
            _ => None,
        };
        let this = this.clone();
        match kind {
            Some(kind) => {
                let open = list.bulk_picker_open(kind);
                let body = list.bulk_picker_shown(kind);
                let change = this.clone();
                Popover::new(ElementId::Name(
                    format!("mail-bulk-picker-{action:?}").into(),
                ))
                .open(open, move |want, window, cx| {
                    change
                        .update(cx, |l, cx| {
                            if want {
                                l.open_bulk_picker(kind, window, cx);
                            } else {
                                l.close_bulk_picker(window, cx);
                            }
                        })
                        .ok();
                })
                .placement(Placement::Bottom)
                .align(Align::End)
                .width(picker::WIDTH)
                .label(label)
                .theme(theme)
                .trigger(move |open, toggle, focus| {
                    button
                        .expanded(open)
                        .track_focus(&focus)
                        .on_click(move |_, window, cx| toggle(window, cx))
                })
                .content(move |_| match body {
                    Some(entity) => entity.into_any_element(),
                    None => div().into_any_element(),
                })
                .into_any_element()
            }
            None => button
                .on_click(move |_, window, cx| {
                    this.update(cx, |l, cx| l.bulk(action, window, cx)).ok();
                })
                .into_any_element(),
        }
    });
    let narrow = list.width <= NARROW;
    div()
        .id("mail-bulk-bar")
        .flex_none()
        .min_h(px(MIN_HEIGHT))
        .flex()
        .items_center()
        .gap(px(if narrow { 0.0 } else { 4.0 }))
        .pl(px(if narrow { 12.0 } else { 16.0 }))
        .pr(px(if narrow { 4.0 } else { 10.0 }))
        .border_b_1()
        .border_color(c(ColorToken::BorderSoft))
        .bg(c(ColorToken::Pine100))
        .child(div().flex_none().pr(px(6.0)).child(toggle))
        .child(
            div()
                .id("count")
                .role(Role::Status)
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .mr(px(if narrow { 2.0 } else { 6.0 }))
                .font_family(FONT_SANS.name)
                .text_size(px(13.0 * FONT_SANS.size_adjust))
                .font_weight(FontWeight(600.0))
                .text_color(c(ColorToken::AccentForeground))
                .child(Text::new("text".into(), count.into()))
                .a11y_state(false, false)
                .live(accesskit::Live::Polite),
        )
        .children(actions)
        .into_any_element()
}

pub fn render(list: &MessageList, theme: Theme, cx: &mut Context<MessageList>) -> AnyElement {
    if !list.selection.is_empty() {
        return bulk_bar(list, theme, cx);
    }
    let c = |t| theme.color(t);
    let width = list.width;
    let this = cx.entity().downgrade();
    let title = match list.title(cx) {
        Some(name) => div()
            .id("mail-list-title")
            .role(Role::Heading)
            .aria_level(1)
            .aria_label(name.clone())
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(name)
            .into_any_element(),
        None => Skeleton::new("mail-list-title-wait")
            .w(px(96.0))
            .h(14.0)
            .radius(RADIUS_CONTROL)
            .theme(theme)
            .into_any_element(),
    };
    let count = list.unread_count(cx).filter(|_| width > NARROW).map(|n| {
        Badge::count("mail-list-count", n as usize)
            .tone(BadgeTone::Brand)
            .theme(theme)
    });
    let heading = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_w_0()
        .flex_shrink(1.0)
        .pl(px(5.0))
        .font_family(FONT_SANS.name)
        .text_size(px(19.0 * FONT_SANS.size_adjust))
        .font_weight(FontWeight(580.0))
        .text_color(c(ColorToken::FgStrong))
        .child(title)
        .children(count);

    let unread = list.query.unread;
    let seg = Segmented::new(
        "mail-list-show",
        vec![
            SegmentOption::new("all", m::mail_list_all()),
            SegmentOption::new("unread", m::mail_list_filter_unread()),
        ],
    )
    .size(SegmentedSize::Sm)
    .label(m::mail_list_show())
    .value(Some(if unread { "unread" } else { "all" }))
    .theme(theme)
    .on_change({
        let this = this.clone();
        move |value, _, cx| {
            this.update(cx, |l, cx| {
                let mut q = l.query.clone();
                q.unread = value.as_ref() == "unread";
                l.set_query(q, cx);
            })
            .ok();
        }
    });

    let icon_size = if width <= NARROW {
        Size::IconXs
    } else {
        Size::IconSm
    };
    let refreshing = list.refreshing();
    let refresh = Button::new("mail-list-refresh")
        .ghost()
        .size(icon_size)
        .tooltip(m::mail_refresh())
        .accessibility_label(m::mail_refresh())
        .busy(refreshing)
        .theme(theme)
        .content(if refreshing {
            Spinner::new("mail-list-refresh-spin", 16.0, c(ColorToken::FgMuted)).into_any_element()
        } else {
            Icon::hidden(IconName::Sync)
                .size(16.0)
                .color(c(ColorToken::FgMuted))
                .into_any_element()
        })
        .on_click({
            let this = this.clone();
            move |_, window, cx| {
                this.update(cx, |l, cx| l.refresh(window, cx)).ok();
            }
        });

    let select_all = Button::new("mail-list-select-all")
        .ghost()
        .size(icon_size)
        .tooltip(m::mail_list_select_all())
        .accessibility_label(m::mail_list_select_all())
        .theme(theme)
        .content(
            Icon::hidden(IconName::Task)
                .size(16.0)
                .color(c(ColorToken::FgMuted)),
        )
        .on_click({
            let this = this.clone();
            move |_, _, cx| {
                this.update(cx, |l, cx| l.toggle_all(cx)).ok();
            }
        });

    let sort = list.view.sort;
    let sort_item = |value: Sort, label: &'static str, icon: IconName| {
        let this = this.clone();
        MenuItem::new(label)
            .icon(icon)
            .radio(sort == value)
            .on_select(move |_, cx| {
                this.update(cx, |l, cx| {
                    let mut q = l.query.clone();
                    q.sort = value;
                    l.set_query(q, cx);
                })
                .ok();
            })
    };
    let sort_menu = DropdownMenu::new("mail-list-sort")
        .width(220.0)
        .align(Align::End)
        .theme(theme)
        .entries([
            MenuEntry::Label(m::mail_list_sort_by().into()),
            sort_item(Sort::Newest, m::mailbox_sort_newest(), IconName::Down).into(),
            sort_item(Sort::Oldest, m::mailbox_sort_oldest(), IconName::Up).into(),
        ])
        .trigger(move |open, toggle, focus| {
            Button::new("mail-list-sort-trigger")
                .ghost()
                .size(icon_size)
                .icon(IconName::Sort)
                .tooltip(m::mail_list_sort())
                .accessibility_label(m::mail_list_sort())
                .expanded(open)
                .track_focus(&focus)
                .theme(theme)
                .on_click(move |_, window, cx| toggle(window, cx))
        });

    let active = list.view.active_filters();
    let query = list.query.clone();
    let starred_folder = list.folder == MailFolder::System(SystemFolder::Starred);
    let collection = match &list.folder {
        MailFolder::Folder(_) => Some((IconName::Folder, m::mail_view_only_folder())),
        MailFolder::Label(_) => Some((IconName::Label, m::mail_view_only_label())),
        MailFolder::System(_) => None,
    };
    let filter = Popover::new("mail-list-filter")
        .label(m::mail_list_filter_aria())
        .width(FILTER_WIDTH)
        .align(Align::End)
        .theme(theme)
        .trigger(move |open, toggle, focus| {
            let badge = (active > 0).then(|| {
                div()
                    .absolute()
                    .top(px(-1.0))
                    .right(px(-1.0))
                    .min_w(px(15.0))
                    .h(px(15.0))
                    .px(px(4.0))
                    .face(
                        Face::new(theme.color(ColorToken::Pine600))
                            .edge_width(theme.color(ColorToken::Bg), 2.0),
                    )
                    .flex()
                    .items_center()
                    .justify_center()
                    .figures(9.5)
                    .font_weight(FontWeight(600.0))
                    .text_color(theme.color(ColorToken::PrimaryFg))
                    .child(active.to_string())
            });
            let label = if active > 0 {
                SharedString::from(m::mail_list_filters_active(active as u64))
            } else {
                SharedString::from(m::mail_list_filter())
            };
            div()
                .relative()
                .child(
                    Button::new("mail-list-filter-trigger")
                        .ghost()
                        .size(icon_size)
                        .icon(IconName::Settings)
                        .tooltip(m::mail_list_filter())
                        .accessibility_label(label)
                        .expanded(open)
                        .track_focus(&focus)
                        .theme(theme)
                        .on_click(move |_, window, cx| toggle(window, cx)),
                )
                .children(badge)
        })
        .content({
            let this = this.clone();
            move |_| filter_panel(query, collection, starred_folder, active, theme, this)
        });

    let narrow = width <= NARROW;
    div()
        .flex_none()
        .min_h(px(MIN_HEIGHT))
        .flex()
        .items_center()
        .gap(px(if narrow { 2.0 } else { 4.0 }))
        .pt(px(6.0))
        .pb(px(6.0))
        .pl(px(if narrow { 8.0 } else { 10.0 }))
        .pr(px(if narrow { 6.0 } else { 9.0 }))
        .border_b_1()
        .border_color(c(ColorToken::BorderSoft))
        .bg(c(ColorToken::Bg))
        .child(heading)
        .child(
            div()
                .flex_none()
                .ml_auto()
                .pl(px(8.0))
                .when(width > TIGHT, |el| el.child(seg)),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(if narrow { 0.0 } else { 4.0 }))
                .pl(px(if narrow { 0.0 } else { 2.0 }))
                .child(refresh)
                .child(select_all)
                .child(sort_menu)
                .child(filter),
        )
        .into_any_element()
}

fn filter_panel(
    query: crate::router::MailQuery,
    collection: Option<(IconName, &'static str)>,
    starred_folder: bool,
    active: usize,
    theme: Theme,
    this: gpui_kit::WeakEntity<MessageList>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let toggle = |name: &'static str, label: &'static str, icon: IconName, on: bool| {
        let this = this.clone();
        Chip::new(name, label)
            .leading(Icon::hidden(icon).size(15.0).color(c(ColorToken::FgMuted)))
            .pressed(on, move |pressed, _, cx| {
                this.update(cx, |l, cx| {
                    let mut q = l.query.clone();
                    match name {
                        "mail-filter-unread" => q.unread = pressed,
                        "mail-filter-starred" => q.starred = pressed,
                        "mail-filter-attach" => q.attach = pressed,
                        _ => q.direct = pressed,
                    }
                    l.set_query(q, cx);
                })
                .ok();
            })
            .theme(theme)
    };
    let head = div()
        .flex()
        .items_center()
        .justify_between()
        .mb(px(9.0))
        .child(
            div()
                .font_family(FONT_SANS.name)
                .text_size(px(12.0 * FONT_SANS.size_adjust))
                .font_weight(FontWeight(600.0))
                .text_color(c(ColorToken::FgMuted))
                .child(Text::new("head".into(), m::mail_list_filter().into())),
        )
        .when(active > 0, |el| {
            let this = this.clone();
            el.child(
                div()
                    .font_family(FONT_SANS.name)
                    .text_size(px(12.0 * FONT_SANS.size_adjust))
                    .child(
                        Link::new("mail-filter-clear", m::mail_list_clear_all())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |l, cx| {
                                    let mut q = l.query.clone();
                                    q.clear_filters();
                                    q.direct = false;
                                    l.set_query(q, cx);
                                })
                                .ok();
                            }),
                    ),
            )
        });
    let cap = div()
        .mx(px(2.0))
        .mt(px(2.0))
        .mb(px(8.0))
        .font_family(FONT_SANS.name)
        .text_size(px(11.0 * FONT_SANS.size_adjust))
        .font_weight(FontWeight(600.0))
        .text_color(c(ColorToken::FgMuted))
        .child(Text::new(
            "cap".into(),
            m::mail_list_show_only().to_uppercase().into(),
        ));
    let chips = div()
        .flex()
        .flex_wrap()
        .gap(px(7.0))
        .child(toggle(
            "mail-filter-unread",
            m::mail_list_filter_unread(),
            IconName::Inbox,
            query.unread,
        ))
        .when(!starred_folder, |el| {
            el.child(toggle(
                "mail-filter-starred",
                m::mail_list_filter_starred(),
                IconName::Starred,
                query.starred,
            ))
        })
        .child(toggle(
            "mail-filter-attach",
            m::mail_list_filter_attach(),
            IconName::Attach,
            query.attach,
        ))
        .when_some(collection, |el, (icon, label)| {
            el.child(toggle("mail-filter-direct", label, icon, query.direct))
        });
    div()
        .flex()
        .flex_col()
        .child(head)
        .child(cap)
        .child(chips)
        .into_any_element()
}
