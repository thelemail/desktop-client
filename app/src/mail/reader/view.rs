use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Text, Toggled, Window,
    div, relative,
};
use thelemail_core::mailbox::body::BodyError;
use thelemail_core::mailbox::present::{self, LabelEntry};
use thelemail_core::mailbox::reader::conversation_labels;
use thelemail_core::mailbox::row::{Party, Recipient, RecipientKind};
use thelemail_core::mailbox::thread::{ThreadEntry, ThreadView};
use thelemail_core::mailbox::{MailFolder, MailRow, SystemFolder};
use thelemail_core::trust::MessageTrust;
use thelemail_i18n::dates::format_clock;
use thelemail_i18n::m;
use thelemail_render::{FoldEntry, FoldRow, fold_rows};
use thelemail_ui::a11y::{FocusRingExt as _, keyed_focus};
use thelemail_ui::badge::Badge;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::{Gesture, Icon, IconName, StateIcon, Tint};
use thelemail_ui::load_state::{LoadState, indicator};
use thelemail_ui::mail_chip::{LabelChip, LocationChip, collection_color};
use thelemail_ui::motion::{Moving as _, READER_CONTENT_IN};
use thelemail_ui::overlay::{Tip, Tooltipped as _};
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::skeleton::{BodyPending, Skeleton};
use thelemail_ui::state::INDICATOR_MIN;
use thelemail_ui::strip::{Strip, StripTone};
use thelemail_ui::text::tabular;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{
    ColorToken, FONT_MONO, FONT_SANS, RADIUS_AVATAR_FRACTION, RADIUS_CONTROL_COMPACT, RADIUS_SM,
};

use super::surface::SurfaceKey;
use super::web_body::PILL_BAND;
use super::{
    BodyState, Found, Reader, ThreadState, actions, attachments, blitz_body, find, invite, toolbar,
    web_body,
};
use crate::avatars;
use crate::mail::folders;
use crate::mail::trust::{MARK_HEIGHT, TrustMark};
use thelemail_i18n::dates::format_when_long;

const MEASURE: f32 = 760.0;
const PAD_X: f32 = 28.0;
const PAD_TOP: f32 = 26.0;
const SUBJECT: f32 = 23.0;
const EXPAND_ROOM: f32 = 120.0;
const LETTER_AVATAR: f32 = 34.0;
const OPEN_AVATAR: f32 = 42.0;
const ROW_AVATAR: f32 = 26.0;
const TRUST_SLOT: (f32, f32) = (1.0, MARK_HEIGHT);
const COMPACT_HEADER: f32 = 470.0;
const BODY_MIN: f32 = 220.0;
const SKELETON_LINES: usize = 12;
const QUOTE_INSET: f32 = 14.0;
const ROW_PAD: f32 = 4.0;

fn letter_width(reader: &Reader) -> f32 {
    reader.column_width().min(MEASURE + PAD_X * 2.0) - PAD_X * 2.0
}

pub fn fold_entries(view: &ThreadView) -> Vec<FoldEntry> {
    view.entries
        .iter()
        .map(|e| FoldEntry {
            id: Some(e.row.id.clone()),
            unread: e.row.unread,
            me: e.me,
        })
        .collect()
}

fn sans(size: f32) -> Div {
    div()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
}

fn mono(size: f32) -> Div {
    div()
        .font_family(FONT_MONO.name)
        .font_features(tabular())
        .text_size(px(size * FONT_MONO.size_adjust))
}

fn ellipsis(el: Div) -> Div {
    el.min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
}

fn eid(name: &'static str, key: &str) -> ElementId {
    ElementId::NamedChild(
        ElementId::Name(name.into()).into(),
        SharedString::from(key.to_owned()),
    )
}

fn short_when(epoch: i64, now: i64, reader: &Reader) -> String {
    let long = format_when_long(epoch, now, &reader.style);
    let today = format_when_long(now, now, &reader.style);
    if long.split_whitespace().next() == today.split_whitespace().next() {
        format_clock(epoch, &reader.style)
    } else {
        long
    }
}

fn folder_label(folder: &MailFolder, reader: &mut Reader, cx: &App) -> Option<String> {
    match folder {
        MailFolder::System(f) => Some(folders::name(*f).to_owned()),
        MailFolder::Folder(id) => reader.names(cx).folder(id),
        MailFolder::Label(_) => None,
    }
}

fn location_icon(folder: &MailFolder) -> IconName {
    match folder {
        MailFolder::System(SystemFolder::Inbox) => IconName::Inbox,
        MailFolder::System(SystemFolder::Archive) => IconName::BoxArchive,
        MailFolder::System(SystemFolder::Sent) => IconName::PaperPlane,
        MailFolder::System(SystemFolder::Snoozed) => IconName::AlarmClock,
        MailFolder::System(SystemFolder::Spam) => IconName::ShieldExclamation,
        MailFolder::System(SystemFolder::Trash) => IconName::TrashCan,
        _ => IconName::Folder,
    }
}

