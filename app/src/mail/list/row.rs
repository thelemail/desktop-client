use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, relative,
};
use thelemail_core::mailbox::present::{
    self, AliasMember, Caps, LabelEntry, QuickAction, quick_actions,
};
use thelemail_core::mailbox::row::Sealed;
use thelemail_core::mailbox::{MailFolder, MailRow, SystemFolder};
use thelemail_i18n::dates::{DateStyle, format_row_time, format_when_long};
use thelemail_i18n::m;
use thelemail_ui::avatar::{Avatar, Picture, Sender};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::Checkbox;
use thelemail_ui::icons::{Gesture, Icon, IconName, StateIcon, Tint};
use thelemail_ui::mail_chip::{CountPill, LabelChip, LocationChip, MoreChip, collection_color};
use thelemail_ui::motion::{
    BASE, EASE, EASE_OUT, FAST, Look, Moving as _, Spec, animate, ease_color,
};
use thelemail_ui::text::{marked, tabular};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL, ShadowToken};
use thelemail_ui::zoom::px;

use super::MessageList;
use super::items::ROW_HEIGHT;
use crate::avatars;
use crate::mail::folders;

const PAD_TOP: f32 = 9.0;
const PAD_LEFT: f32 = 13.0;
const PAD_RIGHT: f32 = 14.0;
const LEAD: f32 = 22.0;
const LEAD_GAP: f32 = 10.0;
const CHECK_INSET: f32 = 2.0;
const R1_GAP: f32 = 7.0;
const R2_GAP: f32 = 8.0;
const CHIP_GAP: f32 = 4.0;
const QA_SIZE: f32 = 38.0;
const QA_RIGHT: f32 = 10.0;
const QA_SHIFT: f32 = 6.0;

pub struct RowView {
    pub key: u64,
    pub id: SharedString,
    pub sender: SharedString,
    pub initials: SharedString,
    pub slot: usize,
    pub who: Sender,
    pub address: String,
    pub bimi: String,
    pub forged: bool,
    pub fallback: bool,
    pub by: Option<SharedString>,
    pub thread: Option<(SharedString, SharedString)>,
    pub invitation: bool,
    pub attached: Option<(SharedString, SharedString)>,
    pub time: SharedString,
    pub wake: Option<SharedString>,
    pub location: Option<(IconName, SharedString, SharedString)>,
    pub chips: Vec<(SharedString, SharedString, ColorToken, bool)>,
    pub more: Option<(usize, SharedString)>,
    pub subject: SharedString,
    pub snippet: SharedString,
    pub subject_marks: Vec<std::ops::Range<usize>>,
    pub snippet_marks: Vec<std::ops::Range<usize>>,
    pub matched_in: Option<SharedString>,
    pub hits: Option<SharedString>,
    pub described: SharedString,
    pub unread: bool,
    pub starred: bool,
}

pub struct Context<'a> {
    pub view: &'a MailFolder,
    pub searching: bool,
    pub hit: Option<&'a thelemail_core::search::RowMatch>,
    pub account_id: &'a str,
    pub now_ms: i64,
    pub style: &'a DateStyle,
    pub labels: &'a dyn Fn(&str) -> Option<LabelEntry>,
    pub folder_name: &'a dyn Fn(&str) -> Option<String>,
    pub member: &'a dyn Fn(&str, &str) -> Option<AliasMember>,
}

