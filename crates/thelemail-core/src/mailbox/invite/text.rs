use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use thelemail_i18n::DateStyle;
use thelemail_i18n::dates::{format_clock, format_date_long, format_month_short, format_weekday};
use thelemail_i18n::m;
use thelemail_mime::ical::{Freq, Rrule, When};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateBox {
    pub month: String,
    pub day: String,
}

enum Point<'a> {
    Day(Date),
    Moment(i64),
    Wall(DateTime, Option<&'a str>),
}

fn utc(style: &DateStyle) -> DateStyle {
    DateStyle {
        time_zone: TimeZone::UTC,
        ..style.clone()
    }
}

fn wall_ms(wall: DateTime) -> Option<i64> {
    TimeZone::UTC
        .to_timestamp(wall)
        .ok()
        .map(|t| t.as_millisecond())
}

fn point(when: &When) -> Point<'_> {
    match when {
        When::Date(day) => Point::Day(*day),
        When::Utc(at) => Point::Moment(at.as_millisecond()),
        When::Local { at: Some(at), .. } => Point::Moment(at.as_millisecond()),
        When::Local {
            wall,
            tzid,
            at: None,
        } => Point::Wall(*wall, tzid.as_deref()),
    }
}

fn located(point: &Point, style: &DateStyle) -> Option<(i64, DateStyle)> {
    match point {
        Point::Day(day) => Some((
            wall_ms(day.to_datetime(jiff::civil::Time::midnight()))?,
            utc(style),
        )),
        Point::Moment(ms) => Some((*ms, style.clone())),
        Point::Wall(wall, _) => Some((wall_ms(*wall)?, utc(style))),
    }
}

fn day_text(ms: i64, style: &DateStyle) -> String {
    format!(
        "{}, {}",
        format_weekday(ms, false, style),
        format_date_long(ms, style)
    )
}

fn full_text(ms: i64, style: &DateStyle) -> String {
    m::mailbox_event_when(
        format_weekday(ms, false, style),
        format_date_long(ms, style),
        format_clock(ms, style),
    )
}

fn local_date(ms: i64, style: &DateStyle) -> Option<Date> {
    let at = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some(style.time_zone.to_datetime(at).date())
}

pub fn date_box(start: Option<&When>, style: &DateStyle) -> Option<DateBox> {
    let (ms, style) = located(&point(start?), style)?;
    let day = local_date(ms, &style)?;
    Some(DateBox {
        month: format_month_short(ms, &style).to_uppercase(),
        day: day.day().to_string(),
    })
}

pub fn when_text(start: Option<&When>, end: Option<&When>, style: &DateStyle) -> Option<String> {
    let first = point(start?);
    let label = match &first {
        Point::Wall(_, Some(tzid)) => format!(" ({tzid})"),
        _ => String::new(),
    };
    if let Point::Day(from) = first {
        let (from_ms, day_style) = located(&first, style)?;
        let last = match end.map(point) {
            Some(Point::Day(to)) if to > from => to.yesterday().ok()?,
            _ => from,
        };
        let start_text = day_text(from_ms, &day_style);
        if last == from {
            return Some(start_text);
        }
        let (last_ms, _) = located(&Point::Day(last), style)?;
        return Some(format!(
            "{start_text} \u{2192} {}",
            day_text(last_ms, &day_style)
        ));
    }
    let (from_ms, from_style) = located(&first, style)?;
    let start_text = format!("{}{label}", full_text(from_ms, &from_style));
    let Some(last) = end.map(point) else {
        return Some(start_text);
    };
    if matches!(last, Point::Day(_)) {
        return Some(start_text);
    }
    let (to_ms, to_style) = located(&last, style)?;
    if to_ms <= from_ms {
        return Some(start_text);
    }
    if local_date(to_ms, &to_style) == local_date(from_ms, &from_style) {
        return Some(format!(
            "{} \u{2192} {}{label}",
            full_text(from_ms, &from_style),
            format_clock(to_ms, &to_style)
        ));
    }
    Some(format!(
        "{} \u{2192} {}{label}",
        full_text(from_ms, &from_style),
        full_text(to_ms, &to_style)
    ))
}

fn weekday_name(day: jiff::civil::Weekday, style: &DateStyle) -> String {
    let monday = jiff::civil::date(2026, 1, 5);
    let at = monday
        .checked_add(jiff::Span::new().days(i64::from(day.to_monday_zero_offset())))
        .unwrap_or(monday);
    wall_ms(at.to_datetime(jiff::civil::Time::midnight()))
        .map(|ms| format_weekday(ms, false, &utc(style)))
        .unwrap_or_default()
}

pub fn repeat_text(rule: &Rrule, style: &DateStyle) -> String {
    let interval = u64::from(rule.interval);
    let mut text = match rule.freq {
        Freq::Daily => m::desktop_invite_repeats_daily(interval),
        Freq::Weekly => m::desktop_invite_repeats_weekly(interval),
        Freq::Monthly => m::desktop_invite_repeats_monthly(interval),
        Freq::Yearly => m::desktop_invite_repeats_yearly(interval),
        _ => m::desktop_invite_repeats().to_owned(),
    };
    if rule.freq == Freq::Weekly && !rule.by_day.is_empty() {
        let days = rule
            .by_day
            .iter()
            .map(|d| weekday_name(d.weekday, style))
            .collect::<Vec<_>>()
            .join(", ");
        text = m::desktop_invite_repeats_on(text, days);
    }
    if let Some(count) = rule.count {
        text = m::desktop_invite_repeats_times(u64::from(count), text);
    } else if let Some(until) = rule.until
        && let Some(ms) = wall_ms(until.to_datetime(jiff::civil::Time::midnight()))
    {
        text = m::desktop_invite_repeats_until(text, format_date_long(ms, &utc(style)));
    }
    text
}