pub fn render(
    reader: &mut Reader,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let Some(open) = &reader.open else {
        return empty(theme);
    };
    let key = open.id.clone();
    match (&open.found, open.row.is_some()) {
        (Found::Missing, _) => return missing(reader, theme, cx),
        (Found::Failed, false) => {
            let this = cx.entity().downgrade();
            return centered(
                LoadState::error("reader-open-failed", m::mail_reader_open_failed())
                    .on_retry(move |_, window, cx| {
                        this.update(cx, |r, cx| r.retry(window, cx)).ok();
                    })
                    .theme(theme),
            );
        }
        (_, false) => {
            let shown = indicator(
                "reader-opening".into(),
                true,
                key.clone(),
                INDICATOR_MIN,
                window,
                cx,
            );
            return if shown {
                skeleton(theme)
            } else {
                div().size_full().into_any_element()
            };
        }
        _ => {}
    }
    let look = READER_CONTENT_IN.sample(eid("reader-in", &key), true, window, cx);
    let bar = toolbar::render(reader, theme, window, cx);
    let finder = find::bar(reader, theme, cx);
    let content = content(reader, theme, window, cx);
    let pill = reader.link_pill.clone().map(|url| link_pill(url, theme));
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(bar)
        .children(finder)
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    ScrollArea::vertical(eid("reader-scroll", &key))
                        .track(&reader.scroll)
                        .flex_1()
                        .min_h_0()
                        .theme(theme)
                        .child(
                            div()
                                .w_full()
                                .max_w(px(MEASURE + PAD_X * 2.0))
                                .mx_auto()
                                .px(px(PAD_X))
                                .pt(px(PAD_TOP))
                                .pb(px(48.0))
                                .look(&look)
                                .child(content),
                        ),
                )
                .children(pill),
        )
        .into_any_element()
}

fn link_pill(url: String, theme: Theme) -> AnyElement {
    let c = |t| theme.color(t);
    div()
        .absolute()
        .left(px(8.0))
        .bottom(px(4.0))
        .max_w(relative(0.7))
        .h(px(PILL_BAND - 8.0))
        .flex()
        .items_center()
        .px(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(c(ColorToken::BorderSoft))
        .bg(c(ColorToken::BgRaised))
        .child(
            sans(11.5)
                .text_color(c(ColorToken::FgMuted))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(Text::new("reader-link-pill".into(), url.into())),
        )
        .into_any_element()
}

fn centered(child: impl IntoElement) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(div().w_full().max_w(px(440.0)).child(child))
        .into_any_element()
}

fn empty(theme: Theme) -> AnyElement {
    let hint = |id: &'static str, keys: &'static str, text: &'static str| {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                mono(11.0)
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(theme.color(ColorToken::BorderSoft))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(Text::new("keys".into(), keys.into())),
            )
            .child(
                sans(12.5)
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(Text::new("text".into(), text.into())),
            )
    };
    centered(
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(18.0))
            .child(
                EmptyState::new("reader-empty", m::mail_reader_empty_title())
                    .icon(IconName::EnvelopeOpen)
                    .description(m::mail_reader_empty_detail())
                    .theme(theme),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(hint("reader-hint-move", "↑ ↓", m::mail_reader_hint_move()))
                    .child(hint("reader-hint-open", "↵", m::mail_reader_hint_open()))
                    .child(hint(
                        "reader-hint-compose",
                        "C",
                        m::mail_reader_hint_compose(),
                    )),
            ),
    )
}

fn missing(reader: &mut Reader, theme: Theme, cx: &mut Context<Reader>) -> AnyElement {
    let name = folder_label(&reader.folder.clone(), reader, cx)
        .unwrap_or_else(|| folders::name(SystemFolder::Inbox).to_owned());
    let this = cx.entity().downgrade();
    centered(
        EmptyState::new("reader-missing", m::mail_not_found())
            .icon(IconName::EnvelopeOpen)
            .description(m::mail_not_found_detail())
            .action(
                Button::new("reader-missing-back")
                    .tonal()
                    .icon(IconName::ArrowLeft)
                    .label(m::mail_back_to_folder(name))
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |r, cx| r.back_to_folder(cx)).ok();
                    }),
            )
            .theme(theme),
    )
}

fn skeleton(theme: Theme) -> AnyElement {
    let line = |i: usize, w: f32| {
        Skeleton::new(ElementId::NamedInteger("reader-sk-line".into(), i as u64))
            .w(relative(w))
            .h(13.0)
            .theme(theme)
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(toolbar::BAR_HEIGHT))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(16.0))
                .border_b_1()
                .border_color(theme.color(ColorToken::BorderSoft))
                .children((0..4).map(|i| {
                    Skeleton::new(ElementId::NamedInteger("reader-sk-pill".into(), i))
                        .w(px(if i == 0 { 84.0 } else { 32.0 }))
                        .h(30.0)
                        .radius(15.0)
                        .theme(theme)
                })),
        )
        .child(
            div()
                .w_full()
                .max_w(px(MEASURE + PAD_X * 2.0))
                .mx_auto()
                .px(px(PAD_X))
                .pt(px(PAD_TOP))
                .flex()
                .flex_col()
                .gap(px(13.0))
                .child(
                    mono(11.5)
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "reader-sk-decrypting".into(),
                            m::mail_skeleton_decrypting().into(),
                        )),
                )
                .child(
                    Skeleton::new("reader-sk-title")
                        .w(relative(0.62))
                        .h(24.0)
                        .theme(theme),
                )
                .child(
                    Skeleton::new("reader-sk-meta")
                        .w(relative(0.38))
                        .h(12.0)
                        .theme(theme),
                )
                .child(div().h(px(14.0)))
                .children((0..SKELETON_LINES).map(|i| {
                    let widths = [0.96, 0.88, 0.93, 0.71, 1.0, 0.82, 0.58, 0.9];
                    line(i, widths[i % widths.len()])
                })),
        )
        .into_any_element()
}

