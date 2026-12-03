use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Deserialize;
use thelemail_mime::ical::{self, Invite, Partstat, ReplyAnswer, When};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/ical");

#[derive(Deserialize)]
struct Fixture {
    now: String,
    me: Me,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Me {
    email: String,
    name: String,
}

#[derive(Deserialize)]
struct Case {
    file: String,
    invitation: Option<Invitation>,
    replies: Replies,
}

#[derive(Deserialize)]
struct Replies {
    accepted: Reply,
    tentative: Reply,
    declined: Reply,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
    ics: String,
    subject_prefix: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebWhen {
    date: Option<String>,
    date_time: Option<String>,
    time_zone: Option<String>,
}

#[derive(Deserialize)]
struct Recur {
    freq: String,
    interval: u32,
    count: Option<u32>,
    until: Option<String>,
    byday: Vec<String>,
}

#[derive(Deserialize)]
struct WebPerson {
    email: String,
    name: Option<String>,
}

#[derive(Deserialize)]
struct WebAttendee {
    email: String,
    name: Option<String>,
    partstat: String,
    role: String,
}

#[derive(Deserialize)]
struct Invitation {
    uid: String,
    method: String,
    sequence: i64,
    summary: String,
    location: Option<String>,
    start: Option<WebWhen>,
    end: Option<WebWhen>,
    rrule: Option<Recur>,
    organizer: Option<WebPerson>,
    attendees: Vec<WebAttendee>,
    cancelled: bool,
}

fn fixture() -> Fixture {
    let raw = std::fs::read_to_string(format!("{DIR}/cases.json")).expect("cases.json");
    serde_json::from_str(&raw).expect("parse cases.json")
}

fn check_when(file: &str, ours: Option<&When>, web: Option<&WebWhen>) {
    let (Some(ours), Some(web)) = (ours, web) else {
        assert_eq!(ours.is_none(), web.is_none(), "{file}: presence");
        return;
    };
    match ours {
        When::Date(day) => assert_eq!(Some(day.to_string()), web.date, "{file}"),
        When::Utc(at) => {
            let wall = TimeZone::UTC.to_datetime(*at).to_string();
            assert_eq!(Some(wall), web.date_time, "{file}");
            assert_eq!(web.time_zone.as_deref(), Some("UTC"), "{file}");
        }
        When::Local { wall, tzid, .. } => {
            assert_eq!(Some(wall.to_string()), web.date_time, "{file}");
            if let Some(zone) = &web.time_zone {
                assert_eq!(tzid.as_ref(), Some(zone), "{file}");
            }
        }
    }
}

fn partstat(p: Partstat) -> &'static str {
    match p {
        Partstat::NeedsAction => "needs-action",
        Partstat::Accepted => "accepted",
        Partstat::Tentative => "tentative",
        Partstat::Declined => "declined",
    }
}

fn check_invite(file: &str, ours: &Invite, web: &Invitation) {
    assert_eq!(ours.uid, web.uid, "{file}");
    assert_eq!(ours.method.as_str(), web.method, "{file}");
    assert_eq!(ours.sequence, web.sequence, "{file}");
    assert_eq!(
        ours.summary.clone().unwrap_or_default(),
        web.summary,
        "{file}"
    );
    assert_eq!(
        ours.location.as_deref(),
        web.location.as_deref().filter(|l| !l.is_empty()),
        "{file}"
    );
    assert_eq!(ours.cancelled, web.cancelled, "{file}");
    check_when(file, ours.start.as_ref(), web.start.as_ref());
    check_when(file, ours.end.as_ref(), web.end.as_ref());
    match (&ours.rrule, &web.rrule) {
        (Some(rule), Some(recur)) => {
            assert_eq!(rule.freq.as_str(), recur.freq, "{file}");
            assert_eq!(rule.interval, recur.interval, "{file}");
            assert_eq!(rule.count, recur.count, "{file}");
            assert_eq!(rule.until.map(|d| d.to_string()), recur.until, "{file}");
            let days: Vec<String> = rule.by_day.iter().map(ToString::to_string).collect();
            assert_eq!(days, recur.byday, "{file}");
        }
        (None, None) => {}
        _ => panic!("{file}: rrule presence differs"),
    }
    match (&ours.organizer, &web.organizer) {
        (Some(o), Some(w)) => {
            assert_eq!(o.email, w.email, "{file}");
            assert_eq!(o.name, w.name, "{file}");
        }
        (None, None) => {}
        _ => panic!("{file}: organizer presence differs"),
    }
    assert_eq!(ours.attendees.len(), web.attendees.len(), "{file}");
    for (a, w) in ours.attendees.iter().zip(&web.attendees) {
        assert_eq!(a.email, w.email, "{file}");
        assert_eq!(a.name, w.name, "{file}");
        assert_eq!(partstat(a.partstat), w.partstat, "{file}");
        assert_eq!(if a.optional { "opt" } else { "req" }, w.role, "{file}");
    }
}

#[test]
fn matches_web_invitations_and_replies() {
    let fixture = fixture();
    let now: Timestamp = fixture.now.parse().expect("now");
    assert!(fixture.cases.len() >= 10);
    for case in &fixture.cases {
        let bytes = std::fs::read(format!("{DIR}/{}", case.file)).expect("ics");
        let invite = ical::parse(&bytes, None).unwrap_or_else(|e| panic!("{}: {e:?}", case.file));
        let web = case.invitation.as_ref().expect("web parsed it");
        check_invite(&case.file, &invite, web);
        for (answer, reply) in [
            (ReplyAnswer::Accepted, &case.replies.accepted),
            (ReplyAnswer::Tentative, &case.replies.tentative),
            (ReplyAnswer::Declined, &case.replies.declined),
        ] {
            let ics = ical::build_reply(
                &invite.reply,
                &fixture.me.email,
                Some(&fixture.me.name),
                answer,
                now,
            );
            assert_eq!(ics, reply.ics, "{} {answer:?}", case.file);
            let subject = ical::reply_subject(&invite.reply, answer);
            assert!(
                subject.starts_with(&format!("{}: ", reply.subject_prefix)),
                "{} {subject}",
                case.file
            );
        }
    }
}

#[test]
fn resolves_vendor_zones_to_instants() {
    let at = |file: &str| {
        let bytes = std::fs::read(format!("{DIR}/{file}")).expect("ics");
        let invite = ical::parse(&bytes, None).expect("parse");
        (
            invite
                .start
                .and_then(|w| w.instant())
                .map(|t| t.to_string()),
            invite.end.and_then(|w| w.instant()).map(|t| t.to_string()),
        )
    };
    assert_eq!(
        at("outlook-request.ics"),
        (
            Some("2026-12-15T13:00:00Z".into()),
            Some("2026-12-15T14:00:00Z".into())
        )
    );
    assert_eq!(
        at("outlook-recurring.ics").0,
        Some("2026-12-08T14:00:00Z".into())
    );
    assert_eq!(
        at("google-request.ics").0,
        Some("2026-12-10T15:00:00Z".into())
    );
    assert_eq!(at("apple-timed.ics").0, Some("2026-12-11T23:30:00Z".into()));
    assert_eq!(
        at("thelemail-request.ics").0,
        Some("2026-12-03T09:00:00Z".into())
    );
    assert_eq!(at("overrides.ics").0, Some("2026-12-08T09:00:00Z".into()));
    assert_eq!(
        at("duration-utc.ics").1,
        Some("2026-12-17T01:15:00Z".into())
    );
    assert_eq!(at("floating-publish.ics"), (None, None));
}

#[test]
fn rsvp_rules_follow_method_and_status() {
    let parse = |file: &str| {
        let bytes = std::fs::read(format!("{DIR}/{file}")).expect("ics");
        ical::parse(&bytes, None).expect("parse")
    };
    assert!(parse("google-request.ics").accepts_rsvp());
    assert!(parse("outlook-request.ics").accepts_rsvp());
    assert!(!parse("google-cancel.ics").accepts_rsvp());
    assert!(parse("google-cancel.ics").is_cancel());
    assert!(!parse("thelemail-reply.ics").accepts_rsvp());
    assert!(!parse("floating-publish.ics").accepts_rsvp());
    let apple = parse("apple-timed.ics");
    assert_eq!(
        apple
            .attendee("Bruno.Alias@thelemail.test")
            .map(|a| a.partstat),
        Some(Partstat::NeedsAction)
    );
}
