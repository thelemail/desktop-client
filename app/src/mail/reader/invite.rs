use std::collections::HashSet;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement as _, Styled, Text, Window,
    accesskit, div,
};
use thelemail_core::compose::contacts::own_addresses;
use thelemail_core::mailbox::invite::text::{date_box, repeat_text, when_text};
use thelemail_core::mailbox::invite::{self, current_answer, my_attendee};
use thelemail_i18n::m;
use thelemail_mime::ical::{Invite, Method, Partstat, ReplyAnswer};
use thelemail_render::{LinkAction, link_action};
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS, RADIUS_CONTROL};

use super::{BodyState, Reader};

const BOX: f32 = 48.0;

#[derive(Debug, Clone, Default)]
pub(super) struct Rsvp {
    sent: Option<ReplyAnswer>,
    sending: Option<ReplyAnswer>,
    failed: bool,
}

fn sans(size: f32) -> Div {
    div()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
}

fn eid(name: &'static str, message_id: &str, index: usize) -> ElementId {
    ElementId::NamedChild(
        ElementId::Name(name.into()).into(),
        SharedString::from(format!("{message_id}:{index}")),
    )
}

fn key(message_id: &str, invite: &Invite) -> (String, String) {
    (message_id.to_owned(), invite.uid.clone())
}

fn location_href(location: &str) -> Option<String> {
    let trimmed = location.trim();
    let lower = trimmed.to_ascii_lowercase();
    let href = if lower.starts_with("http://") || lower.starts_with("https://") {
        trimmed.to_owned()
    } else if !trimmed.contains(char::is_whitespace)
        && ["meet.", "zoom.", "teams.", "webex."]
            .iter()
            .any(|host| lower.contains(host))
    {
        format!("https://{trimmed}")
    } else {
        return None;
    };
    matches!(link_action(&href, false), LinkAction::Open(_)).then_some(href)
}

fn answer_label(answer: ReplyAnswer) -> &'static str {
    match answer {
        ReplyAnswer::Accepted => m::cal_rsvp_yes(),
        ReplyAnswer::Tentative => m::cal_rsvp_maybe(),
        ReplyAnswer::Declined => m::cal_rsvp_no(),
    }
}

fn reply_line(invite: &Invite) -> String {
    let Some(who) = invite.attendees.first() else {
        return m::cal_card_guest_replied().to_owned();
    };
    let name = who.name.clone().unwrap_or_else(|| who.email.clone());
    match who.partstat {
        Partstat::Accepted => m::cal_card_replied_accepted(name),
        Partstat::Tentative => m::cal_card_replied_tentative(name),
        Partstat::Declined => m::cal_card_replied_declined(name),
        Partstat::NeedsAction => m::cal_card_replied_needs_action(name),
    }
}

impl Reader {
    fn own_addresses(&self, cx: &gpui_kit::App) -> HashSet<String> {
        let core = Self::core(cx);
        let profile = core.account().profile(&self.account_id).data().cloned();
        let addresses = core
            .addresses()
            .get(&self.account_id)
            .data()
            .cloned()
            .unwrap_or_default();
        own_addresses(profile.as_ref().map(|p| p.email.as_str()), &addresses)
    }

    fn saved_rsvp(&self, message_id: &str) -> (Option<String>, Option<String>) {
        let Some(view) = self.open.as_ref().and_then(|o| o.thread()) else {
            return (None, None);
        };
        view.details
            .iter()
            .find(|d| d.id == message_id)
            .map(|d| (d.rsvp_status.clone(), d.rsvp_event_uid.clone()))
            .unwrap_or_else(|| {
                if view.seed == message_id {
                    (view.rsvp_status.clone(), view.rsvp_event_uid.clone())
                } else {
                    (None, None)
                }
            })
    }

