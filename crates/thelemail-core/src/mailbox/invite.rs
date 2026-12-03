use std::collections::HashSet;
use std::sync::Arc;

use jiff::Timestamp;
use thelemail_mime::ical::{self, Attendee, Invite, Partstat, ReplyAnswer};
use thelemail_mime::{CalendarPart, CalendarSource, Party};

pub mod text;

use crate::Core;
use crate::api::messages;
use crate::compose::contacts::own_addresses;
use crate::compose::identities::{
    AccountAddress, SendIdentity, address_by_email, choose_from, identity_options, send_identity_of,
};
use crate::send::{ComposeInput, DispatchOptions, SendError, SendingAccount, dispatch_send};

#[derive(Debug, Clone, PartialEq)]
pub enum RsvpError {
    SignedOut,
    NoUid,
    Send(SendError),
}

pub fn parse_invites(sources: &[CalendarSource]) -> Vec<Invite> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for source in sources {
        match ical::parse(&source.data, source.method.as_deref()) {
            Ok(invite) => {
                let key = (
                    invite.uid.clone(),
                    invite.method.as_str().to_owned(),
                    invite.sequence,
                );
                if seen.insert(key) {
                    out.push(invite);
                }
            }
            Err(err) => tracing::debug!(?err, "calendar part refused"),
        }
    }
    out
}

pub fn my_attendee<'a>(invite: &'a Invite, own: &HashSet<String>) -> Option<&'a Attendee> {
    invite.attendees.iter().find(|a| own.contains(&a.email))
}

pub fn current_answer(
    invite: &Invite,
    server_status: Option<&str>,
    server_uid: Option<&str>,
    mine: Option<&Attendee>,
) -> Option<ReplyAnswer> {
    let saved = server_status
        .and_then(ReplyAnswer::parse)
        .filter(|_| server_uid.is_none_or(|uid| uid == invite.uid));
    saved.or_else(|| match mine?.partstat {
        Partstat::Accepted => Some(ReplyAnswer::Accepted),
        Partstat::Tentative => Some(ReplyAnswer::Tentative),
        Partstat::Declined => Some(ReplyAnswer::Declined),
        Partstat::NeedsAction => None,
    })
}

pub fn reply_identity(
    invite: &Invite,
    profile_email: &str,
    full_name: Option<&str>,
    addresses: &[AccountAddress],
) -> Option<SendIdentity> {
    let own = own_addresses(Some(profile_email), addresses);
    let invited = my_attendee(invite, &own).and_then(|a| {
        address_by_email(addresses, &a.email)
            .filter(|addr| !addr.suspended)
            .map(|addr| send_identity_of(addr, full_name))
    });
    invited.or_else(|| {
        choose_from(&identity_options(addresses, full_name, profile_email), None).identity
    })
}

pub fn rsvp_input(
    invite: &Invite,
    identity: &SendIdentity,
    answer: ReplyAnswer,
    now: Timestamp,
) -> Option<ComposeInput> {
    let organizer = invite.organizer.as_ref()?;
    let attendee_name = Some(identity.name.as_str()).filter(|n| *n != identity.email);
    let ics = ical::build_reply(&invite.reply, &identity.email, attendee_name, answer, now);
    let display = organizer.name.clone().unwrap_or_else(|| {
        organizer
            .email
            .split('@')
            .next()
            .unwrap_or_default()
            .to_owned()
    });
    Some(ComposeInput {
        to: vec![Party::new(display, organizer.email.clone())],
        subject: ical::reply_subject(&invite.reply, answer),
        body: ical::reply_body(&invite.reply, answer),
        calendar: Some(CalendarPart {
            method: "REPLY".to_owned(),
            ics,
        }),
        from_email: Some(identity.email.clone()),
        from_name: Some(identity.name.clone()),
        from_alias_id: identity.alias_id.clone(),
        ..ComposeInput::default()
    })
}

pub async fn send_rsvp(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    invite: &Invite,
    answer: ReplyAnswer,
) -> Result<(), RsvpError> {
    if invite.uid.is_empty() {
        return Err(RsvpError::NoUid);
    }
    let me = core
        .account()
        .profile(account_id)
        .data()
        .cloned()
        .ok_or(RsvpError::SignedOut)?;
    if core.addresses().get(account_id).data().is_none() {
        crate::addresses::load(core, account_id).await;
    }
    let addresses = core
        .addresses()
        .get(account_id)
        .data()
        .cloned()
        .unwrap_or_default();
    let full_name = Some(me.full_name.as_str()).filter(|n| !n.is_empty());
    let identity =
        reply_identity(invite, &me.email, full_name, &addresses).ok_or(RsvpError::SignedOut)?;
    if let Some(input) = rsvp_input(invite, &identity, answer, Timestamp::now()) {
        let account = SendingAccount {
            account_id: account_id.to_owned(),
            email: me.email.clone(),
            full_name: full_name.map(str::to_owned),
        };
        dispatch_send(core, &account, &input, &DispatchOptions::default())
            .await
            .map_err(RsvpError::Send)?;
    }
    if let Err(err) = messages::set_rsvp(
        core.api(),
        account_id,
        message_id,
        answer.as_str(),
        &invite.uid,
    )
    .await
    {
        tracing::warn!(%err, "rsvp sent but not saved");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
