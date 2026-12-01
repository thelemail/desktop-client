use jiff::civil::{Date, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};

pub const MORNING_HOUR: i8 = 8;
pub const AFTERNOON_HOUR: i8 = 13;
pub const EVENING_HOUR: i8 = 18;

pub const SNOOZE_MIN_LEAD: SignedDuration = SignedDuration::from_secs(60);
pub const SNOOZE_MAX_DAYS: i64 = 365;
pub const SCHEDULE_MIN_LEAD: SignedDuration = SignedDuration::from_secs(120);
pub const SCHEDULE_MAX_DAYS: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetId {
    LaterToday,
    Tomorrow,
    ThisWeekend,
    NextWeek,
    TomorrowMorning,
    TomorrowAfternoon,
    MondayMorning,
}

impl PresetId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LaterToday => "later-today",
            Self::Tomorrow => "tomorrow",
            Self::ThisWeekend => "this-weekend",
            Self::NextWeek => "next-week",
            Self::TomorrowMorning => "tomorrow-morning",
            Self::TomorrowAfternoon => "tomorrow-afternoon",
            Self::MondayMorning => "monday-morning",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimePreset {
    pub id: PresetId,
    pub when: ZonedDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeBounds {
    pub now: Timestamp,
    pub min: Timestamp,
    pub max: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeRangeError {
    Invalid,
    Past,
    TooSoon,
    TooFar,
}

fn bounds(now: Timestamp, lead: SignedDuration, days: i64) -> TimeBounds {
    TimeBounds {
        now,
        min: now.saturating_add(lead).unwrap_or(now),
        max: now
            .saturating_add(SignedDuration::from_hours(24 * days))
            .unwrap_or(now),
    }
}

pub fn snooze_bounds(now: Timestamp) -> TimeBounds {
    bounds(now, SNOOZE_MIN_LEAD, SNOOZE_MAX_DAYS)
}

pub fn schedule_bounds(now: Timestamp) -> TimeBounds {
    bounds(now, SCHEDULE_MIN_LEAD, SCHEDULE_MAX_DAYS)
}

pub fn validate_when(when: Option<Timestamp>, bounds: &TimeBounds) -> Result<(), TimeRangeError> {
    let Some(t) = when else {
        return Err(TimeRangeError::Invalid);
    };
    if t <= bounds.now {
        Err(TimeRangeError::Past)
    } else if t < bounds.min {
        Err(TimeRangeError::TooSoon)
    } else if t > bounds.max {
        Err(TimeRangeError::TooFar)
    } else {
        Ok(())
    }
}

fn at(date: Date, hour: i8, tz: &TimeZone) -> Option<ZonedDateTime> {
    date.at(hour, 0, 0, 0).to_zoned_datetime(tz.clone()).ok()
}

fn days_after(date: Date, days: i64) -> Option<Date> {
    date.checked_add(jiff::Span::new().days(days)).ok()
}

pub fn today_at(now: &ZonedDateTime, hour: i8) -> Option<ZonedDateTime> {
    at(now.date(), hour, now.time_zone())
}

pub fn tomorrow_at(now: &ZonedDateTime, hour: i8) -> Option<ZonedDateTime> {
    at(days_after(now.date(), 1)?, hour, now.time_zone())
}

pub fn next_weekday_at(now: &ZonedDateTime, weekday: Weekday, hour: i8) -> Option<ZonedDateTime> {
    let today = now.date();
    let delta = match (weekday.to_sunday_zero_offset() - today.weekday().to_sunday_zero_offset())
        .rem_euclid(7)
    {
        0 => 7,
        d => d,
    };
    at(days_after(today, i64::from(delta))?, hour, now.time_zone())
}

fn keep(
    candidates: Vec<(PresetId, Option<ZonedDateTime>)>,
    bounds: &TimeBounds,
) -> Vec<TimePreset> {
    candidates
        .into_iter()
        .filter_map(|(id, when)| {
            let when = when?;
            validate_when(Some(when.timestamp()), bounds)
                .ok()
                .map(|()| TimePreset { id, when })
        })
        .collect()
}

pub fn snooze_presets(now: &ZonedDateTime) -> Vec<TimePreset> {
    let mut candidates = vec![
        (PresetId::LaterToday, today_at(now, EVENING_HOUR)),
        (PresetId::Tomorrow, tomorrow_at(now, MORNING_HOUR)),
    ];
    if !matches!(now.weekday(), Weekday::Saturday | Weekday::Sunday) {
        candidates.push((
            PresetId::ThisWeekend,
            next_weekday_at(now, Weekday::Saturday, MORNING_HOUR),
        ));
    }
    candidates.push((
        PresetId::NextWeek,
        next_weekday_at(now, Weekday::Monday, MORNING_HOUR),
    ));
    keep(candidates, &snooze_bounds(now.timestamp()))
}

pub fn schedule_presets(now: &ZonedDateTime) -> Vec<TimePreset> {
    let candidates = vec![
        (PresetId::LaterToday, today_at(now, EVENING_HOUR)),
        (PresetId::TomorrowMorning, tomorrow_at(now, MORNING_HOUR)),
        (
            PresetId::TomorrowAfternoon,
            tomorrow_at(now, AFTERNOON_HOUR),
        ),
        (
            PresetId::MondayMorning,
            next_weekday_at(now, Weekday::Monday, MORNING_HOUR),
        ),
    ];
    keep(candidates, &schedule_bounds(now.timestamp()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Preset {
        id: String,
        when: i64,
    }

    #[derive(Deserialize)]
    struct PresetCase {
        zone: String,
        now: i64,
        snooze: Vec<Preset>,
        schedule: Vec<Preset>,
    }

    #[derive(Deserialize)]
    struct Validation {
        now: i64,
        when: i64,
        snooze: Option<String>,
        schedule: Option<String>,
    }

    #[derive(Deserialize)]
    struct Fixtures {
        presets: Vec<PresetCase>,
        validations: Vec<Validation>,
    }

    fn fixtures() -> Fixtures {
        serde_json::from_str(include_str!("../../../fixtures/mail/time_presets.json"))
            .expect("fixtures")
    }

    fn flat(presets: &[TimePreset]) -> Vec<(String, i64)> {
        presets
            .iter()
            .map(|p| {
                (
                    p.id.as_str().to_owned(),
                    p.when.timestamp().as_millisecond(),
                )
            })
            .collect()
    }

    fn expected(presets: &[Preset]) -> Vec<(String, i64)> {
        presets.iter().map(|p| (p.id.clone(), p.when)).collect()
    }

    fn code(r: Result<(), TimeRangeError>) -> Option<String> {
        r.err().map(|e| {
            match e {
                TimeRangeError::Invalid => "invalid",
                TimeRangeError::Past => "past",
                TimeRangeError::TooSoon => "too_soon",
                TimeRangeError::TooFar => "too_far",
            }
            .to_owned()
        })
    }

    #[test]
    fn presets_match_web() {
        for case in fixtures().presets {
            let tz = TimeZone::get(&case.zone).expect("zone");
            let now = Timestamp::from_millisecond(case.now)
                .expect("now")
                .to_zoned_datetime(tz);
            assert_eq!(
                flat(&snooze_presets(&now)),
                expected(&case.snooze),
                "snooze {} {}",
                case.zone,
                now
            );
            assert_eq!(
                flat(&schedule_presets(&now)),
                expected(&case.schedule),
                "schedule {} {}",
                case.zone,
                now
            );
        }
    }

    #[test]
    fn validation_matches_web() {
        for v in fixtures().validations {
            let now = Timestamp::from_millisecond(v.now).expect("now");
            let when = Timestamp::from_millisecond(v.when).ok();
            assert_eq!(code(validate_when(when, &snooze_bounds(now))), v.snooze);
            assert_eq!(code(validate_when(when, &schedule_bounds(now))), v.schedule);
        }
    }

    #[test]
    fn missing_time_is_invalid() {
        let now = Timestamp::from_second(1_780_000_000).expect("now");
        assert_eq!(
            validate_when(None, &snooze_bounds(now)),
            Err(TimeRangeError::Invalid)
        );
    }

    #[test]
    fn weekend_is_left_out_on_weekends() {
        let tz = TimeZone::get("Europe/Lisbon").expect("zone");
        let saturday = jiff::civil::date(2026, 6, 13)
            .at(9, 0, 0, 0)
            .to_zoned_datetime(tz.clone())
            .expect("saturday");
        let ids: Vec<_> = snooze_presets(&saturday).iter().map(|p| p.id).collect();
        assert!(!ids.contains(&PresetId::ThisWeekend));
        let monday = jiff::civil::date(2026, 6, 8)
            .at(9, 0, 0, 0)
            .to_zoned_datetime(tz)
            .expect("monday");
        let next = snooze_presets(&monday)
            .into_iter()
            .find(|p| p.id == PresetId::NextWeek)
            .expect("next week");
        assert_eq!(next.when.date(), jiff::civil::date(2026, 6, 15));
    }
}
