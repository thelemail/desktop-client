use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, Role,
    StatefulInteractiveElement as _, Styled, Window, div,
};
use thelemail_core::account::settings::ReplyDefault;
use thelemail_core::mailbox::SystemFolder;
use thelemail_core::mailbox::present::{self, QuickAction};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{Align, DropdownMenu, MenuEntry, MenuItem, Placement, Popover};
use thelemail_ui::separator::Separator;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::phase::Phase;
use super::picker::{self, PickerKind};
use super::{PrintMessage, Reader, actions, snooze, tools};
use crate::mail::{Forward, Reply, ReplyAll};

pub const BAR_HEIGHT: f32 = 54.0;
const NARROW_REPLY: f32 = 920.0;
const NARROW_REPLIES: f32 = 840.0;
const NARROW_TEXT: f32 = 740.0;

#[derive(Clone, Copy)]
enum ReplyKind {
    One,
    All,
}

fn reply_order(default: ReplyDefault) -> [ReplyKind; 2] {
    match default {
        ReplyDefault::Reply => [ReplyKind::One, ReplyKind::All],
        ReplyDefault::All => [ReplyKind::All, ReplyKind::One],
    }
}

fn reply_buttons(
    reader: &Reader,
    prefix: &'static str,
    compact: [bool; 2],
    theme: Theme,
    cx: &Context<Reader>,
) -> Vec<AnyElement> {
    let lock = crate::lifecycle::grace::readonly_tip(&reader.account_id, cx);
    let ready = reader.phase == Phase::Ready;
    reply_order(reader.reply_default(cx))
        .into_iter()
        .enumerate()
        .map(|(i, kind)| {
            let (icon, label) = match kind {
                ReplyKind::One => (IconName::Reply, m::mail_reader_reply()),
                ReplyKind::All => (IconName::ReplyAll, m::mail_reader_reply_all()),
            };
            let id = match kind {
                ReplyKind::One => format!("{prefix}-reply"),
                ReplyKind::All => format!("{prefix}-reply-all"),
            };
            let mut button = Button::new(gpui_kit::ElementId::Name(id.into()))
                .variant(if i == 0 {
                    Variant::Primary
                } else {
                    Variant::Neutral
                })
                .icon(icon)
                .theme(theme)
                .disabled(!ready)
                .locked(lock.clone())
                .on_click(move |_, window, cx| match kind {
                    ReplyKind::One => window.dispatch_action(Box::new(Reply), cx),
                    ReplyKind::All => window.dispatch_action(Box::new(ReplyAll), cx),
                });
            button = if compact[i] {
                button
                    .size(Size::Icon)
                    .tooltip(label)
                    .accessibility_label(label)
            } else {
                button.size(Size::Sm).label(label)
            };
            button.into_any_element()
        })
        .collect()
}

fn forward_button(
    id: &'static str,
    compact: bool,
    ready: bool,
    lock: Option<String>,
    theme: Theme,
) -> AnyElement {
    let button = Button::new(id)
        .variant(Variant::Neutral)
        .icon(IconName::Forward)
        .theme(theme)
        .disabled(!ready)
        .locked(lock)
        .on_click(|_, window, cx| window.dispatch_action(Box::new(Forward), cx));
    if compact {
        button
            .size(Size::Icon)
            .tooltip(m::mail_reader_forward())
            .accessibility_label(m::mail_reader_forward())
            .into_any_element()
    } else {
        button
            .size(Size::Sm)
            .label(m::mail_reader_forward())
            .into_any_element()
    }
}

pub fn picker_popover(
    reader: &mut Reader,
    kind: PickerKind,
    id: impl Into<gpui_kit::ElementId>,
    target: Option<String>,
    trigger: Button,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let key = target
        .clone()
        .or_else(|| reader.open.as_ref().map(|o| o.id.clone()))
        .unwrap_or_default();
    let open = reader.picker_open(kind, &key);
    let body = reader.picker_shown(kind, &key).then(|| match kind {
        PickerKind::Snooze => snooze::content(reader, theme, cx),
        _ => reader
            .picker
            .as_ref()
            .and_then(|p| p.collection.clone())
            .map(|entity| entity.into_any_element())
            .unwrap_or_else(|| div().into_any_element()),
    });
    let this = cx.entity().downgrade();
    Popover::new(id)
        .open(open, move |want, window, cx| {
            this.update(cx, |r, cx| {
                if want {
                    r.open_picker(kind, target.clone(), window, cx);
                } else {
                    r.close_picker(window, cx);
                }
            })
            .ok();
        })
        .placement(Placement::Bottom)
        .align(Align::End)
        .width(picker::WIDTH)
        .label(match kind {
            PickerKind::Move => m::mail_reader_move_to(),
            PickerKind::Label => m::mail_list_labels(),
            PickerKind::Snooze => m::mail_snooze_until(),
        })
        .theme(theme)
        .trigger(move |open, toggle, focus| {
            trigger
                .expanded(open)
                .track_focus(&focus)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    toggle(window, cx)
                })
        })
        .content(move |_| body.unwrap_or_else(|| div().into_any_element()))
        .into_any_element()
}