pub fn key_of(id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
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

impl RowView {
    pub fn new(row: &MailRow, cx: &Context) -> Self {
        let who = thelemail_ui::avatar::sender(
            &row.from,
            &row.from_addr,
            row.sender_mismatch.then_some(row.from_addr.as_str()),
        );
        let by = row
            .sent_by
            .as_ref()
            .and_then(|s| present::sent_by_name(s, cx.account_id, cx.member))
            .map(|name| SharedString::from(m::mail_sent_by(name)));
        let thread_count = row.thread_count.unwrap_or(0);
        let thread = (thread_count > 1).then(|| {
            (
                SharedString::from(thread_count.to_string()),
                SharedString::from(m::mail_row_thread_count(thread_count)),
            )
        });
        let attached = (row.attachment_count > 0).then(|| {
            (
                SharedString::from(row.attachment_count.to_string()),
                SharedString::from(m::mail_row_attached_count(row.attachment_count)),
            )
        });
        let wake_at = present::wake_epoch(row);
        let time = format_row_time(wake_at.unwrap_or(row.epoch), cx.now_ms, cx.style);
        let wake = wake_at.map(|at| {
            SharedString::from(m::mail_row_comes_back(format_when_long(
                at, cx.now_ms, cx.style,
            )))
        });
        let location = present::shows_location(&row.folder, cx.view, cx.searching)
            .then(|| {
                let name = match &row.folder {
                    MailFolder::System(f) => Some(folders::name(*f).to_owned()),
                    MailFolder::Folder(id) => (cx.folder_name)(id),
                    MailFolder::Label(_) => None,
                }?;
                Some((
                    location_icon(&row.folder),
                    SharedString::from(m::mail_location_in(&name)),
                    SharedString::from(name),
                ))
            })
            .flatten()
            .map(|(icon, described, name)| (icon, name, described));
        let chips = present::label_chips(row, cx.view, cx.labels);
        let more = (!chips.hidden.is_empty()).then(|| {
            let paths: Vec<&str> = chips.hidden.iter().map(|c| c.entry.path.as_str()).collect();
            (
                chips.hidden.len(),
                SharedString::from(m::mail_row_labels_more_named(paths.join(", "))),
            )
        });
        let shown = chips
            .shown
            .iter()
            .map(|c| {
                let described = if c.partial {
                    m::mail_label_chip_partial(&c.entry.path)
                } else {
                    c.entry.path.clone()
                };
                (
                    SharedString::from(c.entry.name.clone()),
                    SharedString::from(described),
                    collection_color(c.entry.color.as_deref()),
                    c.partial,
                )
            })
            .collect();
        let fallback = match &row.sealed {
            Sealed::Failed { code } => Some(code.as_str()),
            Sealed::Open => None,
        };
        let subject = match fallback {
            Some(code) => m::mailbox_fallback_decrypt_failed(code),
            None => present::plain_subject(&row.subject),
        };
        let snippet = match fallback {
            Some(_) => m::mailbox_fallback_preview_ciphertext().to_owned(),
            None => row.snippet.clone(),
        };
        let found = cx
            .hit
            .filter(|_| fallback.is_none())
            .map(|hit| hit_view(row, hit));
        let (subject, snippet, subject_marks, snippet_marks, matched_in, hits) = match found {
            Some(found) => (
                found.subject,
                found.snippet.unwrap_or(snippet),
                found.subject_marks,
                found.snippet_marks,
                found.matched_in,
                found.hits,
            ),
            None => (subject, snippet, Vec::new(), Vec::new(), None, None),
        };
        let (subject, subject_marks) = one_line(&subject, &subject_marks);
        let (snippet, snippet_marks) = one_line(&snippet, &snippet_marks);
        let mut who = who;
        if fallback.is_some() {
            who.from = m::mailbox_fallback_encrypted_message().to_owned();
            who.initials = "!".to_owned();
        }
        let state: Vec<&str> = [
            (row.sender_mismatch, m::mail_row_sender_mismatch()),
            (row.unread, m::mail_row_unread()),
            (row.starred, m::mail_row_starred()),
        ]
        .into_iter()
        .filter_map(|(on, text)| on.then_some(text))
        .collect();
        let mut described = state.join(", ");
        let extra: Vec<String> = thread
            .iter()
            .map(|(_, said)| said.to_string())
            .chain(attached.iter().map(|(_, said)| said.to_string()))
            .chain(wake.iter().map(|said| said.to_string()))
            .chain(location.iter().map(|(_, _, said)| said.to_string()))
            .chain(chips.shown.iter().map(|c| c.entry.path.clone()))
            .chain(more.iter().map(|(_, said)| said.to_string()))
            .collect();
        for part in [
            who.from.as_str(),
            subject.as_str(),
            time.as_str(),
            row.snippet.as_str(),
        ]
        .into_iter()
        .chain(extra.iter().map(String::as_str))
        {
            if part.is_empty() {
                continue;
            }
            if !described.is_empty() {
                described.push_str(", ");
            }
            described.push_str(part);
        }
        Self {
            key: key_of(&row.id),
            id: row.id.clone().into(),
            sender: who.from.clone().into(),
            initials: who.initials.clone().into(),
            slot: who.slot,
            address: row.from_addr.clone(),
            bimi: row.bimi_domain.clone().unwrap_or_default(),
            forged: row.sender_mismatch,
            fallback: fallback.is_some(),
            who,
            by,
            thread,
            invitation: row.calendar_method.is_some(),
            attached,
            time: time.into(),
            wake,
            location,
            chips: shown,
            more,
            subject: subject.into(),
            snippet: snippet.into(),
            subject_marks,
            snippet_marks,
            matched_in: matched_in.map(SharedString::from),
            hits: hits.map(SharedString::from),
            described: described.into(),
            unread: row.unread,
            starred: row.starred,
        }
    }
}

pub(crate) fn one_line(
    text: &str,
    marks: &[std::ops::Range<usize>],
) -> (String, Vec<std::ops::Range<usize>>) {
    let mut out = String::with_capacity(text.len());
    let mut at = vec![0; text.len() + 1];
    let mut gap = false;
    for (i, ch) in text.char_indices() {
        if ch.is_whitespace() || ch.is_control() {
            gap = !out.is_empty();
        } else {
            if gap {
                out.push(' ');
                gap = false;
            }
            at[i] = out.len();
            out.push(ch);
            at[i + 1..i + ch.len_utf8()].fill(out.len());
            continue;
        }
        at[i..i + ch.len_utf8()].fill(out.len());
    }
    at[text.len()] = out.len();
    let marks = marks
        .iter()
        .filter(|r| r.start <= r.end && r.end <= text.len())
        .map(|r| at[r.start]..at[r.end].max(at[r.start]))
        .filter(|r| r.start < r.end)
        .collect();
    (out, marks)
}

struct HitView {
    subject: String,
    snippet: Option<String>,
    subject_marks: Vec<std::ops::Range<usize>>,
    snippet_marks: Vec<std::ops::Range<usize>>,
    matched_in: Option<String>,
    hits: Option<String>,
}

fn channel_label(channel: thelemail_search::engine::Channel) -> &'static str {
    use thelemail_search::engine::Channel;
    match channel {
        Channel::Words => m::mail_search_channel_words(),
        Channel::Meaning => m::mail_search_channel_meaning(),
        Channel::Both => m::mail_search_channel_both(),
    }
}