fn content(
    reader: &mut Reader,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let open = reader.open.as_ref().expect("open");
    let thread = open.thread().cloned();
    let row = open.row.clone().expect("row");
    let row = match thread
        .as_ref()
        .and_then(|t| t.entries.iter().find(|e| e.row.id == row.id))
    {
        Some(entry) if row.is_fallback() && !entry.row.is_fallback() => entry.row.clone(),
        _ => row,
    };
    let conversation = thread.as_ref().filter(|t| t.entries.len() > 1).cloned();
    let failed = matches!(open.thread, ThreadState::Failed);
    let pending = matches!(open.thread, ThreadState::Pending);
    let offline = open.offline;
    let mut column = div().flex().flex_col().w_full();
    column = column.child(header(
        reader,
        &row,
        thread.as_ref(),
        conversation.is_some(),
        theme,
        window,
        cx,
    ));
    if offline {
        column = column.child(
            div().mt(px(14.0)).child(
                Strip::new(
                    "reader-offline",
                    StripTone::Muted,
                    IconName::WifiSlash,
                    m::mail_list_offline(),
                )
                .theme(theme),
            ),
        );
    }
    if failed {
        let this = cx.entity().downgrade();
        column = column.child(
            div().mt(px(14.0)).child(
                Strip::new(
                    "reader-thread-failed",
                    StripTone::Warn,
                    IconName::TriangleExclamation,
                    m::mail_reader_thread_failed(),
                )
                .action(m::common_retry(), move |_, window, cx| {
                    this.update(cx, |r, cx| r.retry(window, cx)).ok();
                })
                .theme(theme),
            ),
        );
    }
    column = match conversation {
        Some(view) => column.child(conversation_view(reader, &view, theme, window, cx)),
        None => {
            let entry = thread
                .as_ref()
                .and_then(|t| t.entries.iter().find(|e| e.row.id == row.id))
                .cloned();
            column
                .child(letterhead(reader, &row, entry.as_ref(), theme, window, cx))
                .child(div().mt(px(22.0)).min_h(px(BODY_MIN)).child(body_slot(
                    reader,
                    &row.id,
                    letter_width(reader),
                    theme,
                    window,
                    cx,
                )))
                .children(
                    invite::cards(reader, &row.id, theme, cx)
                        .map(|cards| div().mt(px(18.0)).child(cards)),
                )
                .children(
                    attachments::list(reader, &row.id, theme, window, cx)
                        .map(|list| div().mt(px(18.0)).child(list)),
                )
        }
    };
    if let Some(inline) = reader.inline_reply() {
        column = column.child(inline);
    } else if present::caps_for(&reader.folder).reply && !pending && !reader.reply_workspace() {
        column = column.child(toolbar::reply_row(reader, theme, cx));
    }
    column.into_any_element()
}

fn header(
    reader: &mut Reader,
    row: &MailRow,
    thread: Option<&ThreadView>,
    conversation: bool,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let caps = present::caps_for(&reader.folder);
    let count = thread.map(|t| t.entries.len()).unwrap_or(0) as u64;
    let this = cx.entity().downgrade();
    let star = caps.star.then(|| {
        let this = this.clone();
        let id = row.id.clone();
        let focus = keyed_focus("reader-star-focus", window, cx);
        div()
            .id("reader-star")
            .role(Role::Button)
            .aria_label(if row.starred {
                m::mail_action_unstar()
            } else {
                m::mail_action_star()
            })
            .aria_toggled(if row.starred {
                Toggled::True
            } else {
                Toggled::False
            })
            .focus_ring(&focus, RADIUS_SM, window, cx)
            .flex_none()
            .ml(px(10.0))
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                this.update(cx, |r, cx| actions::star(r, &id, window, cx))
                    .ok();
            })
            .child(
                StateIcon::new("reader-star-icon", IconName::Star)
                    .active_icon(IconName::StarSolid)
                    .active(row.starred)
                    .gesture(Gesture::Spin)
                    .size(20.0)
                    .color(Tint::Token(if row.starred {
                        ColorToken::Brass500
                    } else {
                        ColorToken::FgFaint
                    })),
            )
    });
    let subject = present::plain_subject(&row.subject);
    let title =
        div()
            .relative()
            .flex()
            .items_start()
            .when(conversation, |el| el.pr(px(EXPAND_ROOM)))
            .child(
                sans(SUBJECT)
                    .id("reader-heading")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(subject.clone())
                    .track_focus(&reader.heading)
                    .min_w_0()
                    .font_weight(FontWeight::BOLD)
                    .line_height(relative(1.2))
                    .text_color(c(ColorToken::FgStrong))
                    .child(subject),
            )
            .when(count > 1, |el| {
                el.child(div().flex_none().ml(px(12.0)).mt(px(6.0)).child(
                    Badge::new("reader-thread-pill", m::mail_thread_pill(count)).theme(theme),
                ))
            })
            .children(star)
            .when(conversation, |el| {
                let expanded_all =
                    reader.open.as_ref().zip(thread).is_some_and(|(o, t)| {
                        t.entries.iter().all(|e| o.expanded.contains(&e.row.id))
                    });
                let this = this.clone();
                el.child(
                    div().absolute().top(px(4.0)).right(px(0.0)).child(
                        Button::new("reader-expand-all")
                            .ghost()
                            .size(Size::Sm)
                            .label(if expanded_all {
                                m::mail_thread_collapse_all()
                            } else {
                                m::mail_thread_expand_all()
                            })
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |r, cx| r.expand_all(!expanded_all, cx))
                                    .ok();
                            }),
                    ),
                )
            });

    let names = reader.names(cx);
    let location = present::shows_location(&row.folder, &reader.folder, false)
        .then(|| folder_label(&row.folder, reader, cx))
        .flatten()
        .map(|name| {
            LocationChip::new(
                "reader-location",
                location_icon(&row.folder),
                name.clone(),
                m::mail_location_in(&name),
            )
            .theme(theme)
        });
    let mut labels: Vec<(LabelEntry, bool)> =
        conversation_labels(row, thread.map(|t| t.entries.as_slice()))
            .into_iter()
            .filter_map(|chip| names.label(&chip.id).map(|e| (e, chip.partial)))
            .collect();
    labels.sort_by_key(|a| a.0.path.to_lowercase());
    let chips = labels.into_iter().map(|(entry, partial)| {
        let described = if partial {
            m::mail_label_chip_partial(&entry.path)
        } else {
            entry.path.clone()
        };
        LabelChip::new(
            eid("reader-label", &entry.id),
            entry.name.clone(),
            described,
        )
        .color(collection_color(entry.color.as_deref()))
        .partial(partial)
        .theme(theme)
    });
    let has_chips = location.is_some() || !names.labels.is_empty();
    let chip_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(5.0))
        .mt(px(10.0))
        .children(location)
        .children(chips);

    let note = snooze_note(reader, row, theme, cx);
    let replying = reader.presence_line().map(|line| {
        div().mt(px(12.0)).child(
            Strip::new("reader-presence", StripTone::Muted, IconName::Users, line).theme(theme),
        )
    });
    div()
        .flex()
        .flex_col()
        .child(title)
        .when(has_chips, |el| el.child(chip_row))
        .children(note)
        .children(replying)
        .into_any_element()
}

