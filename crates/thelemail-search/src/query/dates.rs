use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};

const DAY_MS: i64 = 86_400_000;

pub fn valid_time_zone(name: &str) -> String {
    if TimeZone::get(name).is_ok() {
        name.to_owned()
    } else {
        "UTC".to_owned()
    }
}

fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap_or(TimeZone::UTC)
}

fn ascii_number(value: &str, min: usize, max: usize) -> Option<u64> {
    if value.len() < min || value.len() > max || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

pub fn absolute_date(value: &str, time_zone: &str) -> Option<i64> {
    let separator = if value.contains('-') { '-' } else { '/' };
    let normalized: String = value
        .chars()
        .map(|c| if c == '/' || c == '-' { separator } else { c })
        .collect();
    let mut parts = normalized.split(separator);
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let year = ascii_number(y, 4, 4)?;
    let month = ascii_number(m, 1, 2)?;
    let day = ascii_number(d, 1, 2)?;
    if year < 1 || !(1..=12).contains(&month) || day < 1 {
        return None;
    }
    let date = Date::new(year as i16, month as i8, day as i8).ok()?;
    let zoned = date.to_zoned_datetime(zone(time_zone)).ok()?;
    Some(zoned.timestamp().as_millisecond())
}

pub fn relative_date(value: &str, now: i64, time_zone: &str) -> Option<i64> {
    let (at, unit) = value.char_indices().last()?;
    let unit = unit.to_ascii_lowercase();
    let digits = &value[..at];
    let amount = ascii_number(digits, 1, 6)? as i64;
    let max = match unit {
        'd' => 3_660_000,
        'm' => 120_000,
        'y' => 10_000,
        _ => return None,
    };
    if amount > max {
        return None;
    }
    if unit == 'd' {
        return Some(now - amount * DAY_MS);
    }
    let zoned = Timestamp::from_millisecond(now)
        .ok()?
        .to_zoned_datetime(zone(time_zone));
    let span = if unit == 'm' {
        Span::new().try_months(amount).ok()?
    } else {
        Span::new().try_years(amount).ok()?
    };
    let shifted = zoned.checked_sub(span).ok()?;
    Some(shifted.timestamp().as_millisecond())
}
