use super::*;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/ical");

fn fixture(file: &str) -> Vec<u8> {
    std::fs::read(format!("{DIR}/{file}")).expect("fixture")
}

fn invite(file: &str) -> Invite {
    ical::parse(&fixture(file), None).expect("parse")
}

fn address(email: &str, primary: bool, alias: Option<&str>) -> AccountAddress {
    AccountAddress {
        id: format!("id-{email}"),
        email: email.to_owned(),
        name: alias.map(|_| "Abbey desk".to_owned()),
        shared: alias.is_some(),
        is_primary: primary,
        shared_alias_id: alias.map(str::to_owned),
        suspended: false,
        ..Default::default()
    }
}

fn addresses() -> Vec<AccountAddress> {
    vec![
        address("bruno@thelemail.test", true, None),
        address("bruno.alias@thelemail.test", false, None),
        address("desk@thelemail.test", false, Some("alias-1")),
    ]
}

#[test]
fn dedupes_the_inline_and_attached_copy() {
    let data = fixture("google-request.ics");
    let sources = vec![
        CalendarSource {
            data: data.clone(),
            method: Some("REQUEST".into()),
        },
        CalendarSource { data, method: None },
        CalendarSource {
            data: b"BEGIN:VCALENDAR\r\n".to_vec(),
            method: None,
        },
        CalendarSource {
            data: fixture("google-cancel.ics"),
            method: Some("CANCEL".into()),
        },
    ];
    let invites = parse_invites(&sources);
    assert_eq!(invites.len(), 2);
    assert_eq!(invites[0].method, ical::Method::Request);
    assert_eq!(invites[1].method, ical::Method::Cancel);
}

#[test]
fn replies_as_the_invited_address() {
    let apple = invite("apple-timed.ics");
    let id = reply_identity(
        &apple,
        "bruno@thelemail.test",
        Some("Bruno Calloway"),
        &addresses(),
    )
    .unwrap();
    assert_eq!(id.email, "bruno.alias@thelemail.test");
    let google = invite("google-request.ics");
    let id = reply_identity(
        &google,
        "bruno@thelemail.test",
        Some("Bruno Calloway"),
        &addresses(),
    )
    .unwrap();
    assert_eq!(id.email, "bruno@thelemail.test");
}

#[test]
fn falls_back_to_the_primary_address() {
    let outlook = invite("duration-utc.ics");
    let id = reply_identity(&outlook, "bruno@thelemail.test", None, &[]).unwrap();
    assert_eq!(id.email, "bruno@thelemail.test");
    let mut stranger = invite("google-request.ics");
    stranger
        .attendees
        .retain(|a| a.email != "bruno@thelemail.test");
    let id = reply_identity(
        &stranger,
        "bruno@thelemail.test",
        Some("Bruno"),
        &addresses(),
    )
    .unwrap();
    assert_eq!(id.email, "bruno@thelemail.test");
}

#[test]
fn skips_a_suspended_invited_address() {
    let mut list = addresses();
    list[1].suspended = true;
    let apple = invite("apple-timed.ics");
    let id = reply_identity(&apple, "bruno@thelemail.test", None, &list).unwrap();
    assert_eq!(id.email, "bruno@thelemail.test");
}

#[test]
fn replies_from_a_shared_alias_with_its_id() {
    let mut google = invite("google-request.ics");
    google.attendees[1].email = "desk@thelemail.test".into();
    let id = reply_identity(&google, "bruno@thelemail.test", Some("Bruno"), &addresses()).unwrap();
    let input = rsvp_input(&google, &id, ReplyAnswer::Accepted, Timestamp::UNIX_EPOCH).unwrap();
    assert_eq!(input.from_email.as_deref(), Some("desk@thelemail.test"));
    assert_eq!(input.from_alias_id.as_deref(), Some("alias-1"));
}

#[test]
fn builds_the_reply_mail() {
    let google = invite("google-request.ics");
    let id = reply_identity(
        &google,
        "bruno@thelemail.test",
        Some("Bruno Calloway"),
        &addresses(),
    )
    .unwrap();
    let input = rsvp_input(&google, &id, ReplyAnswer::Tentative, Timestamp::UNIX_EPOCH).unwrap();
    assert_eq!(
        input.to,
        vec![Party::new("Ada Calloway", "ada.calloway@calloway.example")]
    );
    assert_eq!(input.subject, "Tentative: Design sync");
    assert_eq!(
        input.body,
        "I may attend \"Design sync\" \u{2014} I'll confirm closer to the time."
    );
    assert_eq!(input.from_email.as_deref(), Some("bruno@thelemail.test"));
    assert_eq!(input.from_alias_id, None);
    assert!(input.in_reply_to_message_id.is_none());
    let calendar = input.calendar.unwrap();
    assert_eq!(calendar.method, "REPLY");
    assert!(
        calendar
            .ics
            .contains("UID:5k2q8v1m3n4b6c7x9z0a1s2d3f@google.com\r\n")
    );
    assert!(calendar.ics.replace("\r\n ", "").contains(
        "ATTENDEE;CN=Bruno Calloway;PARTSTAT=TENTATIVE;RSVP=FALSE:mailto:bruno@thelemail.test\r\n"
    ));
    assert!(calendar.ics.contains("DTSTAMP:19700101T000000Z\r\n"));
}

#[test]
fn needs_an_organizer_to_reply() {
    let floating = invite("floating-publish.ics");
    let id = reply_identity(&floating, "bruno@thelemail.test", None, &[]).unwrap();
    assert!(rsvp_input(&floating, &id, ReplyAnswer::Accepted, Timestamp::UNIX_EPOCH).is_none());
}

#[test]
fn current_answer_prefers_the_saved_choice_for_this_event() {
    let google = invite("google-request.ics");
    let own = own_addresses(Some("bruno@thelemail.test"), &[]);
    let mine = my_attendee(&google, &own);
    assert_eq!(current_answer(&google, None, None, mine), None);
    assert_eq!(
        current_answer(&google, Some("declined"), Some(&google.uid), mine),
        Some(ReplyAnswer::Declined)
    );
    assert_eq!(
        current_answer(&google, Some("declined"), None, mine),
        Some(ReplyAnswer::Declined)
    );
    assert_eq!(
        current_answer(&google, Some("declined"), Some("another-event"), mine),
        None
    );
    let celine = own_addresses(Some("celine@calloway.example"), &[]);
    assert_eq!(
        current_answer(&google, None, None, my_attendee(&google, &celine)),
        Some(ReplyAnswer::Tentative)
    );
}