fn snooze_note(
    reader: &mut Reader,
    row: &MailRow,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> Option<AnyElement> {
    let until = row
        .snoozed_until
        .as_deref()
        .and_then(thelemail_core::mailbox::row::parse_epoch)?;
    let c = |t| theme.color(t);
    let snoozed = row.folder.is(SystemFolder::Snoozed);
    let text = if snoozed {
        m::mail_reader_snoozed_until(format_when_long(until, reader.now_ms, &reader.style))
    } else if row.returned_from_snooze(reader.now_ms) {
        m::mail_reader_came_back(
            format_when_long(until, reader.now_ms, &reader.style).to_lowercase(),
        )
    } else {
        return None;
    };
    let this = cx.entity().downgrade();
    let id = row.id.clone();
    Some(
        div()
            .mt(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                Icon::hidden(IconName::AlarmClock)
                    .size(13.0)
                    .color(c(ColorToken::Brass600)),
            )
            .child(
                sans(13.0)
                    .text_color(c(ColorToken::FgMuted))
                    .child(Text::new(eid("reader-snooze-note", &row.id), text.into())),
            )
            .when(snoozed, |el| {
                el.child(
                    Button::new("reader-note-unsnooze")
                        .ghost()
                        .size(Size::Sm)
                        .label(m::mail_reader_unsnooze())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            this.update(cx, |r, cx| actions::unsnooze(r, &id, window, cx))
                                .ok();
                        }),
                )
            })
            .into_any_element(),
    )
}

fn addresses(recipients: &[Recipient], kind: RecipientKind) -> String {
    recipients
        .iter()
        .filter(|r| r.kind == kind)
        .map(|r| r.address.clone())
        .collect::<Vec<_>>()
        .join(", ")
}

fn sender_name(row: &MailRow, me: bool) -> String {
    if me {
        m::mail_thread_you().to_owned()
    } else if row.from.is_empty() {
        row.from_addr.clone()
    } else {
        row.from.clone()
    }
}

fn parties(list: &[Party]) -> String {
    list.iter()
        .map(|p| p.address.clone())
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Head {
    Letter,
    Thread { me: bool },
}

fn who(
    row: &MailRow,
    entry: Option<&ThreadEntry>,
    head: Head,
    unsub: Option<AnyElement>,
    theme: Theme,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let c = |t| theme.color(t);
    let (thread, name) = match head {
        Head::Letter => (false, sender_name(row, false)),
        Head::Thread { me } => (true, sender_name(row, me)),
    };
    let line = |id: &'static str, text: String| {
        ellipsis(mono(12.0))
            .w_full()
            .text_color(c(ColorToken::FgMuted))
            .child(Text::new(id.into(), text.into()))
    };
    let to = if thread {
        addresses(&row.recipients, RecipientKind::To)
    } else {
        String::new()
    };
    let to = if to.is_empty() { row.to.clone() } else { to };
    let cc = if thread {
        addresses(&row.recipients, RecipientKind::Cc)
    } else {
        String::new()
    };
    let delivered = entry.and_then(|e| e.delivered_to.clone()).filter(|d| {
        let d = d.trim().to_lowercase();
        !d.is_empty()
            && !row
                .recipients
                .iter()
                .any(|r| r.address.trim().to_lowercase() == d)
    });
    let reply_to = row.reply_to.as_ref().filter(|l| !l.is_empty());
    let offsite = reply_to.is_some_and(|l| l.iter().any(|p| p.offsite));
    let det = div()
        .mt(px(3.0))
        .flex()
        .flex_wrap()
        .when(thread, |el| el.items_center().gap_x(px(8.0)))
        .when(!thread, |el| el.items_baseline().gap_x(px(7.0)))
        .gap_y(px(3.0))
        .min_w_0()
        .child(
            ellipsis(mono(if thread { 12.0 } else { 11.5 }))
                .max_w_full()
                .text_color(c(ColorToken::FgMuted))
                .child(Text::new("who-from".into(), row.from_addr.clone().into())),
        )
        .children(unsub)
        .child(line(
            "who-to",
            m::mail_thread_to(if to.is_empty() { "—".to_owned() } else { to }),
        ))
        .when(!cc.is_empty(), |el| {
            el.child(line("who-cc", m::mail_thread_cc(cc)))
        })
        .when_some(delivered, |el, d| {
            el.child(line(
                "who-delivered",
                m::mail_thread_delivered_to(d.trim().to_lowercase()),
            ))
        })
        .when_some(reply_to, |el, list| {
            let text = m::mail_thread_reply_to(parties(list));
            el.child(
                div()
                    .id(eid("reader-reply-to", &row.id))
                    .w_full()
                    .min_w_0()
                    .child(
                        ellipsis(mono(12.0))
                            .text_color(c(if offsite {
                                ColorToken::Warning700
                            } else {
                                ColorToken::FgMuted
                            }))
                            .when(offsite, |el| el.font_weight(FontWeight::SEMIBOLD))
                            .child(Text::new("who-reply-to".into(), text.into())),
                    )
                    .when(offsite, |el| {
                        el.tip(
                            Tip::new(
                                eid("reader-reply-to-tip", &row.id),
                                m::mail_thread_reply_to_offsite(),
                            )
                            .theme(theme),
                            None,
                            window,
                            cx,
                        )
                    }),
            )
        });
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            ellipsis(sans(14.5))
                .line_height(relative(1.3))
                .font_weight(FontWeight(if thread { 600.0 } else { 580.0 }))
                .text_color(c(ColorToken::FgStrong))
                .child(Text::new("who-name".into(), name.into())),
        )
        .child(det)
}

