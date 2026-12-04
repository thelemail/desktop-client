use std::collections::BTreeMap;

use serde::Deserialize;
use thelemail_mime::Party;

use super::forward::{AddressedMessage, addressed_identity, forward_fallback_text, forward_source};
use super::identities::{
    AccountAddress, IdentityKind, SendIdentity, choose_from, from_needs_choice, identity_label,
    reply_choices, send_identity_of,
};
use super::reply_recipients::{
    ReplyLists, ReplyMode, ReplySeed, ReplyToParty, drop_reply_to, effective_reply_to,
    reply_targets, reply_to_summary, switch_reply_mode,
};
use super::subjects::{forward_subject, reply_subject, stripped_subject};
use super::threading::{ReplyThreadIds, merge_references, reply_thread_headers, saved_thread_ids};
use crate::mailbox::query::{MailFolder, SystemFolder};
use crate::mailbox::row::{Direction, MailRow, Recipient, RecipientKind, Sealed};

const VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/compose/vectors.json"
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    threading: Vec<ThreadingCase>,
    subjects: Vec<SubjectCase>,
    identity_of: Vec<IdentityOfCase>,
    choices: Vec<ChoiceCase>,
    me: Vec<String>,
    reply: Vec<ReplyCase>,
    summaries: Vec<SummaryCase>,
    forward_sources: Vec<ForwardCase>,
    fallbacks: Vec<FallbackCase>,
    owned: Vec<String>,
    addressed: Vec<AddressedCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadingCase {
    existing: Option<Vec<String>>,
    parent: Option<String>,
    merged: Vec<String>,
    headers: WireHeaders,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireHeaders {
    in_reply_to_message_id: String,
    in_reply_to_header: Option<String>,
    references: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct SubjectCase {
    input: String,
    stripped: String,
    reply: String,
    forward: String,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct WireAddress {
    id: String,
    email: String,
    name: Option<String>,
    shared: bool,
    is_primary: bool,
    shared_alias_id: Option<String>,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct WireIdentity {
    name: String,
    email: String,
    kind: String,
    address_id: String,
    alias_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentityOfCase {
    address: WireAddress,
    full_name: Option<String>,
    identity: WireIdentity,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChoiceCase {
    set: String,
    wanted: Option<String>,
    pinned: Option<String>,
    suspended: Vec<String>,
    identity: Option<WireIdentity>,
    unavailable: Option<String>,
    needs_choice: bool,
}

#[derive(Deserialize, Clone)]
struct WireRecipient {
    kind: String,
    display: String,
    address: String,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
struct WireParty {
    display: String,
    address: String,
    #[serde(default)]
    offsite: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireSeed {
    sender: WireParty,
    sender_is_me: bool,
    recipients: Vec<WireRecipient>,
    #[serde(default)]
    reply_to: Vec<WireParty>,
}

#[derive(Deserialize)]
struct WireTargets {
    to: Vec<WireParty>,
    cc: Vec<WireParty>,
}

#[derive(Deserialize)]
struct WireStart {
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
}

#[derive(Deserialize)]
struct WireLists {
    to: Vec<String>,
    cc: Vec<String>,
    added: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplyCase {
    name: String,
    seed: WireSeed,
    targets: BTreeMap<String, WireTargets>,
    effective: Vec<WireParty>,
    start: WireStart,
    to_all: WireLists,
    back: WireLists,
    drops: BTreeMap<String, WireLists>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireEntry {
    reply_to: Option<Vec<WireParty>>,
    from_addr: String,
    folder: Option<String>,
}

#[derive(Deserialize)]
struct WireSummary {
    list: String,
    offsite: bool,
}

#[derive(Deserialize)]
struct SummaryCase {
    entry: WireEntry,
    summary: Option<WireSummary>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct WireThreadItem {
    delivered_to: Option<String>,
    recipients: Vec<WireRecipient>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct WireMessage {
    direction: String,
    from: String,
    from_addr: String,
    to: String,
    recipients: Vec<WireRecipient>,
    epoch: i64,
    subj: String,
    delivered_to: Option<String>,
    #[serde(default)]
    thread: Vec<WireThreadItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireSource {
    from_display: String,
    from_address: String,
    to_line: String,
    cc_line: Option<String>,
    epoch: i64,
    subject: String,
}

#[derive(Deserialize)]
struct ForwardCase {
    name: String,
    msg: WireMessage,
    source: WireSource,
}

#[derive(Deserialize)]
struct FallbackCase {
    body: Option<Vec<String>>,
    prev: Option<String>,
    text: String,
}

#[derive(Deserialize)]
struct AddressedCase {
    name: String,
    msg: WireMessage,
    identity: Option<String>,
}

fn vectors() -> Vectors {
    let raw = std::fs::read_to_string(VECTORS).expect("compose vectors");
    serde_json::from_str(&raw).expect("parse compose vectors")
}

fn kind_of(k: &str) -> RecipientKind {
    match k {
        "cc" => RecipientKind::Cc,
        "bcc" => RecipientKind::Bcc,
        _ => RecipientKind::To,
    }
}

fn recipient(r: &WireRecipient) -> Recipient {
    Recipient {
        display: r.display.clone(),
        address: r.address.clone(),
        kind: kind_of(&r.kind),
    }
}

fn reply_to_party(p: &WireParty) -> ReplyToParty {
    ReplyToParty {
        display: p.display.clone(),
        address: p.address.clone(),
        offsite: p.offsite.unwrap_or(false),
    }
}

fn seed(w: &WireSeed) -> ReplySeed {
    ReplySeed {
        sender: Party::new(w.sender.display.clone(), w.sender.address.clone()),
        sender_is_me: w.sender_is_me,
        recipients: w.recipients.iter().map(recipient).collect(),
        reply_to: w.reply_to.iter().map(reply_to_party).collect(),
    }
}

fn parties(list: &[WireParty]) -> Vec<Party> {
    list.iter()
        .map(|p| Party::new(p.display.clone(), p.address.clone()))
        .collect()
}

fn identity(i: &SendIdentity) -> WireIdentity {
    WireIdentity {
        name: i.name.clone(),
        email: i.email.clone(),
        kind: match i.kind {
            IdentityKind::Default => "Default",
            IdentityKind::Identity => "Identity",
            IdentityKind::Alias => "Alias",
        }
        .to_owned(),
        address_id: i.address_id.clone(),
        alias_id: i.alias_id.clone(),
    }
}

fn address(a: &WireAddress) -> AccountAddress {
    AccountAddress {
        id: a.id.clone(),
        email: a.email.clone(),
        name: a.name.clone(),
        shared: a.shared,
        is_primary: a.is_primary,
        shared_alias_id: a.shared_alias_id.clone(),
        suspended: false,
        ..Default::default()
    }
}

fn row(m: &WireMessage) -> MailRow {
    MailRow {
        id: "m1".into(),
        direction: if m.direction == "sent" {
            Direction::Sent
        } else {
            Direction::Received
        },
        folder: MailFolder::System(SystemFolder::Inbox),
        folder_id: None,
        returns_to_archive: false,
        from: m.from.clone(),
        from_addr: m.from_addr.clone(),
        sender_mismatch: false,
        bimi_domain: None,
        unsubscribe: None,
        calendar_method: None,
        to: m.to.clone(),
        recipients: m.recipients.iter().map(recipient).collect(),
        reply_to: None,
        epoch: m.epoch,
        subject: m.subj.clone(),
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

#[test]
fn threading_matches_the_web() {
    for c in vectors().threading {
        let existing = c.existing.clone().unwrap_or_default();
        assert_eq!(merge_references(&existing, c.parent.as_deref()), c.merged);
        let headers = reply_thread_headers(&ReplyThreadIds {
            seed_id: "seed-1".into(),
            external_message_id: c.parent.clone().filter(|p| !p.is_empty()),
            references: existing,
        });
        assert_eq!(
            headers.in_reply_to_message_id,
            c.headers.in_reply_to_message_id
        );
        assert_eq!(headers.in_reply_to_header, c.headers.in_reply_to_header);
        assert_eq!(headers.references, c.headers.references.unwrap_or_default());
    }
}

#[test]
fn thread_headers_saved_in_a_draft_come_back_unchanged() {
    let headers = reply_thread_headers(&ReplyThreadIds {
        seed_id: "m-1".into(),
        external_message_id: Some("<b@x>".into()),
        references: vec!["<a@x>".into()],
    });
    let back = saved_thread_ids(
        Some(&headers.in_reply_to_message_id),
        headers.in_reply_to_header.as_deref(),
        &headers.references,
    )
    .expect("ids");
    assert_eq!(reply_thread_headers(&back), headers);
    assert_eq!(saved_thread_ids(Some("m-1"), None, &[]), None);
    assert_eq!(saved_thread_ids(None, Some("<b@x>"), &[]), None);
}

#[test]
fn subjects_match_the_web() {
    for c in vectors().subjects {
        assert_eq!(stripped_subject(&c.input), c.stripped, "{:?}", c.input);
        assert_eq!(reply_subject(&c.input), c.reply, "{:?}", c.input);
        assert_eq!(forward_subject(&c.input), c.forward, "{:?}", c.input);
    }
}

#[test]
fn identities_match_the_web() {
    let v = vectors();
    let mut all = Vec::new();
    for c in &v.identity_of {
        let got = send_identity_of(&address(&c.address), c.full_name.as_deref());
        assert_eq!(identity(&got), c.identity);
        if c.full_name.as_deref() == Some("Ada Calloway") {
            all.push(got);
        }
    }
    for c in v.choices {
        let options: Vec<SendIdentity> = all
            .iter()
            .filter(|i| match c.set.as_str() {
                "all" => true,
                "noDefault" => i.kind != IdentityKind::Default,
                "aliasesOnly" => i.kind == IdentityKind::Alias,
                _ => false,
            })
            .cloned()
            .collect();
        let choice = choose_from(&options, c.wanted.as_deref());
        let label = format!("{} {:?} {:?}", c.set, c.wanted, c.pinned);
        assert_eq!(
            choice.identity.as_ref().map(identity),
            c.identity,
            "{label}"
        );
        assert_eq!(choice.unavailable, c.unavailable, "{label}");
        let suspended = c.suspended.clone();
        assert_eq!(
            from_needs_choice(&choice, c.pinned.as_deref(), |e| suspended
                .iter()
                .any(|s| s == e)),
            c.needs_choice,
            "{label} {:?}",
            c.suspended
        );
    }
}

#[test]
fn reply_recipients_match_the_web() {
    let v = vectors();
    let me: Vec<&str> = v.me.iter().map(String::as_str).collect();
    let make = |p: &Party| p.address.clone();
    for c in &v.reply {
        let s = seed(&c.seed);
        for (mode_name, mode) in [("reply", ReplyMode::Reply), ("all", ReplyMode::All)] {
            let t = reply_targets(&s, mode, me.iter().copied());
            let want = &c.targets[mode_name];
            assert_eq!(t.to, parties(&want.to), "{} {mode_name} to", c.name);
            assert_eq!(t.cc, parties(&want.cc), "{} {mode_name} cc", c.name);
        }
        let effective: Vec<ReplyToParty> = c.effective.iter().map(reply_to_party).collect();
        assert_eq!(
            effective_reply_to(&s, me.iter().copied()),
            effective,
            "{} effective",
            c.name
        );
        let start = ReplyLists {
            to: c.start.to.clone(),
            cc: c.start.cc.clone(),
            bcc: c.start.bcc.clone(),
        };
        let to_all = switch_reply_mode(
            &start,
            ReplyMode::All,
            &s,
            me.iter().copied(),
            &[],
            String::as_str,
            make,
        );
        assert_eq!(to_all.to, c.to_all.to, "{} toAll", c.name);
        assert_eq!(to_all.cc, c.to_all.cc, "{} toAll", c.name);
        assert_eq!(to_all.added, c.to_all.added, "{} toAll", c.name);
        let back = switch_reply_mode(
            &ReplyLists {
                to: to_all.to.clone(),
                cc: to_all.cc.clone(),
                bcc: start.bcc.clone(),
            },
            ReplyMode::Reply,
            &s,
            me.iter().copied(),
            &to_all.added,
            String::as_str,
            make,
        );
        assert_eq!(back.to, c.back.to, "{} back", c.name);
        assert_eq!(back.cc, c.back.cc, "{} back", c.name);
        assert_eq!(back.added, c.back.added, "{} back", c.name);
        for (mode_name, mode) in [("reply", ReplyMode::Reply), ("all", ReplyMode::All)] {
            let (to, cc, added) = match mode {
                ReplyMode::Reply => (start.to.clone(), Vec::new(), Vec::new()),
                ReplyMode::All => (to_all.to.clone(), to_all.cc.clone(), to_all.added.clone()),
            };
            let d = drop_reply_to(
                (&to, &cc),
                mode,
                &s,
                me.iter().copied(),
                &added,
                String::as_str,
                make,
            );
            let want = &c.drops[mode_name];
            assert_eq!(d.to, want.to, "{} drop {mode_name}", c.name);
            assert_eq!(d.cc, want.cc, "{} drop {mode_name}", c.name);
            assert_eq!(d.added, want.added, "{} drop {mode_name}", c.name);
            assert!(d.seed.reply_to.is_empty());
        }
    }
}

#[test]
fn reply_to_summaries_match_the_web() {
    for c in vectors().summaries {
        let reply_to: Vec<ReplyToParty> = c
            .entry
            .reply_to
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(reply_to_party)
            .collect();
        let got = reply_to_summary(&reply_to, &c.entry.from_addr, c.entry.folder.as_deref());
        match (got, c.summary) {
            (None, None) => {}
            (Some(g), Some(w)) => {
                assert_eq!(g.list, w.list);
                assert_eq!(g.offsite, w.offsite);
            }
            (g, w) => panic!("{g:?} vs {:?}", w.map(|w| w.list)),
        }
    }
}

#[test]
fn forward_helpers_match_the_web() {
    let v = vectors();
    for c in &v.forward_sources {
        let src = forward_source(Some(&row(&c.msg)), "Ada Calloway", None, None, 0);
        assert_eq!(src.from_display, c.source.from_display, "{}", c.name);
        assert_eq!(src.from_address, c.source.from_address, "{}", c.name);
        assert_eq!(src.to_line, c.source.to_line, "{}", c.name);
        assert_eq!(src.cc_line, c.source.cc_line, "{}", c.name);
        assert_eq!(src.epoch_ms, c.source.epoch, "{}", c.name);
        assert_eq!(src.subject, c.source.subject, "{}", c.name);
    }
    for c in &v.fallbacks {
        assert_eq!(
            forward_fallback_text(
                c.body.as_deref().unwrap_or_default(),
                c.prev.as_deref().unwrap_or_default()
            ),
            c.text
        );
    }
    let owned = v.owned.clone();
    let own = |a: &str| {
        let key = a.trim().to_lowercase();
        owned.iter().find(|o| **o == key).cloned()
    };
    for c in &v.addressed {
        let main = row(&c.msg);
        let thread_rows: Vec<(MailRow, Option<String>)> = c
            .msg
            .thread
            .iter()
            .map(|t| {
                let mut r = row(&c.msg);
                r.recipients = t.recipients.iter().map(recipient).collect();
                (r, t.delivered_to.clone())
            })
            .collect();
        let thread: Vec<AddressedMessage<'_>> = thread_rows
            .iter()
            .map(|(r, d)| AddressedMessage {
                row: r,
                delivered_to: d.as_deref(),
            })
            .collect();
        let msg = AddressedMessage {
            row: &main,
            delivered_to: c.msg.delivered_to.as_deref(),
        };
        assert_eq!(
            addressed_identity(&msg, &thread, own),
            c.identity,
            "{}",
            c.name
        );
    }
}

#[test]
fn identity_options_fall_back_to_the_account_and_hide_suspended_addresses() {
    let fallback =
        super::identities::identity_options(&[], Some("Orla Finch"), "orla@thelemail.test");
    assert_eq!(fallback.len(), 1);
    assert_eq!(fallback[0].name, "Orla Finch");
    assert_eq!(fallback[0].kind, IdentityKind::Default);
    let list = [
        AccountAddress {
            id: "a1".into(),
            email: "orla@thelemail.test".into(),
            name: None,
            shared: false,
            is_primary: true,
            shared_alias_id: None,
            suspended: false,
            ..Default::default()
        },
        AccountAddress {
            id: "a2".into(),
            email: "old@thelemail.test".into(),
            name: None,
            shared: false,
            is_primary: false,
            shared_alias_id: None,
            suspended: true,
            ..Default::default()
        },
    ];
    let options = super::identities::identity_options(&list, None, "orla@thelemail.test");
    let emails: Vec<_> = options.iter().map(|o| o.email.as_str()).collect();
    assert_eq!(emails, ["orla@thelemail.test"]);
    assert_eq!(
        super::identities::address_by_email(&list, " OLD@thelemail.test ").map(|a| a.id.as_str()),
        Some("a2")
    );
}

fn own(id: &str, shared: bool, suspended: bool) -> AccountAddress {
    AccountAddress {
        id: id.to_owned(),
        email: format!("{id}@thelemail.test"),
        name: None,
        shared,
        is_primary: false,
        shared_alias_id: None,
        suspended,
        ..Default::default()
    }
}

#[test]
fn reply_choices_skip_shared_and_suspended_unless_kept() {
    let all = [
        own("a", false, false),
        own("b", true, false),
        own("c", false, true),
    ];
    let ids = |keep| -> Vec<String> {
        reply_choices(&all, keep)
            .into_iter()
            .map(|a| a.id.clone())
            .collect()
    };
    assert_eq!(ids(None), vec!["a"]);
    assert_eq!(ids(Some("c")), vec!["a", "c"]);
}

#[test]
fn identity_label_wraps_a_name() {
    assert_eq!(
        identity_label(Some(" Ada "), "ada@thelemail.test"),
        "Ada <ada@thelemail.test>"
    );
    assert_eq!(
        identity_label(Some("  "), "ada@thelemail.test"),
        "ada@thelemail.test"
    );
}
