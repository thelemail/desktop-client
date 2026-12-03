mod lex;
mod reply;
mod rrule;
mod time;

pub use reply::{ReplyAnswer, build_reply, reply_body, reply_subject};
pub use rrule::{ByDay, Freq, Rrule, weekday_code};
pub use time::{RawTime, When};

use lex::Property;
use time::Zones;

pub const MAX_ICS_BYTES: usize = 1024 * 1024;
pub const MAX_LINES: usize = 20_000;
pub const MAX_COMPONENTS: usize = 512;
pub const MAX_DEPTH: usize = 4;
pub const MAX_ATTENDEES: usize = 1000;
pub const MAX_RRULE_BYTES: usize = 1024;
pub const MAX_UID_BYTES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IcalError {
    TooLarge,
    TooManyLines,
    TooManyComponents,
    TooDeep,
    TooManyAttendees,
    Malformed,
    NoEvent,
    NoUid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    None,
    Request,
    Reply,
    Cancel,
    Publish,
    Counter,
    Other(String),
}

impl Method {
    fn parse(value: &str) -> Self {
        match value.trim().to_ascii_uppercase().as_str() {
            "" => Self::None,
            "REQUEST" => Self::Request,
            "REPLY" => Self::Reply,
            "CANCEL" => Self::Cancel,
            "PUBLISH" => Self::Publish,
            "COUNTER" => Self::Counter,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::None => "",
            Self::Request => "REQUEST",
            Self::Reply => "REPLY",
            Self::Cancel => "CANCEL",
            Self::Publish => "PUBLISH",
            Self::Counter => "COUNTER",
            Self::Other(other) => other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Partstat {
    NeedsAction,
    Accepted,
    Tentative,
    Declined,
}

impl Partstat {
    fn parse(value: Option<&str>) -> Self {
        match value.map(str::to_ascii_uppercase).as_deref() {
            Some("ACCEPTED") => Self::Accepted,
            Some("TENTATIVE") => Self::Tentative,
            Some("DECLINED") => Self::Declined,
            _ => Self::NeedsAction,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub email: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attendee {
    pub email: String,
    pub name: Option<String>,
    pub partstat: Partstat,
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplySource {
    pub uid: String,
    pub sequence: i64,
    pub summary: Option<String>,
    pub start: Option<RawTime>,
    pub end: Option<RawTime>,
    pub organizer: Option<String>,
    pub organizer_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    pub method: Method,
    pub uid: String,
    pub sequence: i64,
    pub summary: Option<String>,
    pub location: Option<String>,
    pub start: Option<When>,
    pub end: Option<When>,
    pub rrule: Option<Rrule>,
    pub organizer: Option<Person>,
    pub attendees: Vec<Attendee>,
    pub cancelled: bool,
    pub reply: ReplySource,
}

impl Invite {
    pub fn is_cancel(&self) -> bool {
        self.method == Method::Cancel || self.cancelled
    }

    pub fn accepts_rsvp(&self) -> bool {
        self.method == Method::Request && !self.cancelled && self.organizer.is_some()
    }

    pub fn attendee(&self, email: &str) -> Option<&Attendee> {
        self.attendees
            .iter()
            .find(|a| a.email.eq_ignore_ascii_case(email))
    }
}

#[derive(Default)]
struct Event {
    props: Vec<Property>,
}

#[derive(Default)]
struct Collected {
    method: Option<String>,
    events: Vec<Event>,
    zones: Zones,
}

fn mailbox(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let address = match trimmed.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("mailto:") => &trimmed[7..],
        _ => trimmed,
    };
    let address = address.trim().to_lowercase();
    crate::is_email(&address).then_some(address)
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn collect(text: &str) -> Result<Collected, IcalError> {
    let mut out = Collected::default();
    let mut stack: Vec<String> = Vec::new();
    let mut components = 0usize;
    let mut zone: Option<(String, Vec<time::Observance>)> = None;
    let mut observance: Vec<Property> = Vec::new();
    for line in lex::unfold(text)? {
        let prop = lex::parse_line(&line)?;
        match prop.name.as_str() {
            "BEGIN" => {
                let name = prop.value.trim().to_ascii_uppercase();
                if name.is_empty() || (stack.is_empty() && name != "VCALENDAR") {
                    return Err(IcalError::Malformed);
                }
                components += 1;
                if components > MAX_COMPONENTS {
                    return Err(IcalError::TooManyComponents);
                }
                if stack.len() >= MAX_DEPTH {
                    return Err(IcalError::TooDeep);
                }
                stack.push(name);
                match path(&stack).as_slice() {
                    ["VCALENDAR", "VEVENT"] => out.events.push(Event::default()),
                    ["VCALENDAR", "VTIMEZONE"] => zone = Some((String::new(), Vec::new())),
                    ["VCALENDAR", "VTIMEZONE", "STANDARD" | "DAYLIGHT"] => observance.clear(),
                    _ => {}
                }
            }
            "END" => {
                let name = prop.value.trim().to_ascii_uppercase();
                match path(&stack).as_slice() {
                    ["VCALENDAR", "VTIMEZONE", "STANDARD" | "DAYLIGHT"] => {
                        if let (Some((_, obs)), Some(ob)) =
                            (zone.as_mut(), time::observance(&observance)?)
                        {
                            obs.push(ob);
                        }
                    }
                    ["VCALENDAR", "VTIMEZONE"] => {
                        if let Some((tzid, obs)) = zone.take()
                            && !tzid.is_empty()
                        {
                            out.zones.add(tzid, obs);
                        }
                    }
                    _ => {}
                }
                if stack.pop().as_deref() != Some(name.as_str()) {
                    return Err(IcalError::Malformed);
                }
            }
            _ => match path(&stack).as_slice() {
                [] => return Err(IcalError::Malformed),
                ["VCALENDAR"] => {
                    if prop.name == "METHOD" {
                        out.method = Some(prop.value);
                    }
                }
                ["VCALENDAR", "VEVENT"] => {
                    if let Some(event) = out.events.last_mut() {
                        event.props.push(prop);
                    }
                }
                ["VCALENDAR", "VTIMEZONE"] => {
                    if prop.name == "TZID"
                        && let Some((tzid, _)) = zone.as_mut()
                    {
                        *tzid = prop.value;
                    }
                }
                ["VCALENDAR", "VTIMEZONE", "STANDARD" | "DAYLIGHT"] => observance.push(prop),
                _ => {}
            },
        }
    }
    if !stack.is_empty() {
        return Err(IcalError::Malformed);
    }
    Ok(out)
}

fn path(stack: &[String]) -> Vec<&str> {
    stack.iter().map(String::as_str).collect()
}

fn first<'a>(props: &'a [Property], name: &str) -> Option<&'a Property> {
    props.iter().find(|p| p.name == name)
}

fn last<'a>(props: &'a [Property], name: &str) -> Option<&'a Property> {
    props.iter().rev().find(|p| p.name == name)
}

fn text_prop(props: &[Property], name: &str) -> Option<String> {
    first(props, name).and_then(|p| non_empty(lex::unescape_text(&p.value)))
}

fn raw_address(value: &str) -> Option<String> {
    let address = match value.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("mailto:") && value.len() > 7 => &value[7..],
        _ => value,
    };
    non_empty(address.to_owned())
}

pub fn parse(ics: &[u8], method_hint: Option<&str>) -> Result<Invite, IcalError> {
    if ics.len() > MAX_ICS_BYTES {
        return Err(IcalError::TooLarge);
    }
    let decoded = String::from_utf8_lossy(ics);
    let text = decoded.strip_prefix('\u{feff}').unwrap_or(&decoded);
    let collected = collect(text)?;
    let master = collected
        .events
        .iter()
        .find(|e| first(&e.props, "RECURRENCE-ID").is_none())
        .or_else(|| collected.events.first())
        .ok_or(IcalError::NoEvent)?;
    let props = master.props.as_slice();
    let uid = first(props, "UID")
        .map(|p| lex::unescape_text(&p.value))
        .filter(|uid| !uid.is_empty())
        .ok_or(IcalError::NoUid)?;
    if uid.len() > MAX_UID_BYTES {
        return Err(IcalError::TooLarge);
    }
    let method = match collected.method.as_deref().map(Method::parse) {
        Some(Method::None) | None => Method::parse(method_hint.unwrap_or_default()),
        Some(method) => method,
    };
    let zones = &collected.zones;
    let start = first(props, "DTSTART")
        .map(|p| time::when(p, zones))
        .transpose()?;
    let dtend = first(props, "DTEND")
        .map(|p| time::when(p, zones))
        .transpose()?;
    let end = match (&start, dtend, first(props, "DURATION")) {
        (None, _, _) => None,
        (Some(_), Some((end, _)), _) => Some(end),
        (Some((s, _)), None, Some(d)) => {
            Some(time::add(s, time::duration(&d.value)?, zones).ok_or(IcalError::Malformed)?)
        }
        (Some((When::Date(day), _)), None, None) => Some(When::Date(
            day.tomorrow().map_err(|_| IcalError::Malformed)?,
        )),
        (Some((s, _)), None, None) => Some(s.clone()),
    };
    let rrule = first(props, "RRULE")
        .map(|p| rrule::parse(&p.value))
        .transpose()?;
    let organizer_prop = first(props, "ORGANIZER");
    let organizer = organizer_prop.and_then(|p| {
        Some(Person {
            email: mailbox(&p.value)?,
            name: p.param("CN").map(str::to_owned).and_then(non_empty),
        })
    });
    let attendee_props: Vec<&Property> = props.iter().filter(|p| p.name == "ATTENDEE").collect();
    if attendee_props.len() > MAX_ATTENDEES {
        return Err(IcalError::TooManyAttendees);
    }
    let attendees = attendee_props
        .into_iter()
        .filter_map(|p| {
            Some(Attendee {
                email: mailbox(&p.value)?,
                name: p.param("CN").map(str::to_owned).and_then(non_empty),
                partstat: Partstat::parse(p.param("PARTSTAT")),
                optional: p
                    .param("ROLE")
                    .is_some_and(|r| r.eq_ignore_ascii_case("OPT-PARTICIPANT")),
            })
        })
        .collect();
    let cancelled =
        first(props, "STATUS").is_some_and(|p| p.value.eq_ignore_ascii_case("CANCELLED"));
    let reply = ReplySource {
        uid: last(props, "UID")
            .map(|p| p.value.clone())
            .unwrap_or_default(),
        sequence: last(props, "SEQUENCE")
            .and_then(|p| p.value.trim().parse().ok())
            .unwrap_or(0),
        summary: last(props, "SUMMARY").and_then(|p| non_empty(lex::unescape_text(&p.value))),
        start: last(props, "DTSTART").map(|p| RawTime {
            value: p.value.clone(),
            tzid: p.param("TZID").map(str::to_owned),
        }),
        end: last(props, "DTEND").map(|p| RawTime {
            value: p.value.clone(),
            tzid: p.param("TZID").map(str::to_owned),
        }),
        organizer: organizer_prop.and_then(|p| raw_address(&p.value)),
        organizer_name: organizer_prop
            .and_then(|p| p.param("CN"))
            .map(lex::unescape_text)
            .and_then(non_empty),
    };
    Ok(Invite {
        method,
        sequence: first(props, "SEQUENCE")
            .and_then(|p| p.value.trim().parse().ok())
            .unwrap_or(0),
        summary: text_prop(props, "SUMMARY"),
        location: text_prop(props, "LOCATION"),
        uid,
        start: start.map(|(w, _)| w),
        end,
        rrule,
        organizer,
        attendees,
        cancelled,
        reply,
    })
}

#[cfg(test)]
mod tests;
