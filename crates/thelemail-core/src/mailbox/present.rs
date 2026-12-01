use std::cmp::Ordering;

use super::query::{MailFolder, SystemFolder};
use super::row::{MailRow, SentBy};

pub const CHIP_LIMIT: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Caps {
    pub archive: bool,
    pub restore: bool,
    pub trash: bool,
    pub delete: bool,
    pub mark_read: bool,
    pub star: bool,
    pub reply: bool,
    pub moves: bool,
    pub labels: bool,
    pub snooze: bool,
    pub unsnooze: bool,
    pub spam: bool,
}

pub fn caps_for(folder: &MailFolder) -> Caps {
    let system = match folder {
        MailFolder::System(f) => Some(*f),
        _ => None,
    };
    match system {
        Some(SystemFolder::Trash) => Caps {
            restore: true,
            delete: true,
            mark_read: true,
            star: true,
            labels: true,
            ..Caps::default()
        },
        Some(SystemFolder::Archive) => Caps {
            restore: true,
            trash: true,
            mark_read: true,
            star: true,
            reply: true,
            moves: true,
            labels: true,
            snooze: true,
            spam: true,
            ..Caps::default()
        },
        Some(SystemFolder::Spam) => Caps {
            restore: true,
            trash: true,
            delete: true,
            mark_read: true,
            labels: true,
            ..Caps::default()
        },
        Some(SystemFolder::Drafts | SystemFolder::Scheduled) => Caps::default(),
        Some(SystemFolder::Snoozed) => Caps {
            trash: true,
            mark_read: true,
            star: true,
            reply: true,
            labels: true,
            unsnooze: true,
            ..Caps::default()
        },
        Some(SystemFolder::Sent) => Caps {
            archive: true,
            trash: true,
            mark_read: true,
            star: true,
            reply: true,
            moves: true,
            labels: true,
            ..Caps::default()
        },
        _ => Caps {
            archive: true,
            trash: true,
            mark_read: true,
            star: true,
            reply: true,
            moves: true,
            labels: true,
            snooze: true,
            spam: true,
            ..Caps::default()
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAction {
    Star,
    Read,
    Restore,
    Archive,
    Spam,
    Trash,
    Delete,
}

pub fn quick_actions(caps: Caps) -> impl Iterator<Item = QuickAction> {
    [
        (caps.star, QuickAction::Star),
        (caps.mark_read, QuickAction::Read),
        (caps.restore, QuickAction::Restore),
        (caps.archive, QuickAction::Archive),
        (caps.spam, QuickAction::Spam),
        (caps.trash, QuickAction::Trash),
        (caps.delete, QuickAction::Delete),
    ]
    .into_iter()
    .filter_map(|(on, action)| on.then_some(action))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkAction {
    Read,
    Restore,
    Archive,
    Move,
    Labels,
    Spam,
    Trash,
    Delete,
}

pub fn bulk_actions(caps: Caps, matching: bool) -> impl Iterator<Item = BulkAction> {
    let page = !matching;
    [
        (caps.mark_read && page, BulkAction::Read),
        (caps.restore && page, BulkAction::Restore),
        (caps.archive, BulkAction::Archive),
        (caps.moves, BulkAction::Move),
        (caps.labels, BulkAction::Labels),
        (caps.spam && page, BulkAction::Spam),
        (caps.trash && page, BulkAction::Trash),
        (caps.delete && page, BulkAction::Delete),
    ]
    .into_iter()
    .filter_map(|(on, action)| on.then_some(action))
}

pub fn shows_location(row: &MailFolder, view: &MailFolder, searching: bool) -> bool {
    if searching {
        return true;
    }
    !(row == view || (view.is(SystemFolder::Inbox) && row.is(SystemFolder::Sent)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelChip {
    pub entry: LabelEntry,
    pub partial: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LabelChips {
    pub shown: Vec<LabelChip>,
    pub hidden: Vec<LabelChip>,
}

pub fn label_chips(
    row: &MailRow,
    view: &MailFolder,
    lookup: &dyn Fn(&str) -> Option<LabelEntry>,
) -> LabelChips {
    let view_label = match view {
        MailFolder::Label(id) => Some(id.as_str()),
        _ => None,
    };
    let total = row.thread_count.unwrap_or(0).max(1);
    let ids: Vec<(&str, bool)> = match &row.label_counts {
        Some(counts) => counts
            .iter()
            .map(|(id, n)| (id.as_str(), *n < total))
            .collect(),
        None => row.labels.iter().map(|id| (id.as_str(), false)).collect(),
    };
    let mut chips: Vec<LabelChip> = ids
        .into_iter()
        .filter(|(id, _)| Some(*id) != view_label)
        .filter_map(|(id, partial)| lookup(id).map(|entry| LabelChip { entry, partial }))
        .collect();
    chips.sort_by(|a, b| compare_paths(&a.entry.path, &b.entry.path));
    let hidden = chips.split_off(chips.len().min(CHIP_LIMIT));
    LabelChips {
        shown: chips,
        hidden,
    }
}

fn compare_paths(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasMember {
    pub full_name: String,
    pub email: String,
}

pub fn sent_by_name(
    sent_by: &SentBy,
    self_account_id: &str,
    member: &dyn Fn(&str, &str) -> Option<AliasMember>,
) -> Option<String> {
    if sent_by.account_id == self_account_id {
        return None;
    }
    let member = member(&sent_by.alias_id, &sent_by.account_id)?;
    let name = member.full_name.trim();
    Some(if name.is_empty() {
        member.email
    } else {
        name.to_owned()
    })
}

pub fn plain_subject(subject: &str) -> String {
    subject
        .chars()
        .filter(|c| !matches!(c, '\u{FE0E}' | '\u{FE0F}' | '\u{20D0}'..='\u{20FF}'))
        .collect()
}

pub fn snooze_returned(rows: &[MailRow], now_ms: i64) -> usize {
    rows.iter()
        .filter(|r| r.returned_from_snooze(now_ms))
        .count()
}

pub fn wake_epoch(row: &MailRow) -> Option<i64> {
    if !row.folder.is(SystemFolder::Snoozed) {
        return None;
    }
    row.snoozed_until
        .as_deref()
        .and_then(super::row::parse_epoch)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::mailbox::row::{Direction, Sealed};

    fn row() -> MailRow {
        MailRow {
            id: "m1".into(),
            direction: Direction::Received,
            folder: MailFolder::INBOX,
            folder_id: None,
            returns_to_archive: false,
            from: "Nora".into(),
            from_addr: "nora@thelemail.test".into(),
            sender_mismatch: false,
            bimi_domain: None,
            unsubscribe: None,
            calendar_method: None,
            to: String::new(),
            recipients: Vec::new(),
            reply_to: None,
            epoch: 0,
            subject: "Hello".into(),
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

    fn sys(f: SystemFolder) -> MailFolder {
        MailFolder::System(f)
    }

    fn actions(folder: MailFolder) -> Vec<QuickAction> {
        quick_actions(caps_for(&folder)).collect()
    }

    fn bulk(folder: MailFolder, matching: bool) -> Vec<BulkAction> {
        bulk_actions(caps_for(&folder), matching).collect()
    }

    #[test]
    fn each_view_offers_the_web_bulk_actions_in_order() {
        use BulkAction::*;
        let inbox = vec![Read, Archive, Move, Labels, Spam, Trash];
        assert_eq!(bulk(sys(SystemFolder::Inbox), false), inbox);
        assert_eq!(bulk(sys(SystemFolder::Starred), false), inbox);
        assert_eq!(bulk(MailFolder::Folder("f".into()), false), inbox);
        assert_eq!(bulk(MailFolder::Label("l".into()), false), inbox);
        assert_eq!(
            bulk(sys(SystemFolder::Archive), false),
            vec![Read, Restore, Move, Labels, Spam, Trash]
        );
        assert_eq!(
            bulk(sys(SystemFolder::Sent), false),
            vec![Read, Archive, Move, Labels, Trash]
        );
        assert_eq!(
            bulk(sys(SystemFolder::Spam), false),
            vec![Read, Restore, Labels, Trash, Delete]
        );
        assert_eq!(
            bulk(sys(SystemFolder::Trash), false),
            vec![Read, Restore, Labels, Delete]
        );
        assert_eq!(
            bulk(sys(SystemFolder::Snoozed), false),
            vec![Read, Labels, Trash]
        );
        assert!(bulk(sys(SystemFolder::Drafts), false).is_empty());
    }

    #[test]
    fn an_all_matching_selection_only_moves_and_labels() {
        use BulkAction::*;
        assert_eq!(
            bulk(sys(SystemFolder::Inbox), true),
            vec![Archive, Move, Labels]
        );
        assert_eq!(bulk(sys(SystemFolder::Archive), true), vec![Move, Labels]);
    }

    #[test]
    fn each_view_offers_the_web_quick_actions_in_order() {
        use QuickAction::*;
        let inbox = vec![Star, Read, Archive, Spam, Trash];
        assert_eq!(actions(sys(SystemFolder::Inbox)), inbox);
        assert_eq!(actions(sys(SystemFolder::Starred)), inbox);
        assert_eq!(actions(MailFolder::Label("l".into())), inbox);
        assert_eq!(actions(MailFolder::Folder("f".into())), inbox);
        assert_eq!(
            actions(sys(SystemFolder::Sent)),
            vec![Star, Read, Archive, Trash]
        );
        assert_eq!(
            actions(sys(SystemFolder::Archive)),
            vec![Star, Read, Restore, Spam, Trash]
        );
        assert_eq!(actions(sys(SystemFolder::Snoozed)), vec![Star, Read, Trash]);
        assert_eq!(
            actions(sys(SystemFolder::Spam)),
            vec![Read, Restore, Trash, Delete]
        );
        assert_eq!(
            actions(sys(SystemFolder::Trash)),
            vec![Star, Read, Restore, Delete]
        );
        assert!(actions(sys(SystemFolder::Drafts)).is_empty());
        assert!(actions(sys(SystemFolder::Scheduled)).is_empty());
    }

    #[test]
    fn the_location_chip_hides_in_its_own_home_unless_searching() {
        let inbox = sys(SystemFolder::Inbox);
        let sent = sys(SystemFolder::Sent);
        let archive = sys(SystemFolder::Archive);
        assert!(!shows_location(&inbox, &inbox, false));
        assert!(!shows_location(&sent, &inbox, false));
        assert!(shows_location(&inbox, &sent, false));
        assert!(shows_location(&archive, &inbox, false));
        assert!(shows_location(&inbox, &inbox, true));
        let label = MailFolder::Label("l1".into());
        assert!(shows_location(&inbox, &label, false));
    }

    fn entry(id: &str, path: &str) -> LabelEntry {
        LabelEntry {
            id: id.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            path: path.into(),
            color: None,
        }
    }

    fn lookup(id: &str) -> Option<LabelEntry> {
        match id {
            "a" => Some(entry("a", "Work")),
            "b" => Some(entry("b", "bills")),
            "c" => Some(entry("c", "Travel/2026")),
            "v" => Some(entry("v", "Current")),
            _ => None,
        }
    }

    #[test]
    fn label_chips_skip_the_view_label_and_unknown_ones_and_sort_by_path() {
        let mut r = row();
        r.labels = vec![
            "c".into(),
            "sealed".into(),
            "a".into(),
            "v".into(),
            "b".into(),
        ];
        let chips = label_chips(&r, &MailFolder::Label("v".into()), &lookup);
        let shown: Vec<&str> = chips.shown.iter().map(|c| c.entry.id.as_str()).collect();
        let hidden: Vec<&str> = chips.hidden.iter().map(|c| c.entry.id.as_str()).collect();
        assert_eq!(shown, ["b", "c"]);
        assert_eq!(hidden, ["a"]);
        assert!(chips.shown.iter().all(|c| !c.partial));
    }

    #[test]
    fn thread_label_counts_mark_chips_on_some_messages_as_partial() {
        let mut r = row();
        r.thread_count = Some(3);
        r.label_counts = Some(BTreeMap::from([("a".into(), 3), ("b".into(), 1)]));
        let chips = label_chips(&r, &MailFolder::INBOX, &lookup);
        let partial: Vec<(&str, bool)> = chips
            .shown
            .iter()
            .map(|c| (c.entry.id.as_str(), c.partial))
            .collect();
        assert_eq!(partial, [("b", true), ("a", false)]);
    }

    #[test]
    fn sent_by_names_another_member_and_never_yourself() {
        let by = SentBy {
            alias_id: "al".into(),
            account_id: "other".into(),
        };
        let named = |_: &str, _: &str| {
            Some(AliasMember {
                full_name: "  Ines Calloway ".into(),
                email: "ines@thelemail.test".into(),
            })
        };
        let bare = |_: &str, _: &str| {
            Some(AliasMember {
                full_name: " ".into(),
                email: "ines@thelemail.test".into(),
            })
        };
        let gone = |_: &str, _: &str| None;
        assert_eq!(
            sent_by_name(&by, "me", &named).as_deref(),
            Some("Ines Calloway")
        );
        assert_eq!(
            sent_by_name(&by, "me", &bare).as_deref(),
            Some("ines@thelemail.test")
        );
        assert_eq!(sent_by_name(&by, "me", &gone), None);
        assert_eq!(sent_by_name(&by, "other", &named), None);
    }

    #[test]
    fn snooze_returns_count_unread_inbox_rows_past_their_wake_time() {
        let mut back = row();
        back.unread = true;
        back.snoozed_until = Some("2026-11-30T10:00:00Z".into());
        let mut read = back.clone();
        read.unread = false;
        let mut later = back.clone();
        later.snoozed_until = Some("2026-12-30T10:00:00Z".into());
        let now = super::super::row::parse_epoch("2026-11-30T12:00:00Z").unwrap();
        assert_eq!(snooze_returned(&[back, read, later], now), 1);
    }

    #[test]
    fn plain_subjects_drop_emoji_presentation_selectors_and_combining_marks() {
        assert_eq!(
            plain_subject("Hi \u{2764}\u{FE0F} there"),
            "Hi \u{2764} there"
        );
        assert_eq!(plain_subject("1\u{20E3} keycap"), "1 keycap");
        assert_eq!(plain_subject("plain"), "plain");
    }

    #[test]
    fn wake_time_shows_only_for_snoozed_rows() {
        let mut r = row();
        r.snoozed_until = Some("2026-12-01T08:00:00Z".into());
        assert_eq!(wake_epoch(&r), None);
        r.folder = sys(SystemFolder::Snoozed);
        assert!(wake_epoch(&r).is_some());
        r.snoozed_until = Some("soon".into());
        assert_eq!(wake_epoch(&r), None);
    }
}