#[cfg(test)]
mod tests {
    use thelemail_i18n::{DateFormat, Locale, TimeFormat, set_locale};
    use thelemail_mime::ical;

    use super::*;

    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/ical");

    fn style(zone: &str, time: TimeFormat) -> DateStyle {
        DateStyle {
            locale: Locale::En,
            date_format: DateFormat::Dmy,
            time_format: time,
            time_zone: TimeZone::get(zone).unwrap(),
        }
    }

    fn invite(file: &str) -> ical::Invite {
        ical::parse(&std::fs::read(format!("{DIR}/{file}")).unwrap(), None).unwrap()
    }

    fn when(file: &str, s: &DateStyle) -> String {
        let inv = invite(file);
        when_text(inv.start.as_ref(), inv.end.as_ref(), s).unwrap()
    }

    #[test]
    fn shows_times_in_the_users_zone() {
        set_locale(Locale::En);
        let lisbon = style("Europe/Lisbon", TimeFormat::H24);
        assert_eq!(
            when("outlook-request.ics", &lisbon),
            "Tue, 15 Dec 2026, 13:00 \u{2192} 14:00"
        );
        let ny = style("America/New_York", TimeFormat::H12);
        assert_eq!(
            when("google-request.ics", &ny),
            "Thu, 10 Dec 2026, 10:00 AM \u{2192} 11:00 AM"
        );
        let tokyo = style("Asia/Tokyo", TimeFormat::H24);
        assert_eq!(
            when("duration-utc.ics", &tokyo),
            "Thu, 17 Dec 2026, 08:30 \u{2192} 10:15"
        );
        let berlin = style("Europe/Berlin", TimeFormat::H24);
        assert_eq!(
            when("duration-utc.ics", &berlin),
            "Thu, 17 Dec 2026, 00:30 \u{2192} 02:15"
        );
    }

    #[test]
    fn crosses_midnight_with_full_dates() {
        set_locale(Locale::En);
        let lisbon = style("Europe/Lisbon", TimeFormat::H24);
        assert_eq!(
            when("duration-utc.ics", &lisbon),
            "Wed, 16 Dec 2026, 23:30 \u{2192} Thu, 17 Dec 2026, 01:15"
        );
    }

    #[test]
    fn all_day_ranges_are_inclusive_and_zone_free() {
        set_locale(Locale::En);
        let ny = style("America/Los_Angeles", TimeFormat::H24);
        assert_eq!(
            when("apple-allday.ics", &ny),
            "Sat, 19 Dec 2026 \u{2192} Sun, 20 Dec 2026"
        );
        let one = ical::When::Date(jiff::civil::date(2026, 12, 19));
        let next = ical::When::Date(jiff::civil::date(2026, 12, 20));
        assert_eq!(
            when_text(Some(&one), Some(&next), &ny).as_deref(),
            Some("Sat, 19 Dec 2026")
        );
        let boxed = date_box(Some(&one), &style("Pacific/Kiritimati", TimeFormat::H24)).unwrap();
        assert_eq!(
            boxed,
            DateBox {
                month: "DEC".into(),
                day: "19".into()
            }
        );
    }

    #[test]
    fn floating_times_show_as_written() {
        set_locale(Locale::En);
        let tokyo = style("Asia/Tokyo", TimeFormat::H24);
        assert_eq!(
            when("floating-publish.ics", &tokyo),
            "Sat, 2 Jan 2027, 09:00 \u{2192} 10:00"
        );
        let unknown = ical::When::Local {
            wall: jiff::civil::date(2027, 1, 2).at(9, 0, 0, 0),
            tzid: Some("Atlantis Standard Time".into()),
            at: None,
        };
        assert_eq!(
            when_text(Some(&unknown), None, &tokyo).as_deref(),
            Some("Sat, 2 Jan 2027, 09:00 (Atlantis Standard Time)")
        );
    }

    #[test]
    fn date_box_follows_the_users_day() {
        set_locale(Locale::En);
        let inv = invite("duration-utc.ics");
        let tokyo = date_box(inv.start.as_ref(), &style("Asia/Tokyo", TimeFormat::H24)).unwrap();
        assert_eq!(
            tokyo,
            DateBox {
                month: "DEC".into(),
                day: "17".into()
            }
        );
        let lisbon =
            date_box(inv.start.as_ref(), &style("Europe/Lisbon", TimeFormat::H24)).unwrap();
        assert_eq!(lisbon.day, "16");
    }

    #[test]
    fn summarises_recurrence() {
        set_locale(Locale::En);
        let s = style("UTC", TimeFormat::H24);
        let text = |file: &str| repeat_text(invite(file).rrule.as_ref().unwrap(), &s);
        assert_eq!(text("thelemail-request.ics"), "Repeats monthly, 3 times");
        assert_eq!(
            text("apple-allday.ics"),
            "Repeats weekly on Sat, Sun, 4 times"
        );
        assert_eq!(
            text("outlook-recurring.ics"),
            "Repeats every 2 weeks on Tue, Thu, until 31 Mar 2027"
        );
        assert_eq!(
            text("floating-publish.ics"),
            "Repeats every 2 months, until 31 Dec 2027"
        );
        assert_eq!(text("duration-utc.ics"), "Repeats daily, 3 times");
        let once = ical::Rrule {
            freq: Freq::Hourly,
            interval: 1,
            count: Some(1),
            until: None,
            by_day: vec![],
            by_month: vec![],
        };
        assert_eq!(repeat_text(&once, &s), "Repeats, once");
    }
}
