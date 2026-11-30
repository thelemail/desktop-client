use thelemail_core::api::messages::MailboxCounts;
use thelemail_i18n::m;
use thelemail_ui::icons::{Gesture, IconName};

use crate::router::SystemFolder;

pub const PRIMARY: [SystemFolder; 5] = [
    SystemFolder::Inbox,
    SystemFolder::Starred,
    SystemFolder::Sent,
    SystemFolder::Drafts,
    SystemFolder::Archive,
];

pub const MORE: [SystemFolder; 4] = [
    SystemFolder::Snoozed,
    SystemFolder::Scheduled,
    SystemFolder::Spam,
    SystemFolder::Trash,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tally {
    Unread,
    Total,
}

pub struct Look {
    pub icon: IconName,
    pub active: IconName,
    pub gesture: Gesture,
}

pub fn look(folder: SystemFolder) -> Look {
    let (icon, active, gesture) = match folder {
        SystemFolder::Inbox => (IconName::Envelope, IconName::EnvelopeSolid, Gesture::Drop),
        SystemFolder::Starred => (IconName::Star, IconName::StarSolid, Gesture::Spin),
        SystemFolder::Sent => (
            IconName::PaperPlane,
            IconName::PaperPlaneSolid,
            Gesture::Fly,
        ),
        SystemFolder::Drafts => (IconName::FileLines, IconName::FileLinesSolid, Gesture::Tilt),
        SystemFolder::Archive => (
            IconName::BoxArchive,
            IconName::BoxArchiveSolid,
            Gesture::Drop,
        ),
        SystemFolder::Snoozed => (IconName::Clock, IconName::ClockSolid, Gesture::Ring),
        SystemFolder::Scheduled => (
            IconName::PaperPlaneTop,
            IconName::PaperPlaneTopSolid,
            Gesture::FlyLevel,
        ),
        SystemFolder::Spam => (
            IconName::ShieldExclamation,
            IconName::ShieldExclamationSolid,
            Gesture::Pulse,
        ),
        SystemFolder::Trash => (IconName::TrashCan, IconName::TrashCanSolid, Gesture::Shake),
    };
    Look {
        icon,
        active,
        gesture,
    }
}

pub fn name(folder: SystemFolder) -> &'static str {
    match folder {
        SystemFolder::Inbox => m::mailbox_folder_inbox(),
        SystemFolder::Starred => m::mailbox_folder_starred(),
        SystemFolder::Sent => m::mailbox_folder_sent(),
        SystemFolder::Drafts => m::mailbox_folder_drafts(),
        SystemFolder::Scheduled => m::mailbox_folder_scheduled(),
        SystemFolder::Snoozed => m::mailbox_folder_snoozed(),
        SystemFolder::Archive => m::mailbox_folder_archive(),
        SystemFolder::Spam => m::mailbox_folder_spam(),
        SystemFolder::Trash => m::mailbox_folder_trash(),
    }
}

pub fn count(
    folder: SystemFolder,
    counts: Option<&MailboxCounts>,
    scheduled: Option<u64>,
) -> Option<(u64, Tally)> {
    let (value, tally) = match folder {
        SystemFolder::Inbox => (counts?.inbox, Tally::Unread),
        SystemFolder::Starred => (counts?.starred, Tally::Total),
        SystemFolder::Drafts => (counts?.drafts, Tally::Total),
        SystemFolder::Snoozed => (counts?.snoozed, Tally::Total),
        SystemFolder::Spam => (counts?.spam, Tally::Unread),
        SystemFolder::Scheduled => (scheduled?, Tally::Total),
        SystemFolder::Sent | SystemFolder::Archive | SystemFolder::Trash => return None,
    };
    (value > 0).then_some((value, tally))
}

pub fn brass(folder: SystemFolder) -> bool {
    folder == SystemFolder::Inbox
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> MailboxCounts {
        MailboxCounts {
            inbox: 4,
            starred: 2,
            spam: 1,
            snoozed: 0,
            drafts: 7,
            ..MailboxCounts::default()
        }
    }

    #[test]
    fn folders_show_the_counts_the_web_shows() {
        let counts = sample();
        let of = |f| count(f, Some(&counts), Some(3));
        assert_eq!(of(SystemFolder::Inbox), Some((4, Tally::Unread)));
        assert_eq!(of(SystemFolder::Starred), Some((2, Tally::Total)));
        assert_eq!(of(SystemFolder::Drafts), Some((7, Tally::Total)));
        assert_eq!(of(SystemFolder::Spam), Some((1, Tally::Unread)));
        assert_eq!(of(SystemFolder::Scheduled), Some((3, Tally::Total)));
        assert_eq!(of(SystemFolder::Snoozed), None);
        for quiet in [
            SystemFolder::Sent,
            SystemFolder::Archive,
            SystemFolder::Trash,
        ] {
            assert_eq!(of(quiet), None);
        }
    }

    #[test]
    fn nothing_loaded_shows_no_count_rather_than_zero() {
        assert_eq!(count(SystemFolder::Inbox, None, None), None);
        assert_eq!(count(SystemFolder::Scheduled, None, None), None);
        assert_eq!(
            count(SystemFolder::Scheduled, None, Some(2)),
            Some((2, Tally::Total))
        );
    }

    #[test]
    fn more_holds_the_four_folders_the_web_hides() {
        assert_eq!(PRIMARY.len() + MORE.len(), 9);
        assert!(!PRIMARY.iter().any(|f| MORE.contains(f)));
    }
}