fn hit_view(row: &MailRow, hit: &thelemail_core::search::RowMatch) -> HitView {
    use crate::mail::search::logic::bytes;
    use thelemail_search::query::Range as Units;
    let subject_marks = hit
        .subject_spans
        .iter()
        .map(|s| bytes(&row.subject, Units::new(s.start, s.end)))
        .collect();
    let (snippet, snippet_marks) = match &hit.excerpt {
        Some(excerpt) => {
            let lead = if excerpt.clipped_start { "…" } else { "" };
            let trail = if excerpt.clipped_end { "…" } else { "" };
            let marks = excerpt
                .spans
                .iter()
                .map(|s| {
                    let at = bytes(&excerpt.text, Units::new(s.start, s.end));
                    at.start + lead.len()..at.end + lead.len()
                })
                .collect();
            (Some(format!("{lead}{}{trail}", excerpt.text)), marks)
        }
        None => (None, Vec::new()),
    };
    let quoted = hit
        .excerpt
        .as_ref()
        .is_some_and(|e| e.field == Some(thelemail_search::types::field::QUOTED));
    let place = hit.excerpt.as_ref().and_then(|e| e.place.as_deref());
    let matched_in = match &hit.filename {
        Some(name) => Some(attachment_place(name, place, hit.ocr_low)),
        None => quoted.then(|| m::mail_search_in_quoted().to_owned()),
    };
    let hits = match hit.channel {
        Some(channel) => Some(channel_label(channel).to_owned()),
        None => (hit.matches > 1)
            .then(|| m::mail_search_row_matches(hit.matches as u64, hit.matches.to_string())),
    };
    HitView {
        subject: row.subject.clone(),
        snippet,
        subject_marks,
        snippet_marks,
        matched_in,
        hits,
    }
}