fn unsub_link(
    row: &MailRow,
    entry: Option<&ThreadEntry>,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> Option<AnyElement> {
    row.unsubscribe
        .as_ref()
        .and_then(thelemail_core::mailbox::unsubscribe::unsubscribe_method)?;
    let this = cx.entity().downgrade();
    let target = row.clone();
    let delivered = entry.and_then(|e| e.delivered_to.clone());
    Some(
        div()
            .flex_none()
            .font_family(FONT_SANS.name)
            .text_size(px(12.0 * FONT_SANS.size_adjust))
            .underline()
            .child(
                Link::new(eid("reader-unsub", &row.id), m::mail_unsub_action())
                    .quiet()
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |r, cx| {
                            r.open_unsubscribe(&target, delivered.as_deref(), cx)
                        })
                        .ok();
                    }),
            )
            .into_any_element(),
    )
}

fn avatar(
    reader: &Reader,
    row: &MailRow,
    key: &'static str,
    size: f32,
    cx: &mut App,
) -> AnyElement {
    let bimi = row.bimi_domain.clone().unwrap_or_default();
    let who = thelemail_ui::avatar::sender(
        &row.from,
        &row.from_addr,
        row.sender_mismatch.then_some(row.from_addr.as_str()),
    );
    let message = avatars::Message {
        account_id: &reader.account_id,
        display: &row.from,
        address: &row.from_addr,
        attested: None,
        bimi_domain: &bimi,
    };
    let picture = avatars::picture(cx, &message, &who);
    thelemail_ui::avatar::Avatar::of(eid(key, &row.id), &who)
        .picture(picture)
        .label(who.from.clone())
        .size(size)
        .into_any_element()
}

fn trust_slot() -> Div {
    div().w(px(TRUST_SLOT.0)).h(px(TRUST_SLOT.1)).flex_none()
}

fn trust_of(reader: &Reader, id: &str) -> Option<Rc<MessageTrust>> {
    reader.open.as_ref()?.trust.get(id)?.shown()
}

fn trust_chip(
    reader: &Reader,
    id: &str,
    header_width: f32,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let Some(trust) = trust_of(reader, id) else {
        return trust_slot().into_any_element();
    };
    let address = trust.address.clone();
    let this = cx.entity().downgrade();
    TrustMark::chip(format!("reader-trust-{id}"), trust)
        .compact(header_width < COMPACT_HEADER)
        .theme(theme)
        .on_confirm(move |pending, _, cx| {
            let address = address.clone();
            if let Some(reader) = this.upgrade() {
                reader.update(cx, |r, cx| r.accept_key(address, pending, cx));
            }
        })
        .into_any_element()
}

fn letterhead(
    reader: &mut Reader,
    row: &MailRow,
    entry: Option<&ThreadEntry>,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let date = format_when_long(row.epoch, reader.now_ms, &reader.style);
    div()
        .mt(px(22.0))
        .flex()
        .items_start()
        .gap(px(12.0))
        .child(div().flex_none().mt(px(1.0)).child(avatar(
            reader,
            row,
            "reader-letter-avatar",
            LETTER_AVATAR,
            cx,
        )))
        .child({
            let unsub = unsub_link(row, entry, theme, cx);
            who(row, entry, Head::Letter, unsub, theme, window, cx)
        })
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(6.0))
                .child(
                    mono(11.5)
                        .text_color(c(ColorToken::FgMuted))
                        .child(Text::new(eid("reader-letter-date", &row.id), date.into())),
                )
                .child(trust_chip(reader, &row.id, letter_width(reader), theme, cx)),
        )
        .into_any_element()
}

fn conversation_view(
    reader: &mut Reader,
    view: &ThreadView,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let open = reader.open.as_ref().expect("open");
    let entries = fold_entries(view);
    let rows = fold_rows(&entries, &open.expanded, open.revealed);
    let expanded = open.expanded.clone();
    let mut list = div().mt(px(22.0)).flex().flex_col();
    let mut after: Option<bool> = None;
    for row in rows {
        let (el, open) = match row {
            FoldRow::Entry(i) => {
                let entry = &view.entries[i];
                if expanded.contains(&entry.row.id) {
                    (open_message(reader, entry, theme, window, cx), true)
                } else {
                    (collapsed(reader, entry, theme, window, cx), false)
                }
            }
            FoldRow::Fold { start, count } => (
                fold_row(view, start, count as u64, theme, window, cx),
                false,
            ),
        };
        let divider = after.map(|open| {
            theme.color(if open {
                ColorToken::BorderStrong
            } else {
                ColorToken::BorderSoft
            })
        });
        list = list.child(
            div()
                .when_some(divider, |el, color| el.border_t_1().border_color(color))
                .child(el),
        );
        after = Some(open);
    }
    list.into_any_element()
}

