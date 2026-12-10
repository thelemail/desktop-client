use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, Text, div, relative,
};
use thelemail_core::api::domains::{CheckStage, CustomDomain, DnsRecord, RecordKind, RecordStatus};
use thelemail_core::domains::{StageCheckState, reason_message, stage_check_state};
use thelemail_i18n::m;
use thelemail_i18n::relative::{time_since, time_until};
use thelemail_ui::badge::{Badge, BadgeStatus};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_CONTROL, RADIUS_MD};

use super::{moment, text};
use crate::settings::security::millis;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoteTone {
    Plain,
    Ok,
    Warn,
    Bad,
}

pub fn note(
    id: impl Into<SharedString>,
    icon: IconName,
    tone: NoteTone,
    content: impl IntoElement,
    theme: Theme,
) -> AnyElement {
    let (bg, fg) = match tone {
        NoteTone::Plain => (ColorToken::BgSunken, ColorToken::FgMuted),
        NoteTone::Ok => (ColorToken::Success100, ColorToken::Success700),
        NoteTone::Warn => (ColorToken::Warning100, ColorToken::Warning700),
        NoteTone::Bad => (ColorToken::Danger100, ColorToken::Danger700),
    };
    let id: SharedString = id.into();
    div()
        .id(id)
        .flex()
        .items_start()
        .gap(px(9.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(theme.color(bg))
        .child(
            div()
                .flex_none()
                .pt(px(2.0))
                .child(Icon::hidden(icon).size(14.0).color(theme.color(fg))),
        )
        .child(
            text(12.5, fg, theme)
                .flex_1()
                .line_height(relative(1.5))
                .child(content),
        )
        .into_any_element()
}

fn kind_label(kind: &RecordKind) -> String {
    match kind {
        RecordKind::Ownership => m::settings_domains_record_ownership().to_owned(),
        RecordKind::Mx => "MX".into(),
        RecordKind::Dkim => "DKIM".into(),
        RecordKind::Spf => "SPF".into(),
        RecordKind::Dmarc => "DMARC".into(),
        RecordKind::Wkd => "WKD".into(),
        RecordKind::Other(v) => v.to_uppercase(),
    }
}

fn purpose(kind: &RecordKind) -> Option<&'static str> {
    Some(match kind {
        RecordKind::Ownership => m::settings_domains_purpose_ownership(),
        RecordKind::Dkim => m::settings_domains_purpose_dkim(),
        RecordKind::Spf => m::settings_domains_purpose_spf(),
        RecordKind::Dmarc => m::settings_domains_purpose_dmarc(),
        RecordKind::Wkd => m::settings_domains_purpose_wkd(),
        RecordKind::Mx => m::settings_domains_purpose_mx(),
        RecordKind::Other(_) => return None,
    })
}

fn chip(record: &DnsRecord, missing_fail: bool) -> (BadgeStatus, IconName, &'static str) {
    match record.status {
        RecordStatus::Ok => (
            BadgeStatus::Success,
            IconName::Check,
            m::settings_dns_found(),
        ),
        RecordStatus::Mismatch if !record.required => (
            BadgeStatus::Warning,
            IconName::TriangleExclamation,
            m::settings_dns_wrong_value(),
        ),
        _ if !record.required => (
            BadgeStatus::Warning,
            IconName::TriangleExclamation,
            m::settings_dns_not_found(),
        ),
        RecordStatus::Mismatch => (
            BadgeStatus::Danger,
            IconName::Xmark,
            m::settings_dns_wrong_value(),
        ),
        _ if missing_fail => (
            BadgeStatus::Danger,
            IconName::Xmark,
            m::settings_dns_not_found(),
        ),
        _ => (
            BadgeStatus::Neutral,
            IconName::Clock,
            m::settings_dns_waiting(),
        ),
    }
}

pub fn record_key(record: &DnsRecord) -> String {
    format!("{}|{}|{}", record.kind.as_str(), record.host, record.value)
}

pub type OnCopy = Rc<dyn Fn(String, String, &mut App)>;

pub fn record_list(
    records: &[&DnsRecord],
    missing_fail: bool,
    now: i64,
    copied: Option<&str>,
    on_copy: OnCopy,
    theme: Theme,
) -> AnyElement {
    let rows = records.iter().enumerate().map(|(i, record)| {
        let first_of_kind = records.iter().position(|r| r.kind == record.kind) == Some(i);
        let (status, icon, label) = chip(record, missing_fail);
        let key = record_key(record);
        let done = copied == Some(key.as_str());
        let on_copy = on_copy.clone();
        let value = record.value.clone();
        let verified = (record.status == RecordStatus::Ok)
            .then(|| record.verified_at.as_deref().and_then(millis))
            .flatten();
        div()
            .id(SharedString::from(format!("dns-record-{key}")))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(12.0))
            .border_1()
            .border_color(theme.color(ColorToken::Border))
            .rounded(px(RADIUS_MD))
            .bg(theme.color(ColorToken::Surface))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(10.0))
                    .gap_y(px(4.0))
                    .child(
                        text(12.0, ColorToken::FgStrong, theme)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Text::new("kind".into(), kind_label(&record.kind).into())),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO.name)
                            .text_size(px(11.0 * FONT_MONO.size_adjust))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(Text::new(
                                "type".into(),
                                record.record_type.as_str().to_owned().into(),
                            )),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(
                                Spans::new(&m::settings_domains_record_host(&record.host))
                                    .text("host", &theme),
                            ),
                    )
                    .when(!record.required, |el| {
                        el.child(text(11.0, ColorToken::FgFaint, theme).child(Text::new(
                            "optional".into(),
                            m::settings_domains_record_optional().into(),
                        )))
                    })
                    .when_some(verified, |el, at| {
                        el.child(text(11.5, ColorToken::FgFaint, theme).child(Text::new(
                            "verified".into(),
                            m::settings_domains_record_verified(time_since(at, now)).into(),
                        )))
                    })
                    .child(div().flex_1())
                    .child(
                        Badge::new(SharedString::from(format!("dns-chip-{key}")), label)
                            .status(status)
                            .icon(icon)
                            .theme(theme),
                    ),
            )
            .when(first_of_kind, |el| {
                el.children(purpose(&record.kind).map(|p| {
                    text(12.5, ColorToken::FgMuted, theme)
                        .child(Text::new("purpose".into(), p.into()))
                }))
            })
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(theme.color(ColorToken::BgSunken))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pt(px(3.0))
                            .font_family(FONT_MONO.name)
                            .text_size(px(12.0 * FONT_MONO.size_adjust))
                            .line_height(relative(1.5))
                            .text_color(theme.color(ColorToken::FgStrong))
                            .child(Text::new("value".into(), record.value.clone().into())),
                    )
                    .child(
                        Button::new(SharedString::from(format!("dns-copy-{key}")))
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .icon(if done {
                                IconName::Check
                            } else {
                                IconName::Copy
                            })
                            .label(if done {
                                m::common_copied()
                            } else {
                                m::common_copy()
                            })
                            .theme(theme)
                            .on_click(move |_, _, cx| on_copy(key.clone(), value.clone(), cx)),
                    ),
            )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .children(rows)
        .into_any_element()
}

