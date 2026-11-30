use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::row::MailRow;
use crate::api::messages::Sort;

const SIX_DAYS_MS: i64 = 6 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayBucket {
    Today,
    ThisWeek,
    Earlier,
}

impl DayBucket {
    pub const ORDER: [Self; 3] = [Self::Today, Self::ThisWeek, Self::Earlier];
}

fn civil(epoch_ms: i64, tz: &TimeZone) -> Option<jiff::civil::Date> {
    Timestamp::from_millisecond(epoch_ms)
        .ok()
        .map(|t| tz.to_datetime(t).date())
}

pub fn bucket_in(epoch_ms: i64, now_ms: i64, tz: &TimeZone) -> DayBucket {
    if civil(epoch_ms, tz).is_some() && civil(epoch_ms, tz) == civil(now_ms, tz) {
        return DayBucket::Today;
    }
    let diff = now_ms - epoch_ms;
    if (0..SIX_DAYS_MS).contains(&diff) {
        DayBucket::ThisWeek
    } else {
        DayBucket::Earlier
    }
}

pub fn bucket(epoch_ms: i64, now_ms: i64) -> DayBucket {
    bucket_in(epoch_ms, now_ms, &TimeZone::system())
}

pub fn group_in<'a>(
    rows: &'a [MailRow],
    sort: Sort,
    now_ms: i64,
    tz: &TimeZone,
) -> Vec<(DayBucket, Vec<&'a MailRow>)> {
    let mut order = DayBucket::ORDER.to_vec();
    if sort == Sort::Oldest {
        order.reverse();
    }
    order
        .into_iter()
        .filter_map(|b| {
            let members: Vec<&MailRow> = rows
                .iter()
                .filter(|r| bucket_in(r.epoch, now_ms, tz) == b)
                .collect();
            (!members.is_empty()).then_some((b, members))
        })
        .collect()
}

pub fn group(rows: &[MailRow], sort: Sort, now_ms: i64) -> Vec<(DayBucket, Vec<&MailRow>)> {
    group_in(rows, sort, now_ms, &TimeZone::system())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayBounds {
    pub start: i64,
    pub end: i64,
}

pub fn day_bounds(now_ms: i64, tz: &TimeZone) -> DayBounds {
    let Some(today) = civil(now_ms, tz) else {
        return DayBounds {
            start: now_ms,
            end: now_ms,
        };
    };
    let edge = |date: jiff::civil::Date| {
        tz.to_timestamp(date.to_datetime(jiff::civil::Time::midnight()))
            .map(|t| t.as_millisecond())
            .ok()
    };
    match (edge(today), today.tomorrow().ok().and_then(edge)) {
        (Some(start), Some(end)) => DayBounds { start, end },
        _ => DayBounds {
            start: now_ms,
            end: now_ms,
        },
    }
}

pub fn bucket_within(epoch_ms: i64, now_ms: i64, day: DayBounds) -> DayBucket {
    if (day.start..day.end).contains(&epoch_ms) {
        return DayBucket::Today;
    }
    if (0..SIX_DAYS_MS).contains(&(now_ms - epoch_ms)) {
        DayBucket::ThisWeek
    } else {
        DayBucket::Earlier
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precomputed_day_bounds_bucket_like_the_calendar_comparison() {
        for zone in [
            "Europe/Lisbon",
            "America/New_York",
            "Pacific/Auckland",
            "UTC",
        ] {
            let tz = TimeZone::get(zone).unwrap();
            for now in [
                "2026-11-30T00:10:00Z",
                "2026-11-30T23:50:00Z",
                "2026-03-29T01:30:00Z",
                "2026-11-01T06:30:00Z",
            ] {
                let now: i64 = now.parse::<Timestamp>().unwrap().as_millisecond();
                let day = day_bounds(now, &tz);
                let hour = 60 * 60 * 1000;
                for k in -24 * 9..=26 {
                    let epoch = now + k * hour;
                    assert_eq!(
                        bucket_within(epoch, now, day),
                        bucket_in(epoch, now, &tz),
                        "{zone} {now} {k}"
                    );
                }
            }
        }
    }
}
