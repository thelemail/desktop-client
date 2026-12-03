use jiff::civil::{Date, DateTime};
use jiff::tz::{Offset, TimeZone};
use jiff::{SignedDuration, Span, Timestamp};

use super::IcalError;
use super::lex::Property;
use super::rrule::{self, Freq};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    Date(Date),
    Utc(Timestamp),
    Local {
        wall: DateTime,
        tzid: Option<String>,
        at: Option<Timestamp>,
    },
}

impl When {
    pub fn instant(&self) -> Option<Timestamp> {
        match self {
            Self::Date(_) => None,
            Self::Utc(at) => Some(*at),
            Self::Local { at, .. } => *at,
        }
    }

    pub fn is_date(&self) -> bool {
        matches!(self, Self::Date(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTime {
    pub value: String,
    pub tzid: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct Observance {
    pub start: DateTime,
    pub offset_from: Offset,
    pub offset_to: Offset,
    pub yearly: Option<(i8, i8, jiff::civil::Weekday, Option<Date>)>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Zones {
    pub zones: Vec<(String, Vec<Observance>)>,
}

fn digits(value: &str) -> bool {
    value.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn date(value: &str) -> Result<Date, IcalError> {
    if value.len() != 8 || !digits(value) {
        return Err(IcalError::Malformed);
    }
    let year: i16 = value[..4].parse().map_err(|_| IcalError::Malformed)?;
    let month: i8 = value[4..6].parse().map_err(|_| IcalError::Malformed)?;
    let day: i8 = value[6..8].parse().map_err(|_| IcalError::Malformed)?;
    Date::new(year, month, day).map_err(|_| IcalError::Malformed)
}

pub(super) fn date_time(value: &str) -> Result<(DateTime, bool), IcalError> {
    let (body, utc) = match value.strip_suffix('Z') {
        Some(body) => (body, true),
        None => (value, false),
    };
    if body.len() != 15 || body.as_bytes()[8] != b'T' || !digits(&body[9..]) {
        return Err(IcalError::Malformed);
    }
    let day = date(&body[..8])?;
    let hour: i8 = body[9..11].parse().map_err(|_| IcalError::Malformed)?;
    let minute: i8 = body[11..13].parse().map_err(|_| IcalError::Malformed)?;
    let second: i8 = body[13..15].parse().map_err(|_| IcalError::Malformed)?;
    let second = second.min(59);
    let wall = day.to_datetime(
        jiff::civil::Time::new(hour, minute, second, 0).map_err(|_| IcalError::Malformed)?,
    );
    Ok((wall, utc))
}

pub(super) fn offset(value: &str) -> Result<Offset, IcalError> {
    let (sign, rest) = match value.as_bytes().first() {
        Some(b'+') => (1, &value[1..]),
        Some(b'-') => (-1, &value[1..]),
        _ => return Err(IcalError::Malformed),
    };
    if !(rest.len() == 4 || rest.len() == 6) || !digits(rest) {
        return Err(IcalError::Malformed);
    }
    let hours: i32 = rest[..2].parse().map_err(|_| IcalError::Malformed)?;
    let minutes: i32 = rest[2..4].parse().map_err(|_| IcalError::Malformed)?;
    let seconds: i32 = rest
        .get(4..6)
        .map_or(Ok(0), str::parse)
        .map_err(|_| IcalError::Malformed)?;
    if minutes > 59 || seconds > 59 {
        return Err(IcalError::Malformed);
    }
    Offset::from_seconds(sign * (hours * 3600 + minutes * 60 + seconds))
        .map_err(|_| IcalError::Malformed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Duration {
    pub negative: bool,
    pub days: i64,
    pub seconds: i64,
}

pub(super) fn duration(value: &str) -> Result<Duration, IcalError> {
    let (negative, rest) = match value.as_bytes().first() {
        Some(b'-') => (true, &value[1..]),
        Some(b'+') => (false, &value[1..]),
        _ => (false, value),
    };
    let rest = rest.strip_prefix('P').ok_or(IcalError::Malformed)?;
    let mut days = 0i64;
    let mut seconds = 0i64;
    let mut in_time = false;
    let mut number = String::new();
    let mut any = false;
    for c in rest.chars() {
        match c {
            '0'..='9' => {
                if number.len() >= 6 {
                    return Err(IcalError::Malformed);
                }
                number.push(c);
            }
            'T' if !in_time && number.is_empty() => in_time = true,
            unit => {
                let n: i64 = number.parse().map_err(|_| IcalError::Malformed)?;
                number.clear();
                any = true;
                match (unit, in_time) {
                    ('W', false) => days += n * 7,
                    ('D', false) => days += n,
                    ('H', true) => seconds += n * 3600,
                    ('M', true) => seconds += n * 60,
                    ('S', true) => seconds += n,
                    _ => return Err(IcalError::Malformed),
                }
            }
        }
    }
    if !number.is_empty() || !any {
        return Err(IcalError::Malformed);
    }
    Ok(Duration {
        negative,
        days,
        seconds,
    })
}

impl Zones {
    pub fn add(&mut self, tzid: String, observances: Vec<Observance>) {
        if !observances.is_empty() {
            self.zones.push((tzid, observances));
        }
    }

    fn embedded(&self, tzid: &str) -> Option<&[Observance]> {
        self.zones
            .iter()
            .find(|(id, _)| id == tzid)
            .map(|(_, obs)| obs.as_slice())
    }

    pub fn resolve(&self, tzid: &str, wall: DateTime) -> Option<Timestamp> {
        if let Ok(tz) = TimeZone::get(tzid) {
            return tz.to_ambiguous_timestamp(wall).compatible().ok();
        }
        let observances = self.embedded(tzid)?;
        let offset = offset_at(observances, wall)?;
        offset.to_timestamp(wall).ok()
    }
}

fn onset(ob: &Observance, year: i16) -> Option<DateTime> {
    let (month, nth, weekday, until) = ob.yearly?;
    let day = Date::new(year, month, 1)
        .ok()?
        .nth_weekday_of_month(nth, weekday)
        .ok()?;
    if until.is_some_and(|until| day > until) {
        return None;
    }
    let at = day.to_datetime(ob.start.time());
    (at >= ob.start).then_some(at)
}

fn offset_at(observances: &[Observance], wall: DateTime) -> Option<Offset> {
    let mut best: Option<(DateTime, Offset)> = None;
    for ob in observances {
        let candidates: Vec<DateTime> = if ob.yearly.is_some() {
            [wall.year() - 1, wall.year()]
                .into_iter()
                .filter_map(|year| onset(ob, year))
                .collect()
        } else {
            vec![ob.start]
        };
        for at in candidates.into_iter().filter(|at| *at <= wall) {
            if best.is_none_or(|(prev, _)| at > prev) {
                best = Some((at, ob.offset_to));
            }
        }
    }
    best.map(|(_, offset)| offset).or_else(|| {
        observances
            .iter()
            .min_by_key(|ob| ob.start)
            .map(|ob| ob.offset_from)
    })
}

pub(super) fn observance(props: &[Property]) -> Result<Option<Observance>, IcalError> {
    let find = |name: &str| props.iter().find(|p| p.name == name);
    let (Some(start), Some(from), Some(to)) =
        (find("DTSTART"), find("TZOFFSETFROM"), find("TZOFFSETTO"))
    else {
        return Ok(None);
    };
    let (start, _) = date_time(&start.value)?;
    let yearly = match find("RRULE") {
        None => None,
        Some(prop) => {
            let rule = rrule::parse(&prop.value)?;
            match (rule.freq, rule.by_month.as_slice(), rule.by_day.as_slice()) {
                (Freq::Yearly, [month], [day]) => {
                    Some((*month, day.nth.unwrap_or(1), day.weekday, rule.until))
                }
                _ => return Ok(None),
            }
        }
    };
    Ok(Some(Observance {
        start,
        offset_from: offset(&from.value)?,
        offset_to: offset(&to.value)?,
        yearly,
    }))
}

pub(super) fn when(prop: &Property, zones: &Zones) -> Result<(When, RawTime), IcalError> {
    let tzid = prop
        .param("TZID")
        .filter(|t| !t.is_empty())
        .map(str::to_owned);
    let raw = RawTime {
        value: prop.value.clone(),
        tzid: tzid.clone(),
    };
    let is_date = prop
        .param("VALUE")
        .is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
        || prop.value.len() == 8;
    if is_date {
        return Ok((When::Date(date(&prop.value)?), raw));
    }
    let (wall, utc) = date_time(&prop.value)?;
    if utc {
        let at = Offset::UTC
            .to_timestamp(wall)
            .map_err(|_| IcalError::Malformed)?;
        return Ok((When::Utc(at), raw));
    }
    let at = tzid.as_deref().and_then(|id| zones.resolve(id, wall));
    Ok((When::Local { wall, tzid, at }, raw))
}

pub(super) fn add(start: &When, d: Duration, zones: &Zones) -> Option<When> {
    let sign = if d.negative { -1 } else { 1 };
    match start {
        When::Date(day) => day
            .checked_add(Span::new().try_days(sign * d.days).ok()?)
            .ok()
            .map(When::Date),
        When::Utc(at) => at
            .checked_add(SignedDuration::from_secs(
                sign * (d.days * 86_400 + d.seconds),
            ))
            .ok()
            .map(When::Utc),
        When::Local { wall, tzid, .. } => {
            let span = Span::new()
                .try_days(sign * d.days)
                .ok()?
                .try_seconds(sign * d.seconds)
                .ok()?;
            let wall = wall.checked_add(span).ok()?;
            let at = tzid.as_deref().and_then(|id| zones.resolve(id, wall));
            Some(When::Local {
                wall,
                tzid: tzid.clone(),
                at,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date as d;

    fn prop(line: &str) -> Property {
        super::super::lex::parse_line(line).unwrap()
    }

    #[test]
    fn parses_values() {
        let zones = Zones::default();
        assert_eq!(
            when(&prop("DTSTART;VALUE=DATE:20261219"), &zones)
                .unwrap()
                .0,
            When::Date(d(2026, 12, 19))
        );
        let (utc, _) = when(&prop("DTSTART:20261216T233000Z"), &zones).unwrap();
        assert_eq!(utc.instant().unwrap().to_string(), "2026-12-16T23:30:00Z");
        let (berlin, raw) =
            when(&prop("DTSTART;TZID=Europe/Berlin:20261208T100000"), &zones).unwrap();
        assert_eq!(
            berlin.instant().unwrap().to_string(),
            "2026-12-08T09:00:00Z"
        );
        assert_eq!(raw.tzid.as_deref(), Some("Europe/Berlin"));
        let (floating, _) = when(&prop("DTSTART:20270102T090000"), &zones).unwrap();
        assert_eq!(floating.instant(), None);
        for bad in [
            "DTSTART:2026121",
            "DTSTART:20261301T000000",
            "DTSTART:20261201X000000",
            "DTSTART:20261201T250000",
            "DTSTART;VALUE=DATE:20261201T000000",
            "DTSTART:20261201T000000ZZ",
        ] {
            assert!(when(&prop(bad), &zones).is_err(), "{bad}");
        }
    }

    #[test]
    fn resolves_windows_zone_from_vtimezone() {
        let std = Observance {
            start: d(1601, 1, 1).at(3, 0, 0, 0),
            offset_from: offset("+0200").unwrap(),
            offset_to: offset("+0100").unwrap(),
            yearly: Some((10, -1, jiff::civil::Weekday::Sunday, None)),
        };
        let dst = Observance {
            start: d(1601, 1, 1).at(2, 0, 0, 0),
            offset_from: offset("+0100").unwrap(),
            offset_to: offset("+0200").unwrap(),
            yearly: Some((3, -1, jiff::civil::Weekday::Sunday, None)),
        };
        let mut zones = Zones::default();
        zones.add("W. Europe Standard Time".into(), vec![std, dst]);
        let winter = zones.resolve("W. Europe Standard Time", d(2026, 12, 15).at(14, 0, 0, 0));
        assert_eq!(winter.unwrap().to_string(), "2026-12-15T13:00:00Z");
        let summer = zones.resolve("W. Europe Standard Time", d(2026, 7, 1).at(14, 0, 0, 0));
        assert_eq!(summer.unwrap().to_string(), "2026-07-01T12:00:00Z");
        let january = zones.resolve("W. Europe Standard Time", d(2027, 1, 5).at(9, 0, 0, 0));
        assert_eq!(january.unwrap().to_string(), "2027-01-05T08:00:00Z");
        assert_eq!(
            zones.resolve("Atlantis Standard Time", d(2027, 1, 5).at(9, 0, 0, 0)),
            None
        );
    }

    #[test]
    fn resolves_fixed_observances() {
        let mut zones = Zones::default();
        zones.add(
            "Custom".into(),
            vec![Observance {
                start: d(1970, 1, 1).at(0, 0, 0, 0),
                offset_from: offset("+0530").unwrap(),
                offset_to: offset("+0530").unwrap(),
                yearly: None,
            }],
        );
        let at = zones
            .resolve("Custom", d(2026, 12, 1).at(10, 0, 0, 0))
            .unwrap();
        assert_eq!(at.to_string(), "2026-12-01T04:30:00Z");
    }

    #[test]
    fn parses_durations() {
        assert_eq!(
            duration("PT1H45M").unwrap(),
            Duration {
                negative: false,
                days: 0,
                seconds: 6300
            }
        );
        assert_eq!(
            duration("-P1W2D").unwrap(),
            Duration {
                negative: true,
                days: 9,
                seconds: 0
            }
        );
        assert_eq!(
            duration("P0DT0H10M0S").unwrap(),
            Duration {
                negative: false,
                days: 0,
                seconds: 600
            }
        );
        for bad in [
            "",
            "P",
            "PT",
            "P1H",
            "PT1D",
            "1D",
            "P1",
            "P9999999D",
            "PT1H1",
        ] {
            assert!(duration(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parses_offsets() {
        assert_eq!(offset("-0430").unwrap().seconds(), -16200);
        assert_eq!(offset("+013015").unwrap().seconds(), 5415);
        for bad in ["0100", "+01", "+0160", "+01000", "-ab00"] {
            assert!(offset(bad).is_err(), "{bad}");
        }
    }
}