fn ok_text(stage: &CheckStage) -> &'static str {
    match stage {
        CheckStage::Sending => m::settings_domains_wizard_sending_ok(),
        CheckStage::Routing => m::settings_domains_wizard_routing_ok(),
        _ => m::settings_domains_wizard_ownership_ok(),
    }
}

fn running_text(stage: &CheckStage) -> &'static str {
    match stage {
        CheckStage::Sending => m::settings_domains_check_running_sending(),
        CheckStage::Routing => m::settings_domains_check_running_routing(),
        _ => m::settings_domains_check_running_ownership(),
    }
}

pub struct CheckView<'a> {
    pub domain: &'a CustomDomain,
    pub stage: &'a CheckStage,
    pub now: i64,
    pub manage: bool,
    pub can_start: bool,
    pub account_id: &'a str,
}

pub fn check_status(view: CheckView<'_>, theme: Theme, cx: &App) -> Vec<AnyElement> {
    let CheckView {
        domain,
        stage,
        now,
        manage,
        can_start,
        account_id,
    } = view;
    let state = stage_check_state(domain, stage);
    let check = domain.check.as_ref().filter(|c| &c.stage == stage);
    let actionable = domain.actionable_stage.as_ref() == Some(stage);
    let reason = check.and_then(|c| reason_message(c.result.as_ref()));
    let reason_note = |out: &mut Vec<AnyElement>| {
        if let Some(reason) = reason {
            out.push(note(
                "domain-check-reason",
                IconName::CircleExclamation,
                NoteTone::Warn,
                Text::new("text".into(), reason.into()),
                theme,
            ));
        }
    };
    let mut out = Vec::new();
    match (state, check) {
        (StageCheckState::Verified, _) => out.push(note(
            "domain-check",
            IconName::CircleCheck,
            NoteTone::Ok,
            Text::new("text".into(), ok_text(stage).into()),
            theme,
        )),
        (StageCheckState::Running, Some(check)) => {
            let last = match check.last_checked_at.as_deref().and_then(millis) {
                Some(at) => m::settings_domains_check_last(time_since(at, now)),
                None => m::settings_domains_check_first().to_owned(),
            };
            let next = check
                .next_check_at
                .as_deref()
                .and_then(millis)
                .map(|at| m::settings_domains_check_next(time_until(at, now)));
            let until = m::settings_domains_check_until(moment(
                check.deadline_at.as_deref().unwrap_or_default(),
                account_id,
                cx,
            ));
            let line = [Some(last), next, Some(until)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            out.push(note(
                "domain-check",
                IconName::Clock,
                NoteTone::Plain,
                div()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Text::new("title".into(), running_text(stage).into())),
                    )
                    .child(Text::new("text".into(), line.into())),
                theme,
            ));
            reason_note(&mut out);
        }
        (StageCheckState::Expired, Some(check)) => {
            let restart = if can_start {
                m::settings_domains_check_expired_again()
            } else if !manage && actionable {
                m::settings_domains_check_expired_member()
            } else {
                ""
            };
            let expired = m::settings_domains_check_expired(moment(
                check.deadline_at.as_deref().unwrap_or_default(),
                account_id,
                cx,
            ));
            let line = if restart.is_empty() {
                expired
            } else {
                format!("{expired} {restart}")
            };
            out.push(note(
                "domain-check",
                IconName::CircleExclamation,
                NoteTone::Warn,
                Text::new("text".into(), line.into()),
                theme,
            ));
            reason_note(&mut out);
        }
        _ if can_start => out.push(note(
            "domain-check",
            IconName::CircleInfo,
            NoteTone::Plain,
            Text::new("text".into(), m::settings_domains_check_idle().into()),
            theme,
        )),
        _ if !manage && actionable => out.push(note(
            "domain-check",
            IconName::CircleInfo,
            NoteTone::Plain,
            Text::new(
                "text".into(),
                m::settings_domains_check_idle_member().into(),
            ),
            theme,
        )),
        _ => {}
    }
    out
}
