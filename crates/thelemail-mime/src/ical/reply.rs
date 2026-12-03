use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::{RawTime, ReplySource};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyAnswer {
    Accepted,
    Tentative,
    Declined,
}

impl ReplyAnswer {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Tentative => "tentative",
            Self::Declined => "declined",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "accepted" => Some(Self::Accepted),
            "tentative" => Some(Self::Tentative),
            "declined" => Some(Self::Declined),
            _ => None,
        }
    }

    fn partstat(self) -> &'static str {
        match self {
            Self::Accepted => "ACCEPTED",
            Self::Tentative => "TENTATIVE",
            Self::Declined => "DECLINED",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Accepted => "Accepted",
            Self::Tentative => "Tentative",
            Self::Declined => "Declined",
        }
    }
}

fn escape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut newline = false;
    for c in value.chars() {
        if c == '\r' || c == '\n' {
            if !newline {
                out.push_str("\\n");
            }
            newline = true;
            continue;
        }
        newline = false;
        match c {
            '\\' => out.push_str("\\\\"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            other => out.push(other),
        }
    }
    out
}

fn escape_param(value: &str) -> String {
    let quote = value.contains(['"', ':', ',', ';']);
    let cleaned = value.replace('"', "");
    if quote {
        format!("\"{cleaned}\"")
    } else {
        cleaned
    }
}

fn date_prop(name: &str, time: &RawTime) -> String {
    let value = &time.value;
    if value.len() == 8 && value.bytes().all(|b| b.is_ascii_digit()) {
        return format!("{name};VALUE=DATE:{value}");
    }
    if value.ends_with('Z') {
        return format!("{name}:{value}");
    }
    match time.tzid.as_deref().filter(|t| !t.is_empty()) {
        Some(tzid) => format!("{name};TZID={tzid}:{value}"),
        None => format!("{name}:{value}"),
    }
}

fn split_utf16(line: &str, units: usize) -> (&str, &str) {
    let mut count = 0;
    for (at, c) in line.char_indices() {
        let width = c.len_utf16();
        if count + width > units {
            return line.split_at(at);
        }
        count += width;
    }
    (line, "")
}

fn fold(line: &str, out: &mut String) {
    let (head, mut rest) = split_utf16(line, 75);
    out.push_str(head);
    out.push_str("\r\n");
    while !rest.is_empty() {
        let (chunk, tail) = split_utf16(rest, 74);
        out.push(' ');
        out.push_str(chunk);
        out.push_str("\r\n");
        rest = tail;
    }
}

fn stamp(now: Timestamp) -> String {
    let at = TimeZone::UTC.to_datetime(now);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        at.year(),
        at.month(),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

pub fn build_reply(
    source: &ReplySource,
    my_email: &str,
    my_name: Option<&str>,
    answer: ReplyAnswer,
    now: Timestamp,
) -> String {
    let uid = if source.uid.is_empty() {
        format!("{}@thelemail", uuid::Uuid::new_v4())
    } else {
        source.uid.clone()
    };
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_owned(),
        "VERSION:2.0".to_owned(),
        "PRODID:-//Thelemail//RSVP 1.0//EN".to_owned(),
        "METHOD:REPLY".to_owned(),
        "BEGIN:VEVENT".to_owned(),
        format!("UID:{}", escape_text(&uid)),
        format!("DTSTAMP:{}", stamp(now)),
        format!("SEQUENCE:{}", source.sequence.saturating_add(1)),
    ];
    if let Some(summary) = &source.summary {
        lines.push(format!("SUMMARY:{}", escape_text(summary)));
    }
    if let Some(start) = &source.start {
        lines.push(date_prop("DTSTART", start));
    }
    if let Some(end) = &source.end {
        lines.push(date_prop("DTEND", end));
    }
    if let Some(organizer) = &source.organizer {
        let params = source
            .organizer_name
            .as_deref()
            .map(|n| format!(";CN={}", escape_param(n)))
            .unwrap_or_default();
        lines.push(format!("ORGANIZER{params}:mailto:{organizer}"));
    }
    let cn = my_name
        .filter(|n| !n.is_empty())
        .map(|n| format!(";CN={}", escape_param(n)))
        .unwrap_or_default();
    lines.push(format!(
        "ATTENDEE{cn};PARTSTAT={};RSVP=FALSE:mailto:{my_email}",
        answer.partstat()
    ));
    lines.push("END:VEVENT".to_owned());
    lines.push("END:VCALENDAR".to_owned());
    let mut out = String::new();
    for line in &lines {
        fold(line, &mut out);
    }
    out
}

pub fn reply_subject(source: &ReplySource, answer: ReplyAnswer) -> String {
    let subject = format!(
        "{}: {}",
        answer.prefix(),
        source.summary.as_deref().unwrap_or("(event)")
    );
    split_utf16(&subject, 200).0.to_owned()
}

pub fn reply_body(source: &ReplySource, answer: ReplyAnswer) -> String {
    let what = source
        .summary
        .as_deref()
        .map_or_else(|| "the event".to_owned(), |s| format!("\"{s}\""));
    match answer {
        ReplyAnswer::Accepted => format!("I will attend {what}."),
        ReplyAnswer::Tentative => {
            format!("I may attend {what} \u{2014} I'll confirm closer to the time.")
        }
        ReplyAnswer::Declined => format!("I am unable to attend {what}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_by_utf16_units_without_splitting_pairs() {
        let mut out = String::new();
        let line = format!("SUMMARY:{}{}", "a".repeat(66), "🍷".repeat(3));
        fold(&line, &mut out);
        let first = out.split("\r\n").next().unwrap();
        assert_eq!(first.encode_utf16().count(), 74);
        assert!(out.ends_with("\r\n"));
        assert_eq!(out.replace("\r\n ", "").trim_end(), line);
    }

    #[test]
    fn escapes_like_web() {
        assert_eq!(escape_text("a\\b,c;d\r\n\ne"), "a\\\\b\\,c\\;d\\ne");
        assert_eq!(escape_param("Ada Calloway"), "Ada Calloway");
        assert_eq!(escape_param("Calloway, \"Ace\""), "\"Calloway, Ace\"");
    }

    #[test]
    fn caps_subject_at_200_units() {
        let source = ReplySource {
            uid: "u".into(),
            sequence: 0,
            summary: Some("x".repeat(300)),
            start: None,
            end: None,
            organizer: None,
            organizer_name: None,
        };
        assert_eq!(reply_subject(&source, ReplyAnswer::Declined).len(), 200);
        assert_eq!(
            reply_body(
                &ReplySource {
                    summary: None,
                    ..source
                },
                ReplyAnswer::Accepted
            ),
            "I will attend the event."
        );
    }
}
