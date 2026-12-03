use super::*;

fn wrap(event: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:u-1\r\nDTSTART:20261216T233000Z\r\n{event}END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

#[test]
fn parses_minimal_invite() {
    let invite = parse(
        wrap("ORGANIZER:mailto:ada@calloway.example\r\n").as_bytes(),
        None,
    )
    .unwrap();
    assert_eq!(invite.uid, "u-1");
    assert_eq!(invite.method, Method::Request);
    assert_eq!(invite.end, invite.start);
    assert!(invite.accepts_rsvp());
}

#[test]
fn ignores_alarm_properties() {
    let invite = parse(
        wrap("SUMMARY:Real\r\nBEGIN:VALARM\r\nSUMMARY:Alarm\r\nDESCRIPTION:Alarm\r\nATTENDEE:mailto:x@calloway.example\r\nEND:VALARM\r\n").as_bytes(),
        None,
    )
    .unwrap();
    assert_eq!(invite.summary.as_deref(), Some("Real"));
    assert!(invite.attendees.is_empty());
    assert_eq!(invite.reply.summary.as_deref(), Some("Real"));
}

#[test]
fn takes_method_from_content_type_when_missing() {
    let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    assert_eq!(
        parse(ics.as_bytes(), Some("cancel")).unwrap().method,
        Method::Cancel
    );
    assert_eq!(parse(ics.as_bytes(), None).unwrap().method, Method::None);
}

#[test]
fn all_day_without_end_lasts_one_day() {
    let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\nDTSTART;VALUE=DATE:20261231\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let invite = parse(ics.as_bytes(), None).unwrap();
    assert_eq!(invite.end, Some(When::Date(jiff::civil::date(2027, 1, 1))));
}

#[test]
fn drops_non_email_parties() {
    let invite = parse(
        wrap("ORGANIZER:urn:uuid:1234\r\nATTENDEE:mailto:\r\nATTENDEE:MAILTO:Ok@Calloway.example\r\n").as_bytes(),
        None,
    )
    .unwrap();
    assert_eq!(invite.organizer, None);
    assert!(!invite.accepts_rsvp());
    assert_eq!(invite.attendees.len(), 1);
    assert_eq!(invite.attendees[0].email, "ok@calloway.example");
}

#[test]
fn refuses_hostile_input() {
    let cases: Vec<(String, IcalError)> = vec![
        ("x".repeat(MAX_ICS_BYTES + 1), IcalError::TooLarge),
        (" BEGIN:VCALENDAR\r\n".into(), IcalError::Malformed),
        ("SUMMARY:outside\r\n".into(), IcalError::Malformed),
        (
            "BEGIN:VEVENT\r\nEND:VEVENT\r\n".into(),
            IcalError::Malformed,
        ),
        (
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\n".into(),
            IcalError::Malformed,
        ),
        (
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\nEND:VCALENDAR\r\nEND:VEVENT\r\n".into(),
            IcalError::Malformed,
        ),
        (
            "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".into(),
            IcalError::NoEvent,
        ),
        (
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:x\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
                .into(),
            IcalError::NoUid,
        ),
        (
            format!(
                "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
                "u".repeat(MAX_UID_BYTES + 1)
            ),
            IcalError::TooLarge,
        ),
        (
            format!(
                "BEGIN:VCALENDAR\r\n{}END:VCALENDAR\r\n",
                "BEGIN:X\r\n".repeat(MAX_DEPTH) + &"END:X\r\n".repeat(MAX_DEPTH)
            ),
            IcalError::TooDeep,
        ),
        (
            format!(
                "BEGIN:VCALENDAR\r\n{}END:VCALENDAR\r\n",
                "BEGIN:X\r\nEND:X\r\n".repeat(MAX_COMPONENTS)
            ),
            IcalError::TooManyComponents,
        ),
        (
            format!("BEGIN:VCALENDAR\r\n{}", "X:1\r\n".repeat(MAX_LINES)),
            IcalError::TooManyLines,
        ),
        (
            wrap(&"ATTENDEE:mailto:a@calloway.example\r\n".repeat(MAX_ATTENDEES + 1)),
            IcalError::TooManyAttendees,
        ),
        (wrap("DTEND:2026\r\n"), IcalError::Malformed),
        (wrap("RRULE:FREQ=SOMETIMES\r\n"), IcalError::Malformed),
        (wrap("DURATION:P1X\r\n"), IcalError::Malformed),
        (
            wrap("ORGANIZER;CN=\"Ada \\\"Ace\\\"\":mailto:a@calloway.example\r\n"),
            IcalError::Malformed,
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(
            parse(input.as_bytes(), None).err(),
            Some(expected),
            "{}",
            &input[..input.len().min(80)]
        );
    }
}

#[test]
fn survives_a_ten_megabyte_line_by_refusing_it() {
    let line = format!(
        "BEGIN:VCALENDAR\r\nX-PAD:{}\r\n",
        "a".repeat(10 * 1024 * 1024)
    );
    assert_eq!(
        parse(line.as_bytes(), None).err(),
        Some(IcalError::TooLarge)
    );
}

#[test]
fn tolerates_bom_and_invalid_utf8() {
    let mut bytes = b"\xef\xbb\xbf".to_vec();
    bytes.extend(
        wrap("SUMMARY:caf?\r\n")
            .bytes()
            .map(|b| if b == b'?' { 0xe9 } else { b }),
    );
    let invite = parse(&bytes, None).unwrap();
    assert_eq!(invite.summary.as_deref(), Some("caf\u{fffd}"));
}