    pub(super) fn ensure_addresses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let core = Self::core(cx);
        if core.addresses().get(&self.account_id).data().is_some() {
            return;
        }
        let account = self.account_id.clone();
        self.request(
            window,
            cx,
            async move { thelemail_core::addresses::load(&core, &account).await },
            |_, _, _, cx| cx.notify(),
        );
    }

    fn rsvp(
        &mut self,
        message_id: String,
        invite: Arc<Invite>,
        answer: ReplyAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let state = open.rsvp.entry(key(&message_id, &invite)).or_default();
        if state.sending.is_some() {
            return;
        }
        state.sending = Some(answer);
        state.failed = false;
        cx.notify();
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let target = message_id.clone();
        let sent = invite.clone();
        self.request(
            window,
            cx,
            async move { invite::send_rsvp(&core, &account, &target, &sent, answer).await },
            move |this, result, window, cx| {
                let Some(open) = this.open.as_mut() else {
                    return;
                };
                let state = open.rsvp.entry(key(&message_id, &invite)).or_default();
                state.sending = None;
                match result {
                    Ok(()) => state.sent = Some(answer),
                    Err(err) => {
                        tracing::warn!(?err, "reader: rsvp failed");
                        state.failed = true;
                        Toasts::push(window, cx, Toast::error(m::cal_card_rsvp_failed()));
                    }
                }
                cx.notify();
            },
        );
    }
}

pub fn cards(
    reader: &Reader,
    message_id: &str,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> Option<AnyElement> {
    let open = reader.open.as_ref()?;
    let Some(BodyState::Ready(body)) = open.bodies.get(message_id) else {
        return None;
    };
    if body.invites.is_empty() {
        return None;
    }
    let own = reader.own_addresses(cx);
    let (status, uid) = reader.saved_rsvp(message_id);
    let cards = body
        .invites
        .iter()
        .enumerate()
        .map(|(index, invite)| {
            let mine = my_attendee(invite, &own);
            let state = open
                .rsvp
                .get(&key(message_id, invite))
                .cloned()
                .unwrap_or_default();
            let answer = state
                .sent
                .or_else(|| current_answer(invite, status.as_deref(), uid.as_deref(), mine));
            card(
                reader,
                message_id,
                index,
                Arc::new(invite.clone()),
                answer,
                &state,
                theme,
                cx,
            )
        })
        .collect::<Vec<_>>();
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(cards)
            .into_any_element(),
    )
}

fn detail(icon: IconName, text: impl IntoElement, theme: Theme) -> Div {
    let c = |t| theme.color(t);
    div()
        .flex()
        .items_start()
        .gap(px(8.0))
        .child(
            div()
                .flex_none()
                .pt(px(2.0))
                .child(Icon::hidden(icon).size(13.0).color(c(ColorToken::FgMuted))),
        )
        .child(
            sans(13.0)
                .flex_1()
                .min_w_0()
                .text_color(c(ColorToken::Fg))
                .child(text),
        )
}

