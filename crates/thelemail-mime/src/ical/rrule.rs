use jiff::civil::{Date, Weekday};

use super::{IcalError, MAX_RRULE_BYTES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freq {
    Secondly,
    Minutely,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Freq {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Secondly => "SECONDLY",
            Self::Minutely => "MINUTELY",
            Self::Hourly => "HOURLY",
            Self::Daily => "DAILY",
            Self::Weekly => "WEEKLY",
            Self::Monthly => "MONTHLY",
            Self::Yearly => "YEARLY",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "SECONDLY" => Self::Secondly,
            "MINUTELY" => Self::Minutely,
            "HOURLY" => Self::Hourly,
            "DAILY" => Self::Daily,
            "WEEKLY" => Self::Weekly,
            "MONTHLY" => Self::Monthly,
            "YEARLY" => Self::Yearly,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByDay {
    pub nth: Option<i8>,
    pub weekday: Weekday,
}

impl std::fmt::Display for ByDay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(nth) = self.nth {
            write!(f, "{nth}")?;
        }
        f.write_str(weekday_code(self.weekday))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rrule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<Date>,
    pub by_day: Vec<ByDay>,
    pub by_month: Vec<i8>,
}

pub fn weekday_code(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => "MO",
        Weekday::Tuesday => "TU",
        Weekday::Wednesday => "WE",
        Weekday::Thursday => "TH",
        Weekday::Friday => "FR",
        Weekday::Saturday => "SA",
        Weekday::Sunday => "SU",
    }
}

fn weekday(code: &str) -> Option<Weekday> {
    Some(match code {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

fn by_day(item: &str) -> Option<ByDay> {
    let split = item.len().checked_sub(2)?;
    let (nth, code) = item.split_at_checked(split)?;
    let weekday = weekday(code)?;
    let nth = match nth {
        "" => None,
        n => {
            let digits = n.strip_prefix(['+', '-']).unwrap_or(n);
            if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let value: i8 = n.trim_start_matches('+').parse().ok()?;
            if value == 0 || !(-53..=53).contains(&value) {
                return None;
            }
            Some(value)
        }
    };
    Some(ByDay { nth, weekday })
}

fn positive(value: &str) -> Option<u32> {
    if value.is_empty() || value.len() > 9 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|v| *v > 0)
}

fn until_date(value: &str) -> Option<Date> {
    let date = value.get(..8)?;
    let rest = &value[8..];
    let time_ok = rest.is_empty()
        || (rest.len() >= 7
            && rest.starts_with('T')
            && rest[1..7].bytes().all(|b| b.is_ascii_digit())
            && matches!(&rest[7..], "" | "Z"));
    if !time_ok || !date.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Date::new(
        date[..4].parse().ok()?,
        date[4..6].parse().ok()?,
        date[6..8].parse().ok()?,
    )
    .ok()
}

pub(super) fn parse(value: &str) -> Result<Rrule, IcalError> {
    if value.len() > MAX_RRULE_BYTES {
        return Err(IcalError::TooLarge);
    }
    let mut freq = None;
    let mut rule = Rrule {
        freq: Freq::Daily,
        interval: 1,
        count: None,
        until: None,
        by_day: Vec::new(),
        by_month: Vec::new(),
    };
    for part in value.split(';').filter(|p| !p.is_empty()) {
        let (key, val) = part.split_once('=').ok_or(IcalError::Malformed)?;
        let val = val.to_ascii_uppercase();
        match key.to_ascii_uppercase().as_str() {
            "FREQ" => freq = Some(Freq::parse(&val).ok_or(IcalError::Malformed)?),
            "INTERVAL" => rule.interval = positive(&val).ok_or(IcalError::Malformed)?,
            "COUNT" => rule.count = Some(positive(&val).ok_or(IcalError::Malformed)?),
            "UNTIL" => rule.until = Some(until_date(&val).ok_or(IcalError::Malformed)?),
            "BYDAY" => {
                rule.by_day = val
                    .split(',')
                    .map(by_day)
                    .collect::<Option<_>>()
                    .ok_or(IcalError::Malformed)?;
            }
            "BYMONTH" => {
                rule.by_month = val
                    .split(',')
                    .map(|m| positive(m).filter(|m| *m <= 12).map(|m| m as i8))
                    .collect::<Option<_>>()
                    .ok_or(IcalError::Malformed)?;
            }
            _ => {}
        }
    }
    if rule.count.is_some() && rule.until.is_some() {
        return Err(IcalError::Malformed);
    }
    rule.freq = freq.ok_or(IcalError::Malformed)?;
    Ok(rule)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_outlook_rule() {
        let r = parse("FREQ=WEEKLY;UNTIL=20270331T130000Z;INTERVAL=2;BYDAY=TU,TH;WKST=SU").unwrap();
        assert_eq!(r.freq, Freq::Weekly);
        assert_eq!(r.interval, 2);
        assert_eq!(r.until, Some(jiff::civil::date(2027, 3, 31)));
        let days: Vec<String> = r.by_day.iter().map(ToString::to_string).collect();
        assert_eq!(days, vec!["TU", "TH"]);
    }

    #[test]
    fn parses_ordinals() {
        let r = parse("FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU").unwrap();
        assert_eq!(r.by_month, vec![10]);
        assert_eq!(r.by_day[0].nth, Some(-1));
        assert_eq!(r.by_day[0].to_string(), "-1SU");
    }

    #[test]
    fn refuses_bad_rules() {
        for rule in [
            "",
            "INTERVAL=2",
            "FREQ=FORTNIGHTLY",
            "FREQ=DAILY;INTERVAL=0",
            "FREQ=DAILY;COUNT=-1",
            "FREQ=DAILY;COUNT=1;UNTIL=20270101",
            "FREQ=WEEKLY;BYDAY=XX",
            "FREQ=WEEKLY;BYDAY=0MO",
            "FREQ=WEEKLY;BYDAY=54MO",
            "FREQ=DAILY;UNTIL=2027",
            "FREQ=YEARLY;BYMONTH=13",
            "FREQ",
        ] {
            assert!(parse(rule).is_err(), "{rule}");
        }
        assert_eq!(
            parse(&format!("FREQ=DAILY;X-PAD={}", "a".repeat(MAX_RRULE_BYTES))),
            Err(IcalError::TooLarge)
        );
    }
}