fn fold_row(
    view: &ThreadView,
    start: usize,
    count: u64,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let mut senders: Vec<(String, String)> = Vec::new();
    for e in view.entries.iter().skip(start).take(count as usize) {
        let key = if e.me {
            String::new()
        } else {
            e.row.from_addr.to_lowercase()
        };
        if !senders.iter().any(|(k, _)| *k == key) {
            senders.push((key, sender_name(&e.row, e.me)));
        }
    }
    let senders = senders
        .into_iter()
        .map(|(_, name)| name)
        .collect::<Vec<_>>()
        .join(", ");
    let this = cx.entity().downgrade();
    let group = SharedString::from(format!("reader-fold-{start}"));
    let focus = keyed_focus(
        ElementId::NamedInteger("reader-fold-focus".into(), start as u64),
        window,
        cx,
    );
    let spoken = format!("{}, {senders}", m::mail_thread_older(count));
    div()
        .id(ElementId::NamedInteger("reader-fold".into(), start as u64))
        .role(Role::Button)
        .aria_label(spoken)
        .aria_expanded(false)
        .focus_ring(&focus, 0.0, window, cx)
        .group(group.clone())
        .flex()
        .items_center()
        .pt(px(11.0))
        .pb(px(12.0))
        .px(px(ROW_PAD))
        .cursor_pointer()
        .hover(|s| s.bg(c(ColorToken::BgRaised)))
        .on_click(move |_, _, cx| {
            this.update(cx, |r, cx| r.reveal(cx)).ok();
        })
        .child(
            div().flex_none().w(px(40.0)).child(
                mono(11.5)
                    .size(px(ROW_AVATAR))
                    .rounded(px(ROW_AVATAR * RADIUS_AVATAR_FRACTION))
                    .border_1()
                    .border_dashed()
                    .border_color(c(ColorToken::BorderStrong))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(ColorToken::FgMuted))
                    .group_hover(group.clone(), |s| {
                        s.text_color(c(ColorToken::Link))
                            .border_color(c(ColorToken::Link))
                    })
                    .child(count.to_string()),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_baseline()
                .gap(px(8.0))
                .child(
                    sans(13.0)
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(ColorToken::FgMuted))
                        .group_hover(group, |s| s.text_color(c(ColorToken::Link)))
                        .child(m::mail_thread_older(count)),
                )
                .child(
                    ellipsis(sans(13.0))
                        .text_color(c(ColorToken::FgMuted))
                        .child(senders),
                ),
        )
        .into_any_element()
}

fn collapsed(
    reader: &mut Reader,
    entry: &ThreadEntry,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let row = &entry.row;
    let id = row.id.clone();
    let this = cx.entity().downgrade();
    let name = if !entry.me && row.is_fallback() {
        m::mailbox_fallback_encrypted_message().to_owned()
    } else {
        sender_name(row, entry.me)
    };
    let snippet = if row.is_fallback() {
        m::mail_reader_entry_failed().to_owned()
    } else {
        row.snippet.lines().next().unwrap_or_default().to_owned()
    };
    let time = short_when(row.epoch, reader.now_ms, reader);
    let focus = keyed_focus(eid("reader-collapsed-focus", &row.id), window, cx);
    let spoken = format!("{name}, {time}, {snippet}");
    div()
        .id(eid("reader-collapsed", &row.id))
        .role(Role::Button)
        .aria_label(spoken)
        .aria_expanded(false)
        .focus_ring(&focus, 0.0, window, cx)
        .flex()
        .items_start()
        .gap(px(14.0))
        .pt(px(13.0))
        .pb(px(14.0))
        .px(px(ROW_PAD))
        .cursor_pointer()
        .hover(|s| s.bg(c(ColorToken::BgRaised)))
        .on_click(move |_, _, cx| {
            this.update(cx, |r, cx| r.set_expanded(&id, true, cx)).ok();
        })
        .child(div().flex_none().mt(px(1.0)).child(avatar(
            reader,
            row,
            "reader-row-avatar",
            ROW_AVATAR,
            cx,
        )))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    ellipsis(sans(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(ColorToken::FgStrong))
                                        .child(name),
                                )
                                .when_some(trust_of(reader, &row.id), |el, trust| {
                                    el.child(
                                        TrustMark::fixed(format!("reader-trust-{}", row.id), trust)
                                            .theme(theme),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .when(row.attachment_count > 0, |el| {
                                    el.child(
                                        Icon::hidden(IconName::Paperclip)
                                            .size(13.0)
                                            .color(c(ColorToken::FgFaint)),
                                    )
                                })
                                .child(mono(11.5).text_color(c(ColorToken::FgMuted)).child(time)),
                        ),
                )
                .child(
                    ellipsis(sans(13.0))
                        .text_color(c(if row.is_fallback() {
                            ColorToken::Danger700
                        } else {
                            ColorToken::FgMuted
                        }))
                        .child(snippet),
                ),
        )
        .into_any_element()
}