pub struct State {
    pub active: bool,
    pub hovered: bool,
    pub lock: Option<String>,
    pub caps: Caps,
    pub arrive: Option<Look>,
    pub acting: Option<QuickAction>,
    pub checked: bool,
    pub selecting: bool,
    pub position: Option<(usize, usize)>,
}

fn id(name: &'static str, key: u64) -> ElementId {
    ElementId::NamedInteger(name.into(), key)
}

fn sans(size: f32) -> gpui_kit::Div {
    div()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
}

fn mono(size: f32) -> gpui_kit::Div {
    div()
        .font_family(FONT_MONO.name)
        .font_features(tabular())
        .text_size(px(size * FONT_MONO.size_adjust))
}

fn ellipsis(el: gpui_kit::Div) -> gpui_kit::Div {
    el.min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
}

pub fn render(
    view: &RowView,
    state: State,
    theme: Theme,
    list: WeakEntity<MessageList>,
    account_id: &str,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let key = view.key;
    let c = |t| theme.color(t);
    let bg_target = if state.active || state.checked {
        c(ColorToken::Pine100)
    } else if state.hovered {
        c(ColorToken::BgRaised)
    } else {
        Hsla::transparent_black()
    };
    let bg = ease_color(
        id("row-bg", key),
        bg_target,
        Spec::new(FAST, EASE),
        window,
        cx,
    );
    let picture: Option<Picture> = (!view.fallback)
        .then(|| {
            avatars::picture(
                cx,
                &avatars::Message {
                    account_id,
                    display: &view.who.from,
                    address: &view.address,
                    attested: None,
                    bimi_domain: &view.bimi,
                },
                &view.who,
            )
        })
        .flatten();
    let mut avatar = Avatar::new(id("row-avatar", key), view.initials.clone(), view.slot)
        .size(LEAD)
        .font(9.0)
        .picture(picture)
        .label(view.sender.clone())
        .theme(theme);
    if view.fallback {
        avatar = avatar.tones(ColorToken::Danger100, ColorToken::Danger700);
    }

    let strong = view.unread;
    let from = ellipsis(sans(13.0))
        .flex_shrink(1.0)
        .line_height(relative(1.35))
        .font_weight(FontWeight(if strong { 560.0 } else { 450.0 }))
        .text_color(c(if strong {
            ColorToken::FgStrong
        } else {
            ColorToken::FgMuted
        }))
        .child(view.sender.clone());
    let tick = |icon: IconName, color: ColorToken| Icon::hidden(icon).size(12.0).color(c(color));
    let time = mono(11.0)
        .flex_none()
        .ml_auto()
        .text_color(c(if view.wake.is_some() {
            ColorToken::Brass600
        } else if strong {
            ColorToken::FgMuted
        } else {
            ColorToken::FgFaint
        }))
        .child(view.time.clone());
    let star = state.caps.star.then(|| {
        let list = list.clone();
        let row = view.id.clone();
        let shown = state.hovered || view.starred;
        let tone = if view.starred {
            ColorToken::Brass500
        } else {
            ColorToken::FgFaint
        };
        div()
            .id(id("row-star", key))
            .flex_none()
            .relative()
            .when(!shown, |el| el.opacity(0.0))
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                list.update(cx, |l, cx| l.quick(&row, QuickAction::Star, window, cx))
                    .ok();
            })
            .child(
                StateIcon::new(id("row-star-icon", key), IconName::Star)
                    .active_icon(IconName::StarSolid)
                    .active(view.starred)
                    .gesture(Gesture::Spin)
                    .size(13.0)
                    .color(Tint::Token(tone)),
            )
    });
    let r1 = div()
        .flex()
        .items_center()
        .gap(px(R1_GAP))
        .min_w_0()
        .child(from)
        .when(view.forged, |el| {
            el.child(tick(IconName::ShieldExclamation, ColorToken::Danger700))
        })
        .when_some(view.by.clone(), |el, by| {
            el.child(
                ellipsis(sans(11.5))
                    .flex_shrink(1.0)
                    .text_color(c(ColorToken::Info700))
                    .child(by),
            )
        })
        .when_some(view.thread.clone(), |el, (n, described)| {
            el.child(
                CountPill::new(id("row-thread", key), n, described)
                    .strong(strong)
                    .theme(theme),
            )
        })
        .when(view.invitation, |el| {
            el.child(tick(IconName::Calendar, ColorToken::FgFaint))
        })
        .when_some(view.attached.clone(), |el, (n, _)| {
            el.child(
                mono(10.5)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .text_color(c(ColorToken::FgMuted))
                    .child(tick(IconName::Paperclip, ColorToken::FgFaint))
                    .child(n),
            )
        })
        .child(time)
        .children(star);

    let has_chips = view.location.is_some() || !view.chips.is_empty();
    let chips = has_chips.then(|| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(CHIP_GAP))
            .min_w_0()
            .max_w(relative(0.5))
            .overflow_hidden()
            .when_some(view.location.clone(), |el, (icon, name, described)| {
                el.child(LocationChip::new(id("row-loc", key), icon, name, described).theme(theme))
            })
            .children(view.chips.iter().enumerate().map(
                |(i, (name, described, color, partial))| {
                    LabelChip::new(
                        ElementId::NamedInteger("row-chip".into(), key.wrapping_add(i as u64)),
                        name.clone(),
                        described.clone(),
                    )
                    .color(*color)
                    .partial(*partial)
                    .theme(theme)
                },
            ))
            .when_some(view.more.clone(), |el, (n, described)| {
                el.child(MoreChip::new(id("row-more", key), n, described).theme(theme))
            })
    });
    let r2 = div()
        .mt(px(1.0))
        .flex()
        .items_center()
        .gap(px(R2_GAP))
        .min_w_0()
        .children(chips)
        .child(
            ellipsis(sans(13.5))
                .flex_shrink(1.0)
                .line_height(relative(1.4))
                .when(strong, |el| el.font_weight(FontWeight(550.0)))
                .text_color(c(if strong {
                    ColorToken::FgStrong
                } else {
                    ColorToken::Fg
                }))
                .child(marked(view.subject.clone(), &view.subject_marks, &theme)),
        )
        .children(view.hits.clone().map(|hits| {
            sans(12.0)
                .flex_none()
                .whitespace_nowrap()
                .text_color(c(ColorToken::FgMuted))
                .child(hits)
        }))
        .children(view.matched_in.clone().map(|place| {
            sans(12.0)
                .flex_none()
                .whitespace_nowrap()
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(ColorToken::FgMuted))
                .child(place)
        }))
        .child(
            ellipsis(sans(13.0))
                .flex_basis(px(0.0))
                .flex_grow(1.0)
                .flex_shrink(1.0)
                .line_height(relative(1.4))
                .text_color(c(ColorToken::FgMuted))
                .child(marked(view.snippet.clone(), &view.snippet_marks, &theme)),
        );

    let quick = state.hovered && !state.selecting;
    let qa_value = animate(
        id("row-qa", key),
        if quick { 1.0 } else { 0.0 },
        Spec::new(FAST, EASE),
        window,
        cx,
    )
    .value;
    let qa = (qa_value > 0.001).then(|| {
        let shift = animate(
            id("row-qa-shift", key),
            if quick { 0.0 } else { QA_SHIFT },
            Spec::new(BASE, EASE_OUT),
            window,
            cx,
        )
        .value;
        quick_panel(view, &state, theme, list.clone())
            .absolute()
            .top(px((ROW_HEIGHT - 1.0 - QA_SIZE) / 2.0))
            .right(px(QA_RIGHT - shift))
            .opacity(qa_value)
    });

    let boxed = state.hovered || state.selecting || state.checked;
    let shown = animate(
        id("row-check-shown", key),
        if boxed { 1.0 } else { 0.0 },
        Spec::new(FAST, EASE),
        window,
        cx,
    )
    .value;
    let check_list = list.clone();
    let check_id = view.id.clone();
    let check = (shown > 0.001).then(|| {
        div()
            .absolute()
            .top(px(CHECK_INSET))
            .left(px(CHECK_INSET))
            .opacity(shown)
            .child(
                Checkbox::new(id("row-check", key))
                    .checked(state.checked)
                    .accessibility_label(m::mail_row_select())
                    .theme(theme)
                    .on_change(move |_, window, cx| {
                        cx.stop_propagation();
                        let range = window.modifiers().shift;
                        let id = check_id.clone();
                        check_list.update(cx, |l, cx| l.check(&id, range, cx)).ok();
                    }),
            )
    });
    let lead = div()
        .flex_none()
        .relative()
        .size(px(LEAD))
        .mt(px(1.0))
        .child(div().size_full().opacity(1.0 - shown).child(avatar))
        .children(check);
    let open_list = list.clone();
    let open_id = view.id.clone();
    let hover_list = list.clone();
    let hover_id = view.id.clone();
    let mut row = div()
        .id(ElementId::Name(view.id.clone()))
        .size_full()
        .relative()
        .flex()
        .gap(px(LEAD_GAP))
        .pt(px(PAD_TOP))
        .pl(px(PAD_LEFT))
        .pr(px(PAD_RIGHT))
        .border_b_1()
        .border_color(c(ColorToken::BorderSoft))
        .bg(bg)
        .cursor_pointer()
        .role(Role::ListBoxOption)
        .aria_label(view.described.clone())
        .aria_selected(if state.selecting {
            state.checked
        } else {
            state.active
        })
        .when(state.active, |el| el.aria_active_descendant())
        .when_some(state.position, |el, (at, of)| {
            el.aria_position_in_set(at + 1).aria_size_of_set(of)
        })
        .on_hover(move |hovered, _, cx| {
            let id = hover_id.clone();
            let hovered = *hovered;
            hover_list
                .update(cx, |l, cx| l.set_hovered(&id, hovered, cx))
                .ok();
        })
        .on_click(move |event, window, cx| {
            let mods = event.modifiers();
            let toggle = mods.secondary(cx);
            open_list
                .update(cx, |l, cx| {
                    if mods.shift {
                        l.check(&open_id, true, cx);
                    } else if toggle {
                        l.check(&open_id, false, cx);
                    } else {
                        l.open(&open_id, window, cx);
                    }
                })
                .ok();
        })
        .child(lead)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(r1)
                .child(r2),
        )
        .when(view.unread, |el| {
            el.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(c(ColorToken::Primary)),
            )
        })
        .when(state.active, |el| {
            el.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(c(ColorToken::Brass500)),
            )
        })
        .children(qa);
    if let Some(look) = state.arrive {
        let mut flash = c(ColorToken::Pine100);
        flash.a *= look.flash();
        row = row
            .bg(if state.active || state.hovered {
                bg
            } else {
                flash
            })
            .look(&look);
    }
    row.into_any_element()
}

