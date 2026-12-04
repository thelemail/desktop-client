use super::*;
use crate::realtime::HintKind;

fn entry(alias: &str, account: &str, expires_at: &str) -> ReplyPresenceEntry {
    ReplyPresenceEntry {
        alias_id: alias.into(),
        account_id: account.into(),
        since: String::new(),
        expires_at: expires_at.into(),
    }
}

fn member(account: &str, email: &str, full_name: &str) -> AliasMember {
    AliasMember {
        account_id: account.into(),
        email: email.into(),
        full_name: full_name.into(),
        ..Default::default()
    }
}

fn hint(kind: &str, id: Option<&str>, thread: Option<&str>) -> Hint {
    Hint {
        account_id: "acct".into(),
        kind: HintKind::parse(kind),
        id: id.map(str::to_owned),
        thread_id: thread.map(str::to_owned),
        rev: None,
    }
}

#[test]
fn rechecks_just_after_the_earliest_expiry() {
    let now = "2026-12-02T10:00:00Z"
        .parse::<jiff::Timestamp>()
        .unwrap()
        .as_millisecond();
    let entries = [
        entry("a", "x", "2026-12-02T10:00:30Z"),
        entry("a", "y", "2026-12-02T10:00:10Z"),
    ];
    assert_eq!(
        recheck_after(&entries, now),
        Some(Duration::from_millis(10_250))
    );
    let soon = [entry("a", "x", "2026-12-02T10:00:00.100Z")];
    assert_eq!(
        recheck_after(&soon, now),
        Some(Duration::from_millis(1_000))
    );
    assert_eq!(recheck_after(&[], now), None);
}

#[test]
fn only_presence_hints_for_the_watched_conversation_count() {
    assert!(hint_matches(
        &hint("reply_presence.updated", Some("m9"), Some("t1")),
        "m1",
        Some("t1")
    ));
    assert!(hint_matches(
        &hint("reply_presence.updated", Some("m1"), Some("t2")),
        "m1",
        Some("t1")
    ));
    assert!(!hint_matches(
        &hint("reply_presence.updated", Some("m9"), Some("t2")),
        "m1",
        Some("t1")
    ));
    assert!(hint_matches(
        &hint("reply_presence.updated", Some("m9"), None),
        "m1",
        Some("t1")
    ));
    assert!(!hint_matches(
        &hint("message.updated", Some("m1"), Some("t1")),
        "m1",
        Some("t1")
    ));
}

#[test]
fn the_line_names_members_and_falls_back_to_someone() {
    let entries = [entry("a", "x", ""), entry("a", "y", "")];
    let none = |_: &ReplyPresenceEntry| None;
    assert_eq!(replying_line(&[], none), None);
    assert_eq!(
        replying_line(&entries, none).as_deref(),
        Some("Someone else is replying")
    );
    let one = |e: &ReplyPresenceEntry| {
        (e.account_id == "x").then(|| member("x", "ada@thelemail.test", " Ada "))
    };
    assert_eq!(
        replying_line(&entries, one).as_deref(),
        Some("Ada is replying")
    );
    let both = |e: &ReplyPresenceEntry| {
        Some(if e.account_id == "x" {
            member("x", "ada@thelemail.test", "Ada")
        } else {
            member("y", "bo@thelemail.test", "")
        })
    };
    assert_eq!(
        replying_line(&entries, both).as_deref(),
        Some("Ada, bo@thelemail.test are replying")
    );
}
