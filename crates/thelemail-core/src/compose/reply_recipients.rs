use std::collections::HashSet;

use thelemail_mime::Party;

use crate::collections::rules::js_trim;
use crate::mailbox::row::{self, Recipient, RecipientKind};
use crate::recipient::is_own_recipient;

pub type ReplyToParty = row::Party;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyMode {
    Reply,
    All,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplySeed {
    pub sender: Party,
    pub sender_is_me: bool,
    pub recipients: Vec<Recipient>,
    pub reply_to: Vec<ReplyToParty>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplyTargets {
    pub to: Vec<Party>,
    pub cc: Vec<Party>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyLists<T> {
    pub to: Vec<T>,
    pub cc: Vec<T>,
    pub bcc: Vec<T>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switched<T> {
    pub to: Vec<T>,
    pub cc: Vec<T>,
    pub added: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped<T> {
    pub to: Vec<T>,
    pub cc: Vec<T>,
    pub added: Vec<String>,
    pub seed: ReplySeed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyToSummary {
    pub list: String,
    pub offsite: bool,
}

trait Addressed {
    fn address(&self) -> &str;
}

impl Addressed for Party {
    fn address(&self) -> &str {
        &self.address
    }
}

impl Addressed for ReplyToParty {
    fn address(&self) -> &str {
        &self.address
    }
}

fn norm(address: &str) -> String {
    js_trim(address).to_lowercase()
}

fn dedupe<P: Addressed + Clone>(
    list: &[P],
    exclude: &HashSet<String>,
    mine: &HashSet<String>,
) -> Vec<P> {
    let mut seen = exclude.clone();
    let mut out = Vec::new();
    for p in list {
        let key = norm(p.address());
        if key.is_empty()
            || seen.contains(&key)
            || is_own_recipient(&key, mine.iter().map(String::as_str))
        {
            continue;
        }
        seen.insert(key);
        out.push(p.clone());
    }
    out
}

fn own_set<'a>(my_emails: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    my_emails.into_iter().map(norm).collect()
}

fn sender_is_mine(seed: &ReplySeed, mine: &HashSet<String>) -> bool {
    let sender = norm(&seed.sender.address);
    seed.sender_is_me || (!sender.is_empty() && mine.contains(&sender))
}

fn reply_party(p: &ReplyToParty) -> Party {
    Party::new(p.display.clone(), p.address.clone())
}

fn of_kind(seed: &ReplySeed, kind: RecipientKind) -> Vec<Party> {
    seed.recipients
        .iter()
        .filter(|r| r.kind == kind)
        .map(|r| Party::new(r.display.clone(), r.address.clone()))
        .collect()
}

pub fn effective_reply_to<'a>(
    seed: &ReplySeed,
    my_emails: impl IntoIterator<Item = &'a str>,
) -> Vec<ReplyToParty> {
    let mine = own_set(my_emails);
    if sender_is_mine(seed, &mine) {
        return Vec::new();
    }
    let reply_to = dedupe(&seed.reply_to, &HashSet::new(), &mine);
    let sender = norm(&seed.sender.address);
    if reply_to.len() == 1 && norm(&reply_to[0].address) == sender {
        return Vec::new();
    }
    reply_to
}

pub fn reply_targets<'a>(
    seed: &ReplySeed,
    mode: ReplyMode,
    my_emails: impl IntoIterator<Item = &'a str>,
) -> ReplyTargets {
    let mine = own_set(my_emails);
    let none = HashSet::new();
    let sender_addr = norm(&seed.sender.address);
    let sender_is_me = sender_is_mine(seed, &mine);
    let to_kind = of_kind(seed, RecipientKind::To);
    let cc_kind = of_kind(seed, RecipientKind::Cc);
    let reply_to: Vec<Party> = if sender_is_me {
        Vec::new()
    } else {
        dedupe(&seed.reply_to, &none, &mine)
            .iter()
            .map(reply_party)
            .collect()
    };
    let sender = if sender_addr.is_empty() {
        Vec::new()
    } else {
        vec![seed.sender.clone()]
    };

    let mut to: Vec<Party>;
    let mut cc: Vec<Party> = Vec::new();
    match mode {
        ReplyMode::Reply => {
            to = if sender_is_me {
                dedupe(&to_kind, &none, &none)
            } else if !reply_to.is_empty() {
                reply_to
            } else {
                sender
            };
        }
        ReplyMode::All => {
            let head = if sender_is_me {
                Vec::new()
            } else {
                let mut both = reply_to;
                both.extend(sender);
                dedupe(&both, &none, &none)
            };
            let mut excluded = mine.clone();
            if !sender_addr.is_empty() {
                excluded.insert(sender_addr.clone());
            }
            for p in &head {
                excluded.insert(norm(&p.address));
            }
            to = head;
            to.extend(dedupe(&to_kind, &excluded, &mine));
            let mut in_to = mine.clone();
            for p in &to {
                in_to.insert(norm(&p.address));
            }
            cc = dedupe(&cc_kind, &in_to, &mine);
        }
    }

    if to.is_empty() && cc.is_empty() {
        to = dedupe(&to_kind, &none, &none);
    }
    ReplyTargets { to, cc }
}

pub fn switch_reply_mode<'a, T: Clone>(
    lists: &ReplyLists<T>,
    next: ReplyMode,
    seed: &ReplySeed,
    my_emails: impl IntoIterator<Item = &'a str>,
    added: &[String],
    address_of: impl Fn(&T) -> &str,
    make: impl Fn(&Party) -> T,
) -> Switched<T> {
    if next == ReplyMode::Reply {
        let drop: HashSet<String> = added.iter().map(|a| norm(a)).collect();
        let keep = |item: &&T| !drop.contains(&norm(address_of(item)));
        return Switched {
            to: lists.to.iter().filter(keep).cloned().collect(),
            cc: lists.cc.iter().filter(keep).cloned().collect(),
            added: Vec::new(),
        };
    }
    let mut present: HashSet<String> = lists
        .to
        .iter()
        .chain(&lists.cc)
        .chain(&lists.bcc)
        .map(|i| norm(address_of(i)))
        .collect();
    let targets = reply_targets(seed, ReplyMode::All, my_emails);
    let mut fresh: Vec<String> = Vec::new();
    let mut take = |parties: &[Party]| {
        let mut out = Vec::new();
        for p in parties {
            let key = norm(&p.address);
            if key.is_empty() || present.contains(&key) {
                continue;
            }
            present.insert(key.clone());
            fresh.push(key);
            out.push(make(p));
        }
        out
    };
    let mut to = lists.to.clone();
    to.extend(take(&targets.to));
    let mut cc = lists.cc.clone();
    cc.extend(take(&targets.cc));
    let mut all_added: Vec<String> = added.iter().map(|a| norm(a)).collect();
    all_added.extend(fresh);
    Switched {
        to,
        cc,
        added: all_added,
    }
}

pub fn drop_reply_to<'a, T: Clone>(
    (to, cc): (&[T], &[T]),
    mode: ReplyMode,
    seed: &ReplySeed,
    my_emails: impl IntoIterator<Item = &'a str> + Clone,
    added: &[String],
    address_of: impl Fn(&T) -> &str,
    make: impl Fn(&Party) -> T,
) -> Dropped<T> {
    let plain = ReplySeed {
        reply_to: Vec::new(),
        ..seed.clone()
    };
    let targets = reply_targets(&plain, mode, my_emails.clone());
    let keep: HashSet<String> = targets
        .to
        .iter()
        .chain(&targets.cc)
        .map(|p| norm(&p.address))
        .collect();
    let drop: HashSet<String> = seed
        .reply_to
        .iter()
        .map(|p| norm(&p.address))
        .filter(|a| !keep.contains(a))
        .collect();
    let strip = |list: &[T]| -> Vec<T> {
        list.iter()
            .filter(|item| !drop.contains(&norm(address_of(item))))
            .cloned()
            .collect()
    };
    let to = strip(to);
    let cc = strip(cc);
    let present: HashSet<String> = to
        .iter()
        .chain(&cc)
        .map(|item| norm(address_of(item)))
        .collect();
    let mut out_to: Vec<T> = targets
        .to
        .iter()
        .filter(|p| !present.contains(&norm(&p.address)))
        .map(&make)
        .collect();
    out_to.extend(to);
    let direct: HashSet<String> = reply_targets(&plain, ReplyMode::Reply, my_emails)
        .to
        .iter()
        .map(|p| norm(&p.address))
        .collect();
    Dropped {
        to: out_to,
        cc,
        added: added
            .iter()
            .filter(|a| !direct.contains(*a) && !drop.contains(*a))
            .cloned()
            .collect(),
        seed: plain,
    }
}

pub fn reply_to_summary(
    reply_to: &[ReplyToParty],
    from_addr: &str,
    folder: Option<&str>,
) -> Option<ReplyToSummary> {
    if folder == Some("spam") || reply_to.is_empty() {
        return None;
    }
    let from = norm(from_addr);
    if reply_to.iter().all(|p| norm(&p.address) == from) {
        return None;
    }
    Some(ReplyToSummary {
        list: reply_to
            .iter()
            .map(|p| p.address.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        offsite: reply_to.iter().any(|p| p.offsite),
    })
}
