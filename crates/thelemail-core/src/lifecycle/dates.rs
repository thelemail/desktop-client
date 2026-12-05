use jiff::Timestamp;

use crate::api::billing::Subscription;
use crate::api::me::LifecycleInfo;
use crate::guard::Stage;

pub const MS_PER_DAY: i64 = 86_400_000;
const DEFAULT_MAILBOX_GB: u64 = 15;
const GIB: f64 = 1_073_741_824.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dates {
    pub end: i64,
    pub suspend: i64,
    pub remove: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ladder {
    pub day: i64,
    pub to_suspend: i64,
    pub to_delete: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    pub now: i64,
    pub dates: Dates,
    pub ladder: Ladder,
    pub grace_days: i64,
    pub retention_days: i64,
    pub came_from_suspended: bool,
    pub mailbox_gb: u64,
}

pub fn parse_ms(iso: &str) -> Option<i64> {
    iso.parse::<Timestamp>().ok().map(Timestamp::as_millisecond)
}

pub fn days_between(from: i64, to: i64) -> i64 {
    (from - to).div_euclid(MS_PER_DAY)
}

pub fn ladder_for(now: i64, dates: &Dates) -> Ladder {
    Ladder {
        day: days_between(now, dates.end).max(0),
        to_suspend: days_between(dates.suspend, now).max(0),
        to_delete: days_between(dates.remove, now).max(0),
    }
}

pub fn context(
    info: Option<&LifecycleInfo>,
    sub: Option<&Subscription>,
    now: i64,
    restore_origin: Option<Stage>,
) -> Context {
    let end = info.and_then(|i| parse_ms(&i.day0)).unwrap_or(now);
    let dates = Dates {
        end,
        suspend: info.and_then(|i| parse_ms(&i.suspend_at)).unwrap_or(end),
        remove: info.and_then(|i| parse_ms(&i.deletion_date)).unwrap_or(end),
    };
    let bounced = info
        .and_then(|i| i.welcome_back.as_ref())
        .and_then(|w| w.bounce_from.as_deref())
        .is_some_and(|from| !from.is_empty());
    Context {
        now,
        dates,
        ladder: ladder_for(now, &dates),
        grace_days: days_between(dates.suspend, dates.end).max(0),
        retention_days: days_between(dates.remove, dates.end).max(0),
        came_from_suspended: restore_origin == Some(Stage::Suspended) || bounced,
        mailbox_gb: mailbox_gb(sub),
    }
}

fn mailbox_gb(sub: Option<&Subscription>) -> u64 {
    match sub.and_then(|s| s.storage_bytes_used) {
        Some(used) if used > 0 => (used as f64 / GIB).round() as u64,
        _ => DEFAULT_MAILBOX_GB,
    }
}

pub fn days_left(purge_at: i64, now: i64) -> i64 {
    let diff = purge_at - now;
    (diff + MS_PER_DAY - 1).div_euclid(MS_PER_DAY).max(0)
}

pub fn timeline_fill(day: i64) -> f32 {
    let v = day as f32;
    let pct = if v <= 0.0 {
        0.0
    } else if v <= 30.0 {
        v / 30.0 * 50.0
    } else {
        50.0 + ((v - 30.0) / 60.0).min(1.0) * 50.0
    };
    pct.clamp(0.0, 100.0)
}

pub fn timeline_here(day: i64) -> Option<usize> {
    match day {
        d if d < 0 => None,
        d if d >= 90 => Some(2),
        d if d >= 30 => Some(1),
        _ => Some(0),
    }
}