#[allow(clippy::too_many_arguments)]
fn card(
    reader: &Reader,
    message_id: &str,
    index: usize,
    invite: Arc<Invite>,
    answer: Option<ReplyAnswer>,
    state: &Rsvp,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let style = &reader.style;
    let cancelled = invite.is_cancel();
    let kicker = if invite.method == Method::Reply {
        m::cal_card_kicker_reply()
    } else if cancelled {
        m::cal_card_kicker_cancel()
    } else {
        m::cal_card_kicker_invite()
    };
    let date = date_box(invite.start.as_ref(), style);
    let date_box = div()
        .flex_none()
        .w(px(BOX))
        .h(px(BOX + 4.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_CONTROL))
        .bg(c(if cancelled {
            ColorToken::SurfaceMuted
        } else {
            ColorToken::Pine100
        }))
        .child(
            sans(10.5)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(if cancelled {
                    ColorToken::FgMuted
                } else {
                    ColorToken::Pine700
                }))
                .child(Text::new(
                    "month".into(),
                    date.as_ref()
                        .map_or_else(
                            || m::cal_card_month_placeholder().to_owned(),
                            |d| d.month.clone(),
                        )
                        .into(),
                )),
        )
        .child(
            sans(19.0)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(ColorToken::FgStrong))
                .child(Text::new(
                    "day".into(),
                    date.map_or_else(|| "\u{b7}".to_owned(), |d| d.day).into(),
                )),
        );
    let title = invite
        .summary
        .clone()
        .unwrap_or_else(|| m::cal_card_untitled().to_owned());
    let mut info = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            sans(11.5)
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(if cancelled {
                    ColorToken::Danger700
                } else {
                    ColorToken::FgMuted
                }))
                .child(Text::new("kicker".into(), kicker.into())),
        )
        .child(
            sans(15.0)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(ColorToken::FgStrong))
                .when(cancelled, |el| el.line_through())
                .child(Text::new("title".into(), title.into())),
        );
    if let Some(when) = when_text(invite.start.as_ref(), invite.end.as_ref(), style) {
        info = info.child(detail(
            IconName::Snoozed,
            Text::new("when".into(), when.into()),
            theme,
        ));
    }
    if let Some(rule) = &invite.rrule {
        info = info.child(detail(
            IconName::CalendarDays,
            Text::new("repeat".into(), repeat_text(rule, style).into()),
            theme,
        ));
    }
    if let Some(location) = invite.location.clone() {
        let row = match location_href(&location) {
            Some(href) => {
                let this = cx.entity().downgrade();
                detail(
                    IconName::Video,
                    Link::new(eid("reader-invite-location", message_id, index), location)
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let href = href.clone();
                            this.update(cx, |r, cx| r.follow_link(&href, cx)).ok();
                        }),
                    theme,
                )
            }
            None => detail(
                IconName::Location,
                Text::new("location".into(), location.into()),
                theme,
            ),
        };
        info = info.child(row);
    }
    if !invite.attendees.is_empty() {
        let count = invite.attendees.len() as u64;
        let guests = match &invite.organizer {
            Some(o) => m::cal_card_guests_organised(
                count,
                o.name.clone().unwrap_or_else(|| o.email.clone()),
            ),
            None => m::cal_card_guests(count),
        };
        info = info.child(detail(
            IconName::Team,
            Text::new("guests".into(), guests.into()),
            theme,
        ));
    }
    let footer: Option<AnyElement> = if invite.method == Method::Reply {
        Some(
            sans(13.0)
                .text_color(c(ColorToken::FgMuted))
                .child(Text::new("reply".into(), reply_line(&invite).into()))
                .into_any_element(),
        )
    } else if cancelled {
        Some(
            sans(13.0)
                .text_color(c(ColorToken::Danger700))
                .child(Text::new(
                    "cancelled".into(),
                    m::cal_card_cancelled().into(),
                ))
                .into_any_element(),
        )
    } else if invite.accepts_rsvp() {
        Some(rsvp_row(
            message_id,
            index,
            invite.clone(),
            answer,
            state,
            theme,
            cx,
        ))
    } else {
        None
    };
    div()
        .id(eid("reader-invite-card", message_id, index))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(14.0))
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .border_color(c(ColorToken::BorderSoft))
        .bg(c(ColorToken::Bg))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(14.0))
                .child(date_box)
                .child(info),
        )
        .children(footer.map(|f| div().pl(px(BOX + 14.0)).child(f)))
        .into_any_element()
}

fn rsvp_row(
    message_id: &str,
    index: usize,
    invite: Arc<Invite>,
    answer: Option<ReplyAnswer>,
    state: &Rsvp,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let shown = state.sending.or(answer);
    let buttons = [
        (ReplyAnswer::Accepted, "reader-invite-yes"),
        (ReplyAnswer::Tentative, "reader-invite-maybe"),
        (ReplyAnswer::Declined, "reader-invite-no"),
    ]
    .into_iter()
    .map(|(choice, name)| {
        let on = shown == Some(choice);
        let this = cx.entity().downgrade();
        let target = message_id.to_owned();
        let invite = invite.clone();
        Button::new(eid(name, message_id, index))
            .size(Size::Sm)
            .label(answer_label(choice))
            .pressed(on)
            .when(on, |b| b.tonal())
            .busy(state.sending == Some(choice))
            .disabled(state.sending.is_some_and(|s| s != choice))
            .theme(theme)
            .on_click(move |_, window, cx| {
                if answer == Some(choice) {
                    return;
                }
                let (target, invite) = (target.clone(), invite.clone());
                this.update(cx, |r, cx| r.rsvp(target, invite, choice, window, cx))
                    .ok();
            })
    })
    .collect::<Vec<_>>();
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    sans(13.0)
                        .text_color(c(ColorToken::FgMuted))
                        .mr(px(4.0))
                        .child(Text::new("going".into(), m::cal_card_going().into())),
                )
                .children(buttons),
        )
        .when(state.failed, |el| {
            el.child(
                sans(12.5)
                    .id("failed")
                    .role(Role::Alert)
                    .text_color(c(ColorToken::Danger700))
                    .child(Text::new("text".into(), m::cal_card_rsvp_failed().into()))
                    .a11y_state(false, false)
                    .live(accesskit::Live::Assertive),
            )
        })
        .into_any_element()
}
