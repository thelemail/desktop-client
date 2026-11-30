use super::hint::{Entity, HintKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Effects {
    pub poke_mirror: bool,
    pub counts: bool,
    pub drafts: bool,
    pub scheduled: bool,
    pub profile: bool,
    pub settings: bool,
    pub billing: bool,
    pub collections: bool,
    pub streams: bool,
}

pub fn effects(kind: &HintKind) -> Effects {
    let source = matches!(
        kind.entity,
        Entity::Message
            | Entity::Thread
            | Entity::Mailbox
            | Entity::Draft
            | Entity::ScheduledSend
            | Entity::SharedAlias
            | Entity::MailCollection
    );
    let counts = matches!(
        kind.entity,
        Entity::Message | Entity::Thread | Entity::Mailbox | Entity::Draft | Entity::MailCollection
    );
    let mut out = Effects {
        poke_mirror: source,
        counts,
        drafts: kind.entity == Entity::Draft,
        scheduled: kind.entity == Entity::ScheduledSend,
        collections: kind.entity == Entity::MailCollection,
        streams: kind.entity == Entity::Mailbox,
        ..Effects::default()
    };
    match kind.entity {
        Entity::Address | Entity::Lifecycle | Entity::Account | Entity::AccountKeys => {
            out.profile = true;
        }
        Entity::Subscription => {
            out.profile = true;
            out.billing = true;
        }
        Entity::Settings => out.settings = true,
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(kind: &str) -> Effects {
        effects(&HintKind::parse(kind))
    }

    #[test]
    fn mail_changes_poke_the_mirror_and_reload_counts() {
        for kind in ["message.created", "message.deleted", "thread.updated"] {
            assert_eq!(
                of(kind),
                Effects {
                    poke_mirror: true,
                    counts: true,
                    ..Effects::default()
                },
                "{kind}"
            );
        }
    }

    #[test]
    fn a_mailbox_change_also_reloads_the_open_lists() {
        assert_eq!(
            of("mailbox.invalidated"),
            Effects {
                poke_mirror: true,
                counts: true,
                streams: true,
                ..Effects::default()
            }
        );
    }

    #[test]
    fn a_collection_change_also_reloads_the_collections() {
        assert_eq!(
            of("mail_collection.deleted"),
            Effects {
                poke_mirror: true,
                counts: true,
                collections: true,
                ..Effects::default()
            }
        );
    }

    #[test]
    fn draft_changes_reload_drafts_and_counts() {
        assert_eq!(
            of("draft.updated"),
            Effects {
                poke_mirror: true,
                counts: true,
                drafts: true,
                ..Effects::default()
            }
        );
    }

    #[test]
    fn scheduled_changes_reload_the_scheduled_list() {
        assert_eq!(
            of("scheduled_send.invalidated"),
            Effects {
                poke_mirror: true,
                scheduled: true,
                ..Effects::default()
            }
        );
    }

    #[test]
    fn shared_alias_changes_poke_the_mirror_only() {
        assert_eq!(
            of("shared_alias.created"),
            Effects {
                poke_mirror: true,
                ..Effects::default()
            }
        );
    }

    #[test]
    fn account_changes_reload_the_profile() {
        for kind in [
            "address.created",
            "address.deleted",
            "lifecycle.updated",
            "account.updated",
            "account_keys.updated",
        ] {
            assert_eq!(
                of(kind),
                Effects {
                    profile: true,
                    ..Effects::default()
                },
                "{kind}"
            );
        }
    }

    #[test]
    fn a_subscription_change_reloads_profile_and_billing() {
        assert_eq!(
            of("subscription.updated"),
            Effects {
                profile: true,
                billing: true,
                ..Effects::default()
            }
        );
    }

    #[test]
    fn settings_changes_reload_the_settings() {
        assert_eq!(
            of("settings.updated"),
            Effects {
                settings: true,
                ..Effects::default()
            }
        );
    }

    #[test]
    fn hints_for_screens_only_change_nothing_in_core() {
        for kind in [
            "signature.updated",
            "contact.updated",
            "blocked_sender.created",
            "calendar.invalidated",
            "calendar_item.created",
            "calendar_invitation.updated",
            "reply_presence.updated",
            "widget.spun",
        ] {
            assert_eq!(of(kind), Effects::default(), "{kind}");
        }
    }
}
