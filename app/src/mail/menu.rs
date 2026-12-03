use thelemail_core::mailbox::present::{BulkAction, Caps, bulk_actions};

use crate::menus::MessageState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenRow {
    pub starred: bool,
    pub unread: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Nothing,
    Open(Option<OpenRow>),
    Selection { matching: bool, open: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Available {
    pub reply: bool,
    pub archive: bool,
    pub moves: bool,
    pub labels: bool,
    pub star: bool,
    pub read: bool,
    pub open: bool,
}

pub fn available(caps: Caps, target: Target) -> (Available, MessageState) {
    match target {
        Target::Nothing => (Available::default(), MessageState::default()),
        Target::Open(row) => (
            Available {
                reply: caps.reply,
                archive: caps.archive,
                moves: caps.moves,
                labels: caps.labels,
                star: caps.star && row.is_some(),
                read: caps.mark_read && row.is_some(),
                open: true,
            },
            row.map_or_else(MessageState::default, |r| MessageState {
                starred: r.starred,
                unread: r.unread,
            }),
        ),
        Target::Selection { matching, open } => {
            let has = |wanted: BulkAction| bulk_actions(caps, matching).any(|a| a == wanted);
            (
                Available {
                    archive: has(BulkAction::Archive),
                    moves: has(BulkAction::Move),
                    labels: has(BulkAction::Labels),
                    read: has(BulkAction::Read),
                    open,
                    ..Available::default()
                },
                MessageState::default(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use thelemail_core::mailbox::present::caps_for;
    use thelemail_core::mailbox::{MailFolder, SystemFolder};

    use super::*;

    fn inbox() -> Caps {
        caps_for(&MailFolder::System(SystemFolder::Inbox))
    }

    #[test]
    fn nothing_open_disables_every_message_item() {
        let (on, state) = available(inbox(), Target::Nothing);
        assert_eq!(on, Available::default());
        assert_eq!(state, MessageState::default());
    }

    #[test]
    fn an_open_message_enables_its_folder_actions_and_names_the_toggles() {
        let row = OpenRow {
            starred: true,
            unread: false,
        };
        let (on, state) = available(inbox(), Target::Open(Some(row)));
        assert!(on.reply && on.archive && on.moves && on.labels && on.star && on.read && on.open);
        assert_eq!(
            state,
            MessageState {
                starred: true,
                unread: false
            }
        );
    }

    #[test]
    fn toggles_wait_for_the_row() {
        let (on, _) = available(inbox(), Target::Open(None));
        assert!(on.reply && on.open);
        assert!(!on.star && !on.read);
    }

    #[test]
    fn trash_has_no_archive_or_reply() {
        let caps = caps_for(&MailFolder::System(SystemFolder::Trash));
        let (on, _) = available(
            caps,
            Target::Open(Some(OpenRow {
                starred: false,
                unread: false,
            })),
        );
        assert!(!on.archive && !on.reply);
    }

    #[test]
    fn a_selection_offers_only_bulk_actions() {
        let (on, state) = available(
            inbox(),
            Target::Selection {
                matching: false,
                open: false,
            },
        );
        assert!(on.archive && on.moves && on.labels && on.read);
        assert!(!on.reply && !on.star && !on.open);
        assert!(state.unread);
    }

    #[test]
    fn a_selection_keeps_print_and_find_for_the_message_on_screen() {
        let (on, _) = available(
            inbox(),
            Target::Selection {
                matching: false,
                open: true,
            },
        );
        assert!(on.open);
        assert!(!on.reply && !on.star);
    }

    #[test]
    fn a_matching_selection_cannot_mark_read() {
        let (on, _) = available(
            inbox(),
            Target::Selection {
                matching: true,
                open: false,
            },
        );
        assert!(on.archive && on.moves && on.labels);
        assert!(!on.read);
    }
}