fn open_message(
    reader: &mut Reader,
    entry: &ThreadEntry,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let row = &entry.row;
    let id = row.id.clone();
    let this = cx.entity().downgrade();
    let date = format_when_long(row.epoch, reader.now_ms, &reader.style);
    let caps = present::caps_for(&reader.folder);
    let names = reader.names(cx);
    let location = present::shows_location(&row.folder, &reader.folder, false)
        .then(|| folder_label(&row.folder, reader, cx))
        .flatten();
    let chips: Vec<_> = row
        .labels
        .iter()
        .filter_map(|l| names.label(l))
        .map(|entry| {
            LabelChip::new(
                eid("reader-entry-label", &format!("{}-{}", id, entry.id)),
                entry.name.clone(),
                entry.path.clone(),
            )
            .color(collection_color(entry.color.as_deref()))
            .theme(theme)
        })
        .collect();
    let unsub = (!entry.me)
        .then(|| unsub_link(row, Some(entry), theme, cx))
        .flatten();
    let head_focus = keyed_focus(eid("reader-open-head-focus", &row.id), window, cx);
    let head = div()
        .id(eid("reader-open-head", &row.id))
        .role(Role::Button)
        .aria_label(format!("{}, {date}", sender_name(row, entry.me)))
        .aria_expanded(true)
        .focus_ring(&head_focus, 0.0, window, cx)
        .flex()
        .items_start()
        .gap(px(13.0))
        .pt(px(18.0))
        .pb(px(12.0))
        .px(px(ROW_PAD))
        .cursor_pointer()
        .on_click({
            let this = this.clone();
            let id = id.clone();
            move |_, _, cx| {
                this.update(cx, |r, cx| r.set_expanded(&id, false, cx)).ok();
            }
        })
        .child(
            div()
                .flex_none()
                .child(avatar(reader, row, "reader-open-avatar", OPEN_AVATAR, cx)),
        )
        .child(who(
            row,
            Some(entry),
            Head::Thread { me: entry.me },
            unsub,
            theme,
            window,
            cx,
        ))
        .child(
            div()
                .flex_none()
                .pt(px(2.0))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .when(caps.moves && !row.is_fallback(), |el| {
                                    let trigger = Button::new(eid("reader-entry-move", &row.id))
                                        .ghost()
                                        .size(Size::IconXs)
                                        .icon(IconName::FolderArrowDown)
                                        .tooltip(m::mail_reader_move_to())
                                        .accessibility_label(m::mail_reader_move_to())
                                        .theme(theme);
                                    el.child(toolbar::picker_popover(
                                        reader,
                                        super::PickerKind::Move,
                                        eid("reader-entry-move-popover", &row.id),
                                        Some(id.clone()),
                                        trigger,
                                        theme,
                                        cx,
                                    ))
                                })
                                .when(caps.labels && !row.is_fallback(), |el| {
                                    let trigger =
                                        Button::new(eid("reader-entry-label-btn", &row.id))
                                            .ghost()
                                            .size(Size::IconXs)
                                            .icon(IconName::Tag)
                                            .tooltip(m::mail_list_labels())
                                            .accessibility_label(m::mail_list_labels())
                                            .theme(theme);
                                    el.child(toolbar::picker_popover(
                                        reader,
                                        super::PickerKind::Label,
                                        eid("reader-entry-label-popover", &row.id),
                                        Some(id.clone()),
                                        trigger,
                                        theme,
                                        cx,
                                    ))
                                }),
                        )
                        .child(mono(12.0).text_color(c(ColorToken::FgMuted)).child(date)),
                )
                .child(trust_chip(
                    reader,
                    &row.id,
                    letter_width(reader) - ROW_PAD * 2.0,
                    theme,
                    cx,
                )),
        );
    let has_chips = location.is_some() || !chips.is_empty();
    let body = if row.is_fallback() {
        failed_block(
            eid("reader-entry-failed", &row.id),
            m::mail_reader_entry_failed().into(),
            None,
            theme,
            cx,
        )
    } else {
        body_slot(
            reader,
            &row.id,
            letter_width(reader) - ROW_PAD * 2.0,
            theme,
            window,
            cx,
        )
    };
    let cards = invite::cards(reader, &row.id, theme, cx);
    let files = attachments::list(reader, &row.id, theme, window, cx);
    div()
        .id(eid("reader-open", &row.id))
        .flex()
        .flex_col()
        .child(head)
        .child(
            div()
                .pt(px(2.0))
                .pb(px(22.0))
                .px(px(ROW_PAD))
                .flex()
                .flex_col()
                .when(has_chips, |el| {
                    el.child(
                        div()
                            .mb(px(10.0))
                            .flex()
                            .flex_wrap()
                            .gap(px(5.0))
                            .children(location.map(|name| {
                                LocationChip::new(
                                    eid("reader-entry-loc", &row.id),
                                    location_icon(&row.folder),
                                    name.clone(),
                                    m::mail_location_in(&name),
                                )
                                .theme(theme)
                            }))
                            .children(chips),
                    )
                })
                .child(div().min_h(px(60.0)).child(body))
                .children(cards.map(|el| div().mt(px(14.0)).child(el)))
                .children(files.map(|el| {
                    div()
                        .mt(px(18.0))
                        .pt(px(18.0))
                        .border_t_1()
                        .border_color(c(ColorToken::BorderSoft))
                        .child(el)
                })),
        )
        .into_any_element()
}

fn failed_block(
    id: ElementId,
    text: SharedString,
    retry: Option<String>,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let mut state = LoadState::error(id, text).theme(theme);
    if let Some(target) = retry {
        let this = cx.entity().downgrade();
        state = state.on_retry(move |_, _, cx| {
            this.update(cx, |r, cx| r.retry_body(&target, cx)).ok();
        });
    }
    state.into_any_element()
}

