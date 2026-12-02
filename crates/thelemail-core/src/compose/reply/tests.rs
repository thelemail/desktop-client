use thelemail_i18n::DateStyle;

use super::*;
use crate::mailbox::query::MailFolder;
use crate::mailbox::row::{Party as RowParty, Recipient, Sealed};

fn recipient(display: &str, address: &str, kind: RecipientKind) -> Recipient {
    Recipient {
        display: display.into(),
        address: address.into(),
        kind,
    }
}

fn row(id: &str, from: &str, from_addr: &str) -> MailRow {
    MailRow {
        id: id.into(),
        direction: Direction::Received,
        folder: MailFolder::System(SystemFolder::Inbox),
        folder_id: None,
        returns_to_archive: false,
        from: from.into(),
        from_addr: from_addr.into(),
        sender_mismatch: false,
        bimi_domain: None,
        unsubscribe: None,
        calendar_method: None,
        to: "Orla".into(),
        recipients: vec![
            recipient("Orla", "orla@thelemail.test", RecipientKind::To),
            recipient("", "bo@thelemail.test", RecipientKind::Cc),
        ],
        reply_to: Some(vec![RowParty {
            display: "Desk".into(),
            address: "desk@example.test".into(),
            offsite: true,
        }]),
        epoch: 1_700_000_000_000,
        subject: "Lunch".into(),
        snippet: String::new(),
        labels: Vec::new(),
        label_counts: None,
        unread: false,
        starred: false,
        snoozed_until: None,
        thread_count: None,
        thread_root_id: None,
        attachment_count: 0,
        sent_by: None,
        trust_tier: None,
        sealed: Sealed::Open,
    }
}

fn entry(row: MailRow, me: bool) -> ThreadEntry {
    ThreadEntry {
        row,
        me,
        delivered_to: Some("orla@thelemail.test".into()),
        external_message_id: Some("<b@example.test>".into()),
        in_reply_to: None,
        cached: false,
    }
}

#[test]
fn a_single_message_seeds_from_itself() {
    let message = row("m1", "Ada", "ada@example.test");
    let origin = reply_origin(&message, None, "Orla Finch");
    assert_eq!(origin.source_id, "m1");
    assert_eq!(origin.seed_id, "m1");
    assert_eq!(origin.seed.sender.address, "ada@example.test");
    assert_eq!(origin.seed.sender.display, "Ada");
    assert!(!origin.seed.sender_is_me);
    assert_eq!(origin.seed.reply_to.len(), 1);
    assert_eq!(origin.delivered_to, None);
}

#[test]
fn a_conversation_seeds_from_its_last_entry() {
    let message = row("m1", "Ada", "ada@example.test");
    let mut last = row("m2", "Orla", "orla@thelemail.test");
    last.epoch = 1_700_000_100_000;
    let last = entry(last, true);
    let origin = reply_origin(&message, Some(&last), "Orla Finch");
    assert_eq!(origin.source_id, "m1");
    assert_eq!(origin.seed_id, "m2");
    assert_eq!(origin.seed.sender.display, "Orla Finch");
    assert!(origin.seed.sender_is_me);
    assert_eq!(origin.epoch_ms, 1_700_000_100_000);
    assert_eq!(origin.subject, "Lunch");
    assert_eq!(origin.delivered_to.as_deref(), Some("orla@thelemail.test"));
    assert_eq!(
        origin.external_message_id.as_deref(),
        Some("<b@example.test>")
    );
}

#[test]
fn spam_drops_reply_to() {
    let mut message = row("m1", "Ada", "ada@example.test");
    message.folder = MailFolder::System(SystemFolder::Spam);
    let origin = reply_origin(&message, None, "");
    assert!(origin.seed.reply_to.is_empty());
}

#[test]
fn the_quote_names_the_seed_and_its_parties() {
    let message = row("m1", "Ada", "ada@example.test");
    let origin = reply_origin(&message, None, "");
    let src = reply_source(&origin, None, Some("hi".into()));
    assert_eq!(src.to_line, "Orla <orla@thelemail.test>");
    assert_eq!(src.cc_line.as_deref(), Some("bo@thelemail.test"));
    let style = DateStyle::current(Default::default(), Default::default());
    let quote = reply_quote(&origin, None, Some("hi\nthere".into()), &style);
    assert!(quote.text.ends_with("wrote:\n> hi\n> there"));
    assert!(quote.text.contains("Ada <ada@example.test>"));
    assert!(quote.html.contains("hi<br>there"));
}

#[test]
fn the_fallback_takes_the_first_non_blank_text() {
    assert_eq!(reply_fallback_text(&["  ", " body ", "prev"]), "body");
    assert_eq!(reply_fallback_text(&["", ""]), "");
}

#[test]
fn modes_round_trip() {
    for mode in [ReplyMode::Reply, ReplyMode::All] {
        assert_eq!(parse_mode(mode_name(mode)), Some(mode));
    }
    assert_eq!(parse_mode(FORWARD_MODE), None);
}
