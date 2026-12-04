use serde::Deserialize;

use super::*;

#[derive(Deserialize)]
struct Vectors {
    contacts: Vec<WireContact>,
    chips: Vec<ChipCase>,
    mailbox: Vec<MailboxCase>,
    emails: Vec<EmailCase>,
}

#[derive(Deserialize)]
struct WireContact {
    name: String,
    email: String,
}

#[derive(Deserialize)]
struct ChipCase {
    input: String,
    chips: Vec<WireChip>,
}

#[derive(Deserialize, Debug, PartialEq)]
struct WireChip {
    name: String,
    email: String,
    valid: bool,
    known: bool,
}

#[derive(Deserialize)]
struct MailboxCase {
    value: String,
    inside: bool,
}

#[derive(Deserialize)]
struct EmailCase {
    value: String,
    valid: bool,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/compose/recipients.json"
    )))
    .expect("recipient vectors")
}

#[test]
fn typed_recipients_become_the_same_chips_as_on_the_web() {
    let v = vectors();
    let contacts: Vec<Contact> = v
        .contacts
        .iter()
        .map(|c| Contact {
            name: c.name.clone(),
            email: c.email.clone(),
        })
        .collect();
    for case in v.chips {
        let got: Vec<WireChip> = chips_from_input(&case.input, &contacts)
            .into_iter()
            .map(|c| WireChip {
                name: c.name,
                email: c.email,
                valid: c.valid,
                known: c.known,
            })
            .collect();
        assert_eq!(got, case.chips, "{:?}", case.input);
    }
}

#[test]
fn mailbox_and_email_checks_match_the_web() {
    let v = vectors();
    for case in v.mailbox {
        assert_eq!(
            thelemail_mime::inside_mailbox(&case.value),
            case.inside,
            "{:?}",
            case.value
        );
    }
    for case in v.emails {
        assert_eq!(is_email(&case.value), case.valid, "{:?}", case.value);
    }
}

fn mail(display: &str, address: &str, recipients: &[&str], at: &str) -> Correspondence {
    Correspondence {
        sender_display: display.into(),
        sender_address: address.into(),
        recipients_json: serde_json::to_string(recipients).expect("json"),
        stored_at: at.into(),
    }
}

#[test]
fn contacts_rank_by_count_then_recency_and_skip_own_addresses() {
    let received = [
        mail("", "ada@thelemail.test", &[], "2026-11-01T10:00:00Z"),
        mail(
            "Ada Calloway",
            "ADA@thelemail.test",
            &[],
            "2026-11-03T10:00:00Z",
        ),
        mail("Bram", "bram@calloway.test", &[], "2026-11-05T10:00:00Z"),
        mail("Me", "orla@thelemail.test", &[], "2026-11-06T10:00:00Z"),
        mail(" ", " ", &[], "2026-11-06T10:00:00Z"),
    ];
    let sent = [mail(
        "",
        "orla@thelemail.test",
        &[
            "cleo@calloway.test",
            "bram@calloway.test",
            "team@thelemail.test",
        ],
        "2026-11-04T10:00:00Z",
    )];
    let own = own_addresses(
        Some("Orla@thelemail.test"),
        &[AccountAddress {
            id: "a1".into(),
            email: "team@thelemail.test".into(),
            name: None,
            shared: true,
            is_primary: false,
            shared_alias_id: Some("s1".into()),
            suspended: false,
            ..Default::default()
        }],
    );
    let ranked = rank(&received, &sent, &own);
    assert_eq!(
        ranked,
        [
            Contact {
                name: "Bram".into(),
                email: "bram@calloway.test".into()
            },
            Contact {
                name: "Ada Calloway".into(),
                email: "ada@thelemail.test".into()
            },
            Contact {
                name: "cleo@calloway.test".into(),
                email: "cleo@calloway.test".into()
            },
        ]
    );
}

#[test]
fn suggestions_match_name_or_email_skip_taken_and_stop_at_five() {
    let contacts: Vec<Contact> = (0..8)
        .map(|i| Contact {
            name: format!("Calloway {i}"),
            email: format!("c{i}@calloway.test"),
        })
        .collect();
    assert!(suggest(&contacts, "  ", &[]).is_empty());
    let taken = [RecipientChip::from_party(None, "C0@calloway.test")];
    let hits = suggest(&contacts, " CALLOWAY ", &taken);
    let emails: Vec<_> = hits.iter().map(|c| c.email.as_str()).collect();
    assert_eq!(
        emails,
        [
            "c1@calloway.test",
            "c2@calloway.test",
            "c3@calloway.test",
            "c4@calloway.test",
            "c5@calloway.test"
        ]
    );
    let by_email = suggest(&contacts, "c7@", &[]);
    assert_eq!(by_email.len(), 1);
}

#[test]
fn adding_chips_skips_addresses_already_in_the_field() {
    let mut chips = vec![RecipientChip::from_party(None, "ada@thelemail.test")];
    let changed = add_chips(
        &mut chips,
        chips_from_input(
            "ADA@thelemail.test, bram@calloway.test, bram@calloway.test",
            &[],
        ),
    );
    assert!(changed);
    let emails: Vec<_> = chips.iter().map(|c| c.email.as_str()).collect();
    assert_eq!(emails, ["ada@thelemail.test", "bram@calloway.test"]);
    assert!(!add_chips(&mut chips, Vec::new()));
}