fn body_error_text(err: &BodyError) -> SharedString {
    let detail = match err {
        BodyError::NotSavedOffline => m::mailbox_offline_not_saved().to_owned(),
        BodyError::Missing => m::mail_not_found().to_owned(),
        BodyError::SessionLost => m::mail_send_err_signed_out_title().to_owned(),
        BodyError::Decrypt(code) => code.clone(),
        BodyError::Failed(message) => message.clone(),
    };
    m::mail_reader_decrypt_failed(detail).into()
}

fn body_slot(
    reader: &mut Reader,
    id: &str,
    width: f32,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let state = reader
        .open
        .as_ref()
        .and_then(|o| o.bodies.get(id))
        .cloned()
        .unwrap_or(BodyState::Loading);
    let pending = matches!(state, BodyState::Loading);
    let shown = indicator(
        eid("reader-body-pending", id),
        pending,
        id.to_owned(),
        INDICATOR_MIN,
        window,
        cx,
    );
    match state {
        BodyState::Loading if shown => BodyPending::new(eid("reader-body-skeleton", id))
            .theme(theme)
            .into_any_element(),
        BodyState::Loading => div().into_any_element(),
        BodyState::Failed(err) => {
            let retry = (!matches!(err, BodyError::Missing)).then(|| id.to_owned());
            failed_block(
                eid("reader-body-failed", id),
                body_error_text(&err),
                retry,
                theme,
                cx,
            )
        }
        BodyState::Ready(body) => {
            let quoted_open = reader.open.as_ref().is_some_and(|o| o.quoted.contains(id));
            let has_quoted = body.rendered.quoted_src_doc.is_some();
            let forwarded = body.rendered.forwarded;
            let main_key = SurfaceKey::main(id);
            let main = surface(reader, &main_key, width, theme, window, cx);
            let quoted = (has_quoted && quoted_open).then(|| {
                surface(
                    reader,
                    &SurfaceKey::quoted(id),
                    width - QUOTE_INSET,
                    theme,
                    window,
                    cx,
                )
            });
            let this = cx.entity().downgrade();
            let target = id.to_owned();
            let quoted_focus = keyed_focus(eid("reader-quoted-focus", id), window, cx);
            let label = if quoted_open {
                m::mail_quoted_hide()
            } else {
                m::mail_quoted_show()
            };
            div()
                .flex()
                .flex_col()
                .child(main)
                .when(forwarded, |el| {
                    el.child(
                        mono(10.5)
                            .mt(px(14.0))
                            .py(px(3.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(ColorToken::FgMuted))
                            .child(
                                Icon::hidden(IconName::ArrowTurnDownLeft)
                                    .size(12.0)
                                    .color(c(ColorToken::FgFaint)),
                            )
                            .child(Text::new(
                                eid("reader-forwarded", id),
                                m::mail_forwarded_chip().to_uppercase().into(),
                            )),
                    )
                })
                .when(has_quoted, |el| {
                    el.child(
                        div().mt(px(8.0)).flex().child(
                            div()
                                .id(eid("reader-quoted-toggle", id))
                                .role(Role::Button)
                                .aria_label(label)
                                .aria_expanded(quoted_open)
                                .focus_ring(&quoted_focus, RADIUS_CONTROL_COMPACT, window, cx)
                                .h(px(21.0))
                                .px(px(9.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(RADIUS_CONTROL_COMPACT))
                                .border_1()
                                .cursor_pointer()
                                .when(quoted_open, |el| {
                                    el.bg(c(ColorToken::Pine100))
                                        .border_color(c(ColorToken::Link))
                                })
                                .when(!quoted_open, |el| {
                                    el.bg(c(ColorToken::BgSunken))
                                        .border_color(c(ColorToken::BorderStrong))
                                        .hover(|s| s.bg(c(ColorToken::BorderStrong)))
                                })
                                .child(Icon::hidden(IconName::Ellipsis).size(16.0).color(c(
                                    if quoted_open {
                                        ColorToken::Pine700
                                    } else {
                                        ColorToken::FgMuted
                                    },
                                )))
                                .tip(
                                    Tip::new(eid("reader-quoted-tip", id), label).theme(theme),
                                    None,
                                    window,
                                    cx,
                                )
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |r, cx| r.toggle_quoted(&target, cx)).ok();
                                }),
                        ),
                    )
                })
                .when_some(quoted, |el, quoted| {
                    el.child(
                        div()
                            .mt(px(14.0))
                            .pl(px(QUOTE_INSET - 2.0))
                            .border_l_2()
                            .border_color(c(ColorToken::BorderStrong))
                            .child(quoted),
                    )
                })
                .into_any_element()
        }
    }
}

fn surface(
    reader: &mut Reader,
    key: &SurfaceKey,
    width: f32,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    if !reader.mount(key, theme) {
        return div().into_any_element();
    }
    reader.surface_sync(key, width, theme, window, cx);
    let ready = reader.surface_ready(key).unwrap_or(false);
    let shown = indicator(
        eid("reader-surface-pending", &key.element_name()),
        !ready,
        key.element_name().to_string(),
        INDICATOR_MIN,
        window,
        cx,
    );
    let body = if reader.blitz(key).is_some() {
        blitz_body::element(reader, key, theme, cx)
    } else {
        web_body::element(reader, key, window, cx)
    };
    div()
        .w_full()
        .child(body)
        .when(!ready && shown, |el| {
            el.child(
                BodyPending::new(eid("reader-surface-skeleton", &key.element_name())).theme(theme),
            )
        })
        .into_any_element()
}
