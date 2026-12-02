use std::sync::Arc;
use std::time::Duration;

use thelemail_i18n::m;
use tokio_util::sync::CancellationToken;

use crate::Core;
use crate::api::addresses::AliasMember;
use crate::api::messages::{self, ReplyPresenceEntry};
use crate::realtime::{Entity, Hint};

pub const HEARTBEAT: Duration = Duration::from_secs(20);
const EXPIRY_SLACK_MS: i64 = 250;
const MIN_RECHECK_MS: i64 = 1_000;

pub fn recheck_after(entries: &[ReplyPresenceEntry], now_ms: i64) -> Option<Duration> {
    let next = entries
        .iter()
        .map(|e| {
            e.expires_at
                .parse::<jiff::Timestamp>()
                .map_or(now_ms, |t| t.as_millisecond())
        })
        .min()?;
    let wait = (next - now_ms + EXPIRY_SLACK_MS).max(MIN_RECHECK_MS);
    Some(Duration::from_millis(wait as u64))
}

pub fn hint_matches(hint: &Hint, message_id: &str, thread_id: Option<&str>) -> bool {
    if hint.kind.entity != Entity::ReplyPresence {
        return false;
    }
    let same_thread = match (hint.thread_id.as_deref(), thread_id) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    same_thread || hint.id.as_deref() == Some(message_id)
}

pub fn member_name(member: &AliasMember) -> String {
    let name = member.full_name.trim();
    if name.is_empty() {
        member.email.clone()
    } else {
        name.to_owned()
    }
}

pub fn replying_line(
    entries: &[ReplyPresenceEntry],
    member: impl Fn(&ReplyPresenceEntry) -> Option<AliasMember>,
) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    let names: Vec<String> = entries
        .iter()
        .filter_map(|e| member(e).map(|m| member_name(&m)))
        .collect();
    Some(match names.as_slice() {
        [] => m::mail_reply_presence_someone().to_owned(),
        [one] => m::mail_reply_presence_one(one),
        _ => m::mail_reply_presence_many(names.join(", ")),
    })
}

pub fn line_for(core: &Core, account_id: &str, entries: &[ReplyPresenceEntry]) -> Option<String> {
    replying_line(entries, |e| {
        core.addresses()
            .alias_member(account_id, &e.alias_id, &e.account_id)
    })
}

pub async fn fetch(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
) -> Vec<ReplyPresenceEntry> {
    messages::reply_presence(core.api(), account_id, message_id)
        .await
        .map(|p| p.replying)
        .unwrap_or_default()
}

pub struct Announcement {
    stop: CancellationToken,
}

impl Drop for Announcement {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

pub fn announce(core: &Arc<Core>, account_id: &str, message_id: &str) -> Announcement {
    let stop = CancellationToken::new();
    let token = stop.clone();
    let core = core.clone();
    let account = account_id.to_owned();
    let id = message_id.to_owned();
    tokio::spawn(async move {
        let mut announced = false;
        loop {
            match messages::start_reply_presence(core.api(), &account, &id).await {
                Ok(_) => announced = true,
                Err(err) if matches!(err.status(), Some(400 | 404)) => return,
                Err(_) => {}
            }
            tokio::select! {
                _ = token.cancelled() => break,
                _ = tokio::time::sleep(HEARTBEAT) => {}
            }
        }
        if announced
            && let Err(err) = messages::stop_reply_presence(core.api(), &account, &id).await
        {
            tracing::debug!("presence: stop not sent: {err}");
        }
    });
    Announcement { stop }
}

#[cfg(test)]
mod tests;