fn quick_panel(
    view: &RowView,
    state: &State,
    theme: Theme,
    list: WeakEntity<MessageList>,
) -> gpui_kit::Div {
    let key = view.key;
    div()
        .flex()
        .gap(px(2.0))
        .p(px(2.0))
        .bg(theme.color(ColorToken::Surface))
        .border_1()
        .border_color(theme.color(ColorToken::BorderSoft))
        .rounded(px(RADIUS_CONTROL))
        .shadow(theme.shadow(ShadowToken::Md))
        .children(quick_actions(state.caps).map(|action| {
            let (label, icon, solid, gesture, active, danger) = match action {
                QuickAction::Star => (
                    if view.starred {
                        m::mail_action_unstar()
                    } else {
                        m::mail_action_star()
                    },
                    IconName::Star,
                    IconName::StarSolid,
                    Gesture::Spin,
                    view.starred,
                    false,
                ),
                QuickAction::Read => (
                    if view.unread {
                        m::mail_action_mark_read()
                    } else {
                        m::mail_action_mark_unread()
                    },
                    IconName::Envelope,
                    IconName::EnvelopeOpen,
                    Gesture::Pulse,
                    view.unread,
                    false,
                ),
                QuickAction::Restore => (
                    m::mail_action_restore(),
                    IconName::ArrowRotateLeft,
                    IconName::ArrowRotateLeft,
                    Gesture::Tilt,
                    state.acting == Some(action),
                    false,
                ),
                QuickAction::Archive => (
                    m::mail_action_archive(),
                    IconName::BoxArchive,
                    IconName::BoxArchiveSolid,
                    Gesture::Drop,
                    state.acting == Some(action),
                    false,
                ),
                QuickAction::Spam => (
                    m::mail_action_report_spam(),
                    IconName::ShieldExclamation,
                    IconName::ShieldExclamationSolid,
                    Gesture::Pulse,
                    state.acting == Some(action),
                    false,
                ),
                QuickAction::Trash => (
                    m::mail_action_trash(),
                    IconName::TrashCan,
                    IconName::TrashCanSolid,
                    Gesture::Shake,
                    state.acting == Some(action),
                    true,
                ),
                QuickAction::Delete => (
                    m::mail_action_delete_forever(),
                    IconName::TrashCan,
                    IconName::TrashCanSolid,
                    Gesture::Shake,
                    state.acting == Some(action),
                    true,
                ),
            };
            let tone = if danger {
                ColorToken::Danger700
            } else if action == QuickAction::Star && view.starred {
                ColorToken::Brass500
            } else {
                ColorToken::FgMuted
            };
            let list = list.clone();
            let row = view.id.clone();
            let mut button = Button::new(ElementId::NamedInteger(qa_name(action).into(), key))
                .variant(if danger {
                    Variant::GhostDanger
                } else {
                    Variant::Ghost
                })
                .size(Size::IconSm)
                .tooltip(label)
                .accessibility_label(label)
                .theme(theme)
                .locked(state.lock.clone().filter(|_| action != QuickAction::Read))
                .content(
                    StateIcon::new(ElementId::NamedInteger(qa_icon(action).into(), key), icon)
                        .active_icon(solid)
                        .active(active)
                        .gesture(gesture)
                        .size(15.0)
                        .color(Tint::Token(tone)),
                )
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    list.update(cx, |l, cx| l.quick(&row, action, window, cx))
                        .ok();
                });
            if action == QuickAction::Star {
                button = button.star().pressed(view.starred);
            }
            button
        }))
}

