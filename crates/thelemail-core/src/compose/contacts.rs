use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use thelemail_mime::{is_email, parse_address_list};
use thelemail_store::list::{Correspondence, recent_correspondence};

use crate::collections::rules::js_trim;
use crate::compose::identities::AccountAddress;
use crate::{Core, CoreEvent};

pub const PAGE_SIZE: usize = 100;
pub const SUGGESTIONS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipientChip {
    pub name: String,
    pub email: String,
    pub valid: bool,
    pub known: bool,
}

impl RecipientChip {
    pub fn from_contact(c: &Contact) -> Self {
        Self {
            name: c.name.clone(),
            email: c.email.clone(),
            valid: true,
            known: true,
        }
    }

    pub fn from_party(name: Option<&str>, address: &str) -> Self {
        Self {
            name: name.unwrap_or("").to_owned(),
            email: address.to_owned(),
            valid: is_email(address),
            known: true,
        }
    }

    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.email
        } else {
            &self.name
        }
    }
}

struct Seen {
    name: String,
    email: String,
    count: u32,
    last: String,
}

pub fn rank(
    received: &[Correspondence],
    sent: &[Correspondence],
    own: &HashSet<String>,
) -> Vec<Contact> {
    let mut order: Vec<Seen> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut add = |display: &str, address: &str, at: &str| {
        let email = js_trim(address);
        if email.is_empty() {
            return;
        }
        let key = email.to_lowercase();
        if own.contains(&key) {
            return;
        }
        let name = js_trim(display);
        match index.get(&key) {
            Some(&i) => {
                let seen = &mut order[i];
                seen.count += 1;
                if seen.name.is_empty() && !name.is_empty() {
                    seen.name = name.to_owned();
                }
                if at > seen.last.as_str() {
                    seen.last = at.to_owned();
                }
            }
            None => {
                index.insert(key, order.len());
                order.push(Seen {
                    name: name.to_owned(),
                    email: email.to_owned(),
                    count: 1,
                    last: at.to_owned(),
                });
            }
        }
    };
    for m in received {
        add(&m.sender_display, &m.sender_address, &m.stored_at);
    }
    for m in sent {
        let recipients: Vec<String> = serde_json::from_str(&m.recipients_json).unwrap_or_default();
        for r in recipients {
            add("", &r, &m.stored_at);
        }
    }
    order.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| b.last.cmp(&a.last)));
    order
        .into_iter()
        .map(|s| Contact {
            name: if s.name.is_empty() {
                s.email.clone()
            } else {
                s.name
            },
            email: s.email,
        })
        .collect()
}

pub fn suggest(contacts: &[Contact], query: &str, taken: &[RecipientChip]) -> Vec<Contact> {
    let q = js_trim(query).to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let taken: HashSet<String> = taken.iter().map(|c| c.email.to_lowercase()).collect();
    contacts
        .iter()
        .filter(|c| {
            !taken.contains(&c.email.to_lowercase())
                && (c.name.to_lowercase().contains(&q) || c.email.to_lowercase().contains(&q))
        })
        .take(SUGGESTIONS)
        .cloned()
        .collect()
}

pub fn chips_from_input(input: &str, contacts: &[Contact]) -> Vec<RecipientChip> {
    parse_address_list(input)
        .into_iter()
        .map(|m| {
            let key = m.address.to_lowercase();
            if let Some(known) = contacts.iter().find(|c| c.email.to_lowercase() == key) {
                return RecipientChip::from_contact(known);
            }
            let display = if m.name.is_empty() {
                m.address.clone()
            } else {
                m.name
            };
            RecipientChip {
                name: display,
                valid: is_email(&m.address),
                email: m.address,
                known: false,
            }
        })
        .collect()
}

pub fn add_chips(chips: &mut Vec<RecipientChip>, next: Vec<RecipientChip>) -> bool {
    let mut seen: HashSet<String> = chips.iter().map(|c| c.email.to_lowercase()).collect();
    let before = chips.len();
    for chip in next {
        if seen.insert(chip.email.to_lowercase()) {
            chips.push(chip);
        }
    }
    chips.len() != before
}

#[derive(Default)]
pub struct Contacts {
    cells: Mutex<HashMap<String, Arc<Vec<Contact>>>>,
}

impl Contacts {
    pub fn get(&self, account_id: &str) -> Option<Arc<Vec<Contact>>> {
        self.cells
            .lock()
            .expect("contacts")
            .get(account_id)
            .cloned()
    }

    pub fn forget(&self, account_id: &str) {
        self.cells.lock().expect("contacts").remove(account_id);
    }

    pub fn forget_all(&self) {
        self.cells.lock().expect("contacts").clear();
    }
}

pub fn own_addresses(profile_email: Option<&str>, addresses: &[AccountAddress]) -> HashSet<String> {
    profile_email
        .into_iter()
        .map(str::to_lowercase)
        .chain(addresses.iter().map(|a| a.email.to_lowercase()))
        .collect()
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    if core.addresses().get(account_id).data().is_none() {
        crate::addresses::load(core, account_id).await;
    }
    let email = core
        .account()
        .profile(account_id)
        .data()
        .map(|me| me.email.clone());
    let addresses = core
        .addresses()
        .get(account_id)
        .data()
        .cloned()
        .unwrap_or_default();
    let own = own_addresses(email.as_deref(), &addresses);
    let reader = core.clone();
    let id = account_id.to_owned();
    let read = tokio::task::spawn_blocking(move || {
        reader.mirror().with_conn(&id, |conn| {
            let received =
                recent_correspondence(conn, "received", PAGE_SIZE).map_err(|e| e.to_string())?;
            let sent = recent_correspondence(conn, "sent", PAGE_SIZE).map_err(|e| e.to_string())?;
            Ok((received, sent))
        })
    })
    .await;
    let Ok(Ok((received, sent))) = read else {
        return;
    };
    let ranked = Arc::new(rank(&received, &sent, &own));
    core.contacts()
        .cells
        .lock()
        .expect("contacts")
        .insert(account_id.to_owned(), ranked);
    core.emit(CoreEvent::ContactsChanged {
        account_id: account_id.to_owned(),
    });
}

#[cfg(test)]
mod tests;