pub fn render(
    reader: &mut Reader,
    theme: Theme,
    _window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let Some(open) = &reader.open else {
        return div().into_any_element();
    };
    let id = open.id.clone();
    let row = open.row.clone();
    let caps = present::caps_for(&reader.folder);
    let width = reader.column_width();
    let workspace = reader.reply_workspace();
    let compact_text = width > 0.0 && width <= NARROW_TEXT;
    let compact_replies = width > 0.0 && width <= NARROW_REPLIES;
    let compact_other = width > 0.0 && width <= NARROW_REPLY;
    let this = cx.entity().downgrade();
    let (prev, next) = reader.list.read(cx).neighbours(&id);
    let lock = crate::lifecycle::grace::readonly_tip(&reader.account_id, cx);
    let text_button = |id: &'static str, icon: IconName, label: &'static str| {
        let button = Button::new(id)
            .ghost()
            .icon(icon)
            .theme(theme)
            .locked(lock.clone());
        if compact_text {
            button
                .size(Size::Icon)
                .tooltip(label)
                .accessibility_label(label)
        } else {
            button.size(Size::Sm).label(label)
        }
    };
    let icon_button = |id: &'static str, icon: IconName, label: &'static str| {
        Button::new(id)
            .ghost()
            .size(Size::Icon)
            .icon(icon)
            .tooltip(label)
            .accessibility_label(label)
            .theme(theme)
    };
    let quick = |action: QuickAction| {
        let this = this.clone();
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
            this.update(cx, |r, cx| actions::quick(r, action, window, cx))
                .ok();
        }
    };

    let mut bar = div()
        .id("reader-bar")
        .role(Role::Toolbar)
        .aria_label(m::desktop_a11y_message_actions())
        .h(px(BAR_HEIGHT))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.0))
        .px(px(16.0))
        .overflow_hidden()
        .bg(theme.color(ColorToken::Bg))
        .border_b_1()
        .border_color(theme.color(ColorToken::BorderSoft));
    if caps.reply {
        bar = bar
            .children(reply_buttons(
                reader,
                "reader-bar",
                [compact_replies, compact_other || compact_replies],
                theme,
                cx,
            ))
            .child(forward_button(
                "reader-bar-forward",
                compact_replies,
                reader.phase == Phase::Ready,
                lock.clone(),
                theme,
            ))
            .child(
                div()
                    .h(px(22.0))
                    .mx(px(6.0))
                    .child(Separator::vertical().theme(theme)),
            );
    }
    if caps.archive {
        bar = bar.child(
            text_button(
                "reader-archive",
                IconName::Archive,
                m::mail_action_archive(),
            )
            .on_click(quick(QuickAction::Archive)),
        );
    }
    if caps.snooze {
        let trigger = text_button("reader-snooze", IconName::Snoozed, m::mail_reader_snooze());
        bar = bar.child(picker_popover(
            reader,
            PickerKind::Snooze,
            "reader-snooze-popover",
            None,
            trigger,
            theme,
            cx,
        ));
    }
    if caps.unsnooze {
        let this = this.clone();
        let target = id.clone();
        bar = bar.child(
            text_button(
                "reader-unsnooze",
                IconName::Alarm,
                m::mail_reader_unsnooze(),
            )
            .on_click(move |_, window, cx| {
                this.update(cx, |r, cx| actions::unsnooze(r, &target, window, cx))
                    .ok();
            }),
        );
    }
    if caps.moves {
        let trigger = text_button("reader-move", IconName::FolderMove, m::mail_reader_move())
            .accessibility_label(m::mail_reader_move_to());
        bar = bar.child(picker_popover(
            reader,
            PickerKind::Move,
            "reader-move-popover",
            None,
            trigger,
            theme,
            cx,
        ));
    }
    if caps.labels {
        let trigger = text_button("reader-labels", IconName::Label, m::mail_list_labels());
        bar = bar.child(picker_popover(
            reader,
            PickerKind::Label,
            "reader-labels-popover",
            None,
            trigger,
            theme,
            cx,
        ));
    }
    if caps.restore {
        bar = bar.child(
            icon_button("reader-restore", IconName::Undo, m::mail_action_restore())
                .locked(lock.clone())
                .on_click(quick(QuickAction::Restore)),
        );
    }
    if caps.trash {
        bar = bar.child(
            icon_button("reader-trash", IconName::Trash, m::common_delete())
                .variant(Variant::GhostDanger)
                .locked(lock.clone())
                .on_click(quick(QuickAction::Trash)),
        );
    }
    if caps.delete {
        bar = bar.child(
            icon_button(
                "reader-delete",
                IconName::Trash,
                m::mail_action_delete_forever(),
            )
            .variant(Variant::GhostDanger)
            .locked(lock.clone())
            .on_click(quick(QuickAction::Delete)),
        );
    }
    let mut more: Vec<MenuEntry> = Vec::new();
    if caps.mark_read
        && let Some(row) = &row
    {
        let this = this.clone();
        let (label, icon) = if row.unread {
            (m::mail_action_mark_read(), IconName::Read)
        } else {
            (m::mail_action_mark_unread(), IconName::Inbox)
        };
        more.push(MenuEntry::Item(MenuItem::new(label).icon(icon).on_select(
            move |window, cx| {
                this.update(cx, |r, cx| actions::quick(r, QuickAction::Read, window, cx))
                    .ok();
            },
        )));
    }
    if reader.folder.is(SystemFolder::Snoozed) && !caps.unsnooze {
        let this = this.clone();
        let target = id.clone();
        more.push(MenuEntry::Item(
            MenuItem::new(m::mail_reader_unsnooze())
                .icon(IconName::Alarm)
                .on_select(move |window, cx| {
                    this.update(cx, |r, cx| actions::unsnooze(r, &target, window, cx))
                        .ok();
                }),
        ));
    }
    if !more.is_empty() {
        more.push(MenuEntry::Separator);
    }
    {
        let this = this.clone();
        more.push(MenuEntry::Item(
            MenuItem::new(m::mail_reader_view_headers())
                .icon(IconName::Code)
                .on_select(move |window, cx| {
                    this.update(cx, |r, cx| r.open_headers(window, cx)).ok();
                }),
        ));
    }
    more.push(MenuEntry::Item(
        MenuItem::new(m::mail_reader_print())
            .icon(IconName::Print)
            .shortcut(if cfg!(target_os = "macos") {
                "⌘P"
            } else {
                "Ctrl+P"
            })
            .disabled(!reader.printable())
            .on_select(|window, cx| window.dispatch_action(Box::new(PrintMessage), cx)),
    ));
    let target = reader.print_target().map(|(row, _)| row);
    let block = target.as_ref().is_some_and(tools::can_block);
    let report = target.as_ref().is_some_and(tools::can_report);
    if block || report {
        more.push(MenuEntry::Separator);
    }
    if block {
        let this = this.clone();
        more.push(MenuEntry::Item(
            MenuItem::new(m::mail_reader_block_sender())
                .icon(IconName::BlockPerson)
                .on_select(move |_, cx| {
                    this.update(cx, |r, cx| r.open_block(cx)).ok();
                }),
        ));
    }
    if report {
        let this = this.clone();
        more.push(MenuEntry::Item(
            MenuItem::new(m::mail_reader_report())
                .icon(IconName::Spam)
                .danger()
                .on_select(move |_, cx| {
                    this.update(cx, |r, cx| r.open_report(cx)).ok();
                }),
        ));
    }
    {
        bar = bar.child(
            DropdownMenu::new("reader-more")
                .trigger(move |open, toggle, focus| {
                    Button::new("reader-more-trigger")
                        .ghost()
                        .size(Size::Icon)
                        .icon(IconName::More)
                        .tooltip(m::mail_reader_more())
                        .accessibility_label(m::mail_reader_more())
                        .expanded(open)
                        .track_focus(&focus)
                        .theme(theme)
                        .on_click(move |_, window, cx| toggle(window, cx))
                })
                .entries(more)
                .align(Align::End)
                .theme(theme),
        );
    }
    let step = |forward: bool| {
        let this = this.clone();
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
            this.update(cx, |r, cx| r.step(forward, window, cx)).ok();
        }
    };
    if workspace {
        return bar.into_any_element();
    }
    bar.child(div().flex_1())
        .child(
            icon_button("reader-prev", IconName::Previous, m::mail_reader_previous())
                .disabled(prev.is_none())
                .on_click(step(false)),
        )
        .child(
            icon_button("reader-next", IconName::Next, m::mail_reader_next())
                .disabled(next.is_none())
                .on_click(step(true)),
        )
        .into_any_element()
}

pub fn reply_row(reader: &Reader, theme: Theme, cx: &Context<Reader>) -> AnyElement {
    div()
        .mt(px(30.0))
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .children(reply_buttons(
            reader,
            "reader-foot",
            [false, false],
            theme,
            cx,
        ))
        .child(forward_button(
            "reader-foot-forward",
            false,
            reader.phase == Phase::Ready,
            crate::lifecycle::grace::readonly_tip(&reader.account_id, cx),
            theme,
        ))
        .into_any_element()
}