fn qa_name(action: QuickAction) -> &'static str {
    match action {
        QuickAction::Star => "qa-star",
        QuickAction::Read => "qa-read",
        QuickAction::Restore => "qa-restore",
        QuickAction::Archive => "qa-archive",
        QuickAction::Spam => "qa-spam",
        QuickAction::Trash => "qa-trash",
        QuickAction::Delete => "qa-delete",
    }
}

fn qa_icon(action: QuickAction) -> &'static str {
    match action {
        QuickAction::Star => "qa-star-icon",
        QuickAction::Read => "qa-read-icon",
        QuickAction::Restore => "qa-restore-icon",
        QuickAction::Archive => "qa-archive-icon",
        QuickAction::Spam => "qa-spam-icon",
        QuickAction::Trash => "qa-trash-icon",
        QuickAction::Delete => "qa-delete-icon",
    }
}

pub(crate) fn attachment_place(name: &str, place: Option<&str>, low: bool) -> String {
    let page = place
        .and_then(|p| p.strip_prefix("ocr:page:"))
        .and_then(|n| n.parse::<u32>().ok());
    match (page, place) {
        (Some(page), _) if low => m::desktop_search_in_scan_page_unsure(name, page),
        (Some(page), _) => m::desktop_search_in_scan_page(name, page),
        (None, Some("ocr:image")) if low => m::desktop_search_in_image_unsure(name),
        (None, Some("ocr:image")) => m::desktop_search_in_image(name),
        _ => m::mail_search_in_attachment(name),
    }
}

#[cfg(test)]
mod tests {
    use super::one_line;

    #[test]
    fn line_breaks_in_a_preview_become_single_spaces() {
        let (text, _) = one_line("Confirmed it works\r\n\r\nOn Fri, 4 Dec\twrote:", &[]);
        assert_eq!(text, "Confirmed it works On Fri, 4 Dec wrote:");
    }

    #[test]
    fn edges_are_trimmed() {
        let (text, _) = one_line("\n  Re: Internal PQ test \n", &[]);
        assert_eq!(text, "Re: Internal PQ test");
    }

    #[test]
    fn marks_follow_the_collapsed_text() {
        let raw = "a\n\n\nnaïve  match";
        let start = raw.find("naïve").unwrap();
        let end = raw.find("match").unwrap() + "match".len();
        let (text, marks) = one_line(raw, &[start..start + "naïve".len(), end - 5..end]);
        assert_eq!(text, "a naïve match");
        assert_eq!(&text[marks[0].clone()], "naïve");
        assert_eq!(&text[marks[1].clone()], "match");
    }
}
