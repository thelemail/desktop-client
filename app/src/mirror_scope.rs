use std::time::{Duration, SystemTime};

use gpui_kit::{App, AppContext as _, Entity, IntoElement, ParentElement, Styled, div};
use thelemail_i18n::m;
use thelemail_ui::button::Button;
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::Dialog;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;

use crate::gate::Gate;
use crate::services::Services;

pub const RECENT_DAYS: u64 = 90;
const DAY: u64 = 86_400;

pub fn floor_for(days: Option<u64>, now: SystemTime) -> String {
    let Some(days) = days else {
        return "all".into();
    };
    let since = now
        .checked_sub(Duration::from_secs(days * DAY))
        .unwrap_or(SystemTime::UNIX_EPOCH)
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    civil_date(since / DAY)
}

pub fn date_millis(date: &str) -> Option<i64> {
    let mut parts = date.splitn(3, '-').map(str::parse::<i64>);
    let (Some(Ok(year)), Some(Ok(month)), Some(Ok(day))) =
        (parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * DAY as i64 * 1000)
}

fn civil_date(days: u64) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

pub struct ScopePrompt {
    busy: bool,
}

impl ScopePrompt {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self { busy: false })
    }

    pub fn render(
        &self,
        this: &Entity<Self>,
        gate: &Entity<Gate>,
        account_id: &str,
        theme: Theme,
    ) -> impl IntoElement + use<> {
        let choose = |days: Option<u64>| {
            let this = this.downgrade();
            let gate = gate.downgrade();
            let account_id = account_id.to_string();
            move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, cx: &mut App| {
                let Some(prompt) = this.upgrade() else {
                    return;
                };
                if prompt.read(cx).busy {
                    return;
                }
                prompt.update(cx, |p, cx| {
                    p.busy = true;
                    cx.notify();
                });
                let floor = floor_for(days, SystemTime::now());
                save(prompt, gate.clone(), account_id.clone(), floor, cx);
            }
        };
        Dialog::new("mirror-scope")
            .open(true)
            .dismissible(false)
            .icon(IconName::HardDrive)
            .title(m::mail_mirror_scope_title())
            .description(m::mail_mirror_scope_body())
            .theme(theme)
            .child(
                div()
                    .text_sm()
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(m::mail_mirror_scope_note()),
            )
            .footer(
                Button::new("mirror-scope-all")
                    .tonal()
                    .label(m::mail_mirror_scope_all())
                    .disabled(self.busy)
                    .theme(theme)
                    .on_click(choose(None)),
            )
            .footer(
                Button::new("mirror-scope-recent")
                    .primary()
                    .label(m::mail_mirror_scope_90_days())
                    .disabled(self.busy)
                    .theme(theme)
                    .on_click(choose(Some(RECENT_DAYS))),
            )
    }
}

fn save(
    prompt: Entity<ScopePrompt>,
    gate: gpui_kit::WeakEntity<Gate>,
    account_id: String,
    floor: String,
    cx: &mut App,
) {
    let core = cx.global::<Services>().core().clone();
    let runtime = cx.global::<Services>().runtime().clone();
    let id = account_id.clone();
    cx.spawn(async move |cx| {
        let saved = runtime
            .spawn(thelemail_core::mirror::change_scope(core, id, floor))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
        cx.update(|cx| {
            prompt.update(cx, |p, cx| {
                p.busy = false;
                cx.notify();
            });
            match saved {
                Ok(()) => {
                    let _ = gate.update(cx, |gate, cx| gate.scope_chosen(&account_id, cx));
                }
                Err(err) => tracing::warn!("mirror scope: saving failed: {err}"),
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ninety_days_back_is_a_utc_date() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_764_460_800);
        assert_eq!(floor_for(Some(90), now), "2025-09-01");
        assert_eq!(floor_for(None, now), "all");
    }

    #[test]
    fn a_floor_date_reads_back_as_its_utc_midnight() {
        assert_eq!(date_millis("1970-01-01"), Some(0));
        assert_eq!(date_millis("2024-02-29"), Some(19_782 * 86_400_000));
        assert_eq!(date_millis("all"), None);
        assert_eq!(date_millis("2024-13-01"), None);
    }

    #[test]
    fn calendar_dates_match_known_days() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(19_782), "2024-02-29");
        assert_eq!(civil_date(20_422), "2025-11-30");
    }
}
