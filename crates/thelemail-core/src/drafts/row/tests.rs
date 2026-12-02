use super::*;
use crate::drafts::doc::{DRAFT_DOC_VERSION, DraftFrom, DraftRecipient};

fn recipient(name: Option<&str>, address: &str) -> DraftRecipient {
    DraftRecipient {
        name: name.map(str::to_owned),
        address: address.to_owned(),
    }
}

fn doc() -> DraftDoc {
    DraftDoc {
        v: DRAFT_DOC_VERSION,
        from: DraftFrom {
            email: "orla@thelemail.test".into(),
            name: "Orla".into(),
        },
        to: vec![
            recipient(Some("Ada"), "ada@thelemail.test"),
            recipient(None, "bo@thelemail.test"),
        ],
        cc: vec![recipient(Some(" "), "cy@thelemail.test")],
        bcc: vec![recipient(Some("Di"), "di@thelemail.test")],
        subject: "  Lunch  ".into(),
        body_html: String::new(),
        body_text: "é".repeat(300),
        in_reply_to_message_id: None,
        in_reply_to_header: None,
        references: None,
        reply: None,
        attachments: Vec::new(),
    }
}

#[test]
fn the_recipient_summary_names_two_then_counts_the_rest() {
    assert_eq!(recipient_summary([]), "");
    assert_eq!(recipient_summary([" ", ""]), "");
    assert_eq!(recipient_summary(["Ada"]), "Ada");
    assert_eq!(recipient_summary(["Ada", " Bo "]), "Ada, Bo");
    assert_eq!(
        recipient_summary(["Ada", "", "Bo", "Cy", "Di"]),
        "Ada, Bo +2"
    );
}

#[test]
fn a_row_from_a_document_lists_every_recipient_and_trims_its_subject() {
    let row = draft_row_from_doc("d1", &doc(), 1_700_000_000_000, true);
    assert_eq!(row.to, "Ada, bo@thelemail.test +2");
    assert_eq!(row.subject, "Lunch");
    assert_eq!(row.snippet.chars().count(), 280);
    assert_eq!(row.epoch_ms, 1_700_000_000_000);
    assert_eq!(row.updated_at, "2023-11-14T22:13:20.000Z");
    assert!(row.local);
    assert!(!row.unreadable);
}

#[test]
fn the_filter_matches_any_field_without_case() {
    assert!(matches("", &["anything"]));
    assert!(matches("  ", &[]));
    assert!(matches("LUN", &["x", "Lunch"]));
    assert!(!matches("tea", &["Lunch", "Ada"]));
}
