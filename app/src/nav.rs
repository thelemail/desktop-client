use std::collections::HashMap;

use gpui_kit::{App, AppContext, Context, Entity, Global};

use crate::router::{AccountPage, History, Route};

pub struct Navigator {
    history: History,
    accounts: Vec<(String, u8)>,
    mail: HashMap<String, Route>,
}

#[derive(Clone)]
pub struct Nav(pub Entity<Navigator>);

impl Global for Nav {}

impl Navigator {
    pub fn current(&self) -> &Route {
        self.history.current()
    }

    pub fn entry(&self) -> u64 {
        self.history.entry()
    }

    pub fn current_slot(&self) -> u8 {
        self.history.current().slot().unwrap_or(0)
    }

    pub fn push(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.history.push(route) {
            self.changed(cx);
        }
    }

    pub fn replace(&mut self, route: Route, cx: &mut Context<Self>) {
        if *self.history.current() != route {
            self.history.replace(route);
            self.changed(cx);
        }
    }

    pub fn reset(&mut self, route: Route, cx: &mut Context<Self>) {
        self.history.reset(route);
        self.changed(cx);
    }

    pub fn open_account_page(&mut self, page: AccountPage, cx: &mut Context<Self>) {
        let slot = self.current_slot();
        self.push(Route::Account { slot, page }, cx);
    }

    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.history.back() {
            self.changed(cx);
        }
    }

    pub fn forward(&mut self, cx: &mut Context<Self>) {
        if self.history.forward() {
            self.changed(cx);
        }
    }

    pub fn set_accounts(&mut self, accounts: Vec<(String, u8)>) {
        self.mail.retain(|id, route| {
            accounts
                .iter()
                .any(|(a, s)| a == id && route.slot() == Some(*s))
        });
        self.accounts = accounts;
    }

    pub fn mail_route(&self, slot: u8) -> Route {
        self.account_at(slot)
            .and_then(|id| self.mail.get(id))
            .filter(|route| route.slot() == Some(slot))
            .cloned()
            .unwrap_or_else(|| Route::inbox(slot))
    }

    fn account_at(&self, slot: u8) -> Option<&String> {
        self.accounts
            .iter()
            .find(|(_, s)| *s == slot)
            .map(|(id, _)| id)
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if let Route::Account {
            slot,
            page: AccountPage::Mail { .. },
        } = self.history.current()
            && let Some(id) = self.account_at(*slot).cloned()
        {
            self.mail.insert(id, self.history.current().clone());
        }
        cx.notify();
    }
}

pub fn init(start: Route, cx: &mut App) -> Entity<Navigator> {
    let nav = cx.new(|_| Navigator {
        history: History::new(start),
        accounts: Vec::new(),
        mail: HashMap::new(),
    });
    cx.set_global(Nav(nav.clone()));
    nav
}

pub fn navigator(cx: &App) -> Entity<Navigator> {
    cx.global::<Nav>().0.clone()
}
