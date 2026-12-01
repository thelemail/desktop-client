use std::collections::BTreeMap;

use super::query::{MailFolder, SystemFolder};
use super::row::MailRow;
use super::thread::ThreadEntry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipLabel {
    pub id: String,
    pub partial: bool,
}

pub fn conversation_labels(opened: &MailRow, thread: Option<&[ThreadEntry]>) -> Vec<ChipLabel> {
    let members: Vec<&MailRow> = thread
        .unwrap_or_default()
        .iter()
        .map(|e| &e.row)
        .filter(|r| {
            !matches!(
                r.folder,
                MailFolder::System(SystemFolder::Trash | SystemFolder::Spam)
            )
        })
        .collect();
    let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
    let total = if !members.is_empty() {
        for row in &members {
            for id in &row.labels {
                *counts.entry(id).or_default() += 1;
            }
        }
        members.len() as u64
    } else if let (Some(tallies), Some(n)) = (&opened.label_counts, opened.thread_count) {
        for (id, c) in tallies {
            counts.insert(id, *c);
        }
        n
    } else {
        for id in &opened.labels {
            counts.insert(id, 1);
        }
        1
    };
    counts
        .into_iter()
        .map(|(id, n)| ChipLabel {
            id: id.to_owned(),
            partial: n < total,
        })
        .collect()
}

fn same_home(route: &MailFolder, view: &MailFolder) -> bool {
    route == view
        || (*view == MailFolder::INBOX && *route == MailFolder::System(SystemFolder::Sent))
}

pub fn location_for(route: &MailFolder, view: &MailFolder, searching: bool) -> Option<MailFolder> {
    if !searching && same_home(route, view) {
        None
    } else {
        Some(route.clone())
    }
}

pub fn mark_read_targets(opened: &str, thread: &[ThreadEntry]) -> Vec<String> {
    thread
        .iter()
        .filter(|e| e.row.id != opened && !e.me && e.row.unread)
        .map(|e| e.row.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mailbox::row::{Direction, Sealed};

    fn row(id: &str, folder: MailFolder, labels: &[&str], unread: bool) -> MailRow {
        MailRow {
            id: id.to_owned(),
            direction: Direction::Received,
            folder,
            folder_id: None,
            returns_to_archive: false,
            from: String::new(),
            from_addr: String::new(),
            sender_mismatch: false,
            bimi_domain: None,
            unsubscribe: None,
            calendar_method: None,
            to: String::new(),
            recipients: Vec::new(),
            reply_to: None,
            epoch: 0,
            subject: String::new(),
            snippet: String::new(),
            labels: labels.iter().map(|s| (*s).to_owned()).collect(),
            label_counts: None,
            unread,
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
            delivered_to: None,
            external_message_id: None,
            in_reply_to: None,
            cached: false,
        }
    }

    fn chips(labels: Vec<ChipLabel>) -> Vec<(String, bool)> {
        labels.into_iter().map(|c| (c.id, c.partial)).collect()
    }

    #[test]
    fn conversation_labels_skip_trash_and_spam_and_mark_partial() {
        let opened = row("b", MailFolder::INBOX, &["paid"], false);
        let thread = [
            entry(
                row("a", MailFolder::INBOX, &["paid", "client"], false),
                false,
            ),
            entry(opened.clone(), false),
            entry(
                row(
                    "c",
                    MailFolder::System(SystemFolder::Trash),
                    &["junk"],
                    false,
                ),
                false,
            ),
        ];
        assert_eq!(
            chips(conversation_labels(&opened, Some(&thread))),
            [("client".to_owned(), true), ("paid".to_owned(), false)]
        );
    }

    #[test]
    fn without_a_thread_the_row_tallies_are_used() {
        let mut opened = row("a", MailFolder::INBOX, &["paid"], false);
        assert_eq!(
            chips(conversation_labels(&opened, None)),
            [("paid".to_owned(), false)]
        );
        opened.label_counts = Some([("paid".to_owned(), 1), ("x".to_owned(), 3)].into());
        opened.thread_count = Some(3);
        assert_eq!(
            chips(conversation_labels(&opened, None)),
            [("paid".to_owned(), true), ("x".to_owned(), false)]
        );
    }

    #[test]
    fn sent_mail_is_at_home_in_the_inbox_unless_searching() {
        let sent = MailFolder::System(SystemFolder::Sent);
        let archive = MailFolder::System(SystemFolder::Archive);
        assert_eq!(location_for(&sent, &MailFolder::INBOX, false), None);
        assert_eq!(
            location_for(&MailFolder::INBOX, &MailFolder::INBOX, false),
            None
        );
        assert_eq!(
            location_for(&MailFolder::INBOX, &MailFolder::INBOX, true),
            Some(MailFolder::INBOX)
        );
        assert_eq!(
            location_for(&archive, &MailFolder::INBOX, false),
            Some(archive.clone())
        );
        assert_eq!(
            location_for(&MailFolder::INBOX, &sent, false),
            Some(MailFolder::INBOX)
        );
    }

    #[test]
    fn mark_read_targets_the_other_unread_mail_not_from_me() {
        let thread = [
            entry(row("a", MailFolder::INBOX, &[], true), false),
            entry(row("b", MailFolder::INBOX, &[], true), true),
            entry(row("c", MailFolder::INBOX, &[], false), false),
            entry(row("d", MailFolder::INBOX, &[], true), false),
        ];
        assert_eq!(mark_read_targets("d", &thread), ["a"]);
    }
}
