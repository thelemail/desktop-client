use std::collections::HashSet;
use std::future::Future;
use std::time::Instant;

use gpui_kit::{App, AppContext, Context, Entity, Global, Subscription, Task};
use thelemail_core::guard::{self, Outcome};
use thelemail_core::notify::NotificationTarget;
use thelemail_core::{CoreEvent, boot};
use thelemail_keystore::Broadcast;
use thelemail_ui::overlay::Transition;
use thelemail_ui::state::Latest;

use crate::bridge::{Hub, HubEvent};
use crate::nav::{Navigator, navigator};
use crate::router::{AuthPage, Entry, Route, resolve_return_to};
use crate::services::Services;
use crate::slot::SlotServices;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Checking,
    Open,
}

pub struct Gate {
    phase: Phase,
    booted: bool,
    unlocked: bool,
    active: Option<String>,
    checked: HashSet<String>,
    checking: Option<String>,
    latest: Latest,
    services: Option<SlotServices>,
    scope_prompt: Option<String>,
    transition: Option<Transition>,
    started_at: Instant,
    _check: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone)]
pub struct GateHandle(pub Entity<Gate>);

impl Global for GateHandle {}

pub fn init(cx: &mut App) -> Entity<Gate> {
    let nav = navigator(cx);
    let hub = cx.global::<Hub>().0.clone();
    let gate = cx.new(|cx| Gate {
        phase: if is_debug(nav.read(cx).current()) {
            Phase::Open
        } else {
            Phase::Starting
        },
        booted: false,
        unlocked: false,
        active: None,
        checked: HashSet::new(),
        checking: None,
        latest: Latest::new(),
        services: None,
        scope_prompt: None,
        transition: None,
        started_at: Instant::now(),
        _check: None,
        _subscriptions: vec![
            cx.observe(&nav, |gate: &mut Gate, _, cx| gate.evaluate(cx)),
            cx.subscribe(&hub, |gate: &mut Gate, _, event, cx| {
                gate.on_event(event, cx)
            }),
        ],
    });
    cx.set_global(GateHandle(gate.clone()));
    gate
}

pub fn gate(cx: &App) -> Entity<Gate> {
    cx.global::<GateHandle>().0.clone()
}

pub fn start(cx: &mut App) {
    let gate = gate(cx);
    gate.update(cx, |gate, cx| gate.begin(cx));
}

pub fn open_notification(target: &NotificationTarget, cx: &mut App) {
    let gate = gate(cx);
    gate.update(cx, |gate, cx| gate.open_target(target, cx));
}

fn is_debug(route: &Route) -> bool {
    #[cfg(debug_assertions)]
    {
        matches!(route, Route::Debug(_))
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = route;
        false
    }
}

fn on_core<T, F>(
    cx: &mut Context<Gate>,
    work: F,
    apply: impl FnOnce(&mut Gate, T, &mut Context<Gate>) + 'static,
) -> Task<()>
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let (tx, rx) = async_channel::bounded(1);
    cx.global::<Services>().runtime().spawn(async move {
        let _ = tx.send(work.await).await;
    });
    cx.spawn(async move |this, cx| {
        let Ok(value) = rx.recv().await else {
            return;
        };
        let _ = this.update(cx, |gate, cx| apply(gate, value, cx));
    })
}

impl Gate {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn scope_prompt(&self) -> Option<&str> {
        self.scope_prompt.as_deref()
    }

    pub fn transition(&self) -> Option<Transition> {
        self.transition.clone()
    }

    pub fn scope_chosen(&mut self, account_id: &str, cx: &mut Context<Self>) {
        if self.scope_prompt.as_deref() == Some(account_id) {
            self.scope_prompt = None;
            cx.notify();
        }
    }

    pub fn signed_in(&mut self, account_id: &str, cx: &mut Context<Self>) {
        self.checked.remove(account_id);
        self.publish_accounts(cx);
    }

    fn core(cx: &App) -> std::sync::Arc<thelemail_core::Core> {
        cx.global::<Services>().core().clone()
    }

    fn nav(cx: &App) -> Entity<Navigator> {
        navigator(cx)
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.booted = true;
        let core = Self::core(cx);
        let start = boot::start(&core);
        self.publish_accounts(cx);
        let nav = Self::nav(cx);
        let current = nav.read(cx).current().clone();
        if current == Route::chooser() {
            let first = match start.accounts.as_slice() {
                [] => Route::login(Entry::default()),
                [only] => resolve_return_to(None, only.slot),
                _ => Route::chooser(),
            };
            nav.update(cx, |nav, cx| nav.reset(first, cx));
        }
        tracing::info!(
            "gate: routed {} account(s) in {} ms, remembered {}",
            start.accounts.len(),
            self.started_at.elapsed().as_millis(),
            start.remembered
        );
        self.evaluate(cx);
        let running = core.clone();
        on_core(
            cx,
            async move { boot::run(&running).await },
            |gate, _, cx| {
                gate.unlocked = true;
                gate.publish_accounts(cx);
                tracing::info!(
                    "gate: accounts ready in {} ms",
                    gate.started_at.elapsed().as_millis()
                );
                gate.evaluate(cx);
            },
        )
        .detach();
    }

    fn publish_accounts(&self, cx: &mut Context<Self>) {
        let accounts: Vec<(String, u8)> = Self::core(cx)
            .accounts()
            .list()
            .into_iter()
            .map(|r| (r.account_id, r.slot))
            .collect();
        Self::nav(cx).update(cx, |nav, _| nav.set_accounts(accounts));
    }

    fn set_phase(&mut self, phase: Phase, cx: &mut Context<Self>) {
        if self.phase != phase {
            self.phase = phase;
            cx.notify();
        }
    }

    fn redirect(&mut self, route: Route, cx: &mut Context<Self>) {
        Self::nav(cx).update(cx, |nav, cx| nav.replace(route, cx));
    }

    fn evaluate(&mut self, cx: &mut Context<Self>) {
        if !self.booted {
            return;
        }
        let route = Self::nav(cx).read(cx).current().clone();
        let core = Self::core(cx);
        match &route {
            Route::Auth(AuthPage::Chooser { redirect }) => {
                let accounts = core.accounts().list();
                match accounts.as_slice() {
                    [] => self.redirect(
                        Route::login(Entry {
                            redirect: redirect.clone(),
                            ..Entry::default()
                        }),
                        cx,
                    ),
                    [only] => self.redirect(resolve_return_to(redirect.as_deref(), only.slot), cx),
                    _ => self.open(cx),
                }
            }
            Route::Account { slot, .. } => self.guard(*slot, &route, cx),
            _ => self.open(cx),
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        self.transition = None;
        self.set_phase(Phase::Open, cx);
    }

    fn guard(&mut self, slot: u8, route: &Route, cx: &mut Context<Self>) {
        let core = Self::core(cx);
        let want = route.path();
        let Some(record) = core.accounts().by_slot(slot) else {
            let next = if core.accounts().is_empty() {
                Route::login(Entry {
                    redirect: Some(want),
                    ..Entry::default()
                })
            } else {
                Route::Auth(AuthPage::Chooser {
                    redirect: Some(want),
                })
            };
            self.redirect(next, cx);
            return;
        };
        let id = record.account_id.clone();
        if self.active.as_deref() != Some(id.as_str()) {
            self.leave(cx);
            core.accounts().activate(&id);
            self.active = Some(id.clone());
        }
        if let Some(verdict) = &record.verdict {
            let target = guard::decide(verdict, slot, &route.pathname(), &route.search());
            if let Some(next) = target.as_deref().and_then(Route::parse) {
                self.redirect(next, cx);
                return;
            }
            self.open(cx);
        } else {
            self.set_phase(Phase::Checking, cx);
        }
        if self.unlocked && !self.checked.contains(&id) && self.checking.as_deref() != Some(&id) {
            self.check(id, slot, cx);
        }
    }

    fn check(&mut self, account_id: String, slot: u8, cx: &mut Context<Self>) {
        let token = self.latest.begin();
        self.checking = Some(account_id.clone());
        let core = Self::core(cx);
        let id = account_id.clone();
        self._check = Some(on_core(
            cx,
            async move { guard::check(&core, &id).await },
            move |gate, outcome, cx| {
                if !gate.latest.is_current(token) {
                    return;
                }
                gate.checking = None;
                gate.checked(account_id, slot, outcome, cx);
            },
        ));
    }

    fn checked(&mut self, account_id: String, slot: u8, outcome: Outcome, cx: &mut Context<Self>) {
        let route = Self::nav(cx).read(cx).current().clone();
        let here = route.slot() == Some(slot) && self.active.as_deref() == Some(&account_id);
        let want = route.path();
        match outcome {
            Outcome::Ready(_) => {
                self.checked.insert(account_id.clone());
                if here {
                    self.enter(&account_id, cx);
                    self.evaluate(cx);
                }
            }
            Outcome::SignIn if here => {
                self.redirect(Route::login(Entry::for_slot(slot, Some(want))), cx);
            }
            Outcome::Forgotten => {
                self.publish_accounts(cx);
                if here {
                    self.redirect(Route::login(Entry::add_account(Some(want))), cx);
                }
            }
            Outcome::Unreachable if here => self.open(cx),
            _ => {}
        }
    }

    fn enter(&mut self, account_id: &str, cx: &mut Context<Self>) {
        if self
            .services
            .as_ref()
            .is_some_and(|s| s.account_id() == account_id)
        {
            return;
        }
        let services = SlotServices::start(account_id, cx);
        let mut opened = services.mirror_opened();
        self.services = Some(services);
        let core = Self::core(cx);
        let id = account_id.to_string();
        on_core(
            cx,
            async move {
                let open = opened
                    .wait_for(Option::is_some)
                    .await
                    .map(|v| *v == Some(true))
                    .unwrap_or(false);
                if !open {
                    return Ok((id, false));
                }
                let core2 = core.clone();
                let lookup = id.clone();
                tokio::task::spawn_blocking(move || core2.mirror().date_floor(&lookup))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r)
                    .map(|floor| (id, floor.is_none()))
            },
            |gate, asked, cx| match asked {
                Ok((id, true)) if gate.active.as_deref() == Some(id.as_str()) => {
                    gate.scope_prompt = Some(id);
                    cx.notify();
                }
                Ok(_) => {}
                Err(err) => tracing::warn!("gate: reading the offline scope failed: {err}"),
            },
        )
        .detach();
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        if let Some(services) = self.services.take() {
            services.stop(cx);
        }
        self.scope_prompt = None;
        self.checking = None;
        self.latest.invalidate();
    }

    fn open_target(&mut self, target: &NotificationTarget, cx: &mut Context<Self>) {
        let core = Self::core(cx);
        let Some(record) = core.accounts().by_id(&target.account_id) else {
            return;
        };
        let Some(route) =
            Route::for_notification(target, &[(record.account_id.clone(), record.slot)])
        else {
            return;
        };
        if self.active.as_deref() != Some(record.account_id.as_str()) && self.active.is_some() {
            self.transition = Some(Transition::switch(record.email.clone()));
            cx.notify();
        }
        Self::nav(cx).update(cx, |nav, cx| nav.push(route, cx));
    }

    fn on_event(&mut self, event: &HubEvent, cx: &mut Context<Self>) {
        let HubEvent::Core(event) = event else {
            return;
        };
        let active = self.active.clone();
        let is_active = |id: &str| active.as_deref() == Some(id);
        match event {
            CoreEvent::ProfileChanged { account_id } | CoreEvent::BillingChanged { account_id }
                if is_active(account_id) && self.checked.contains(account_id) =>
            {
                self.checked.remove(account_id);
                self.evaluate(cx);
            }
            CoreEvent::SessionLost { account_id } if is_active(account_id) => {
                self.checked.remove(account_id);
                let route = Self::nav(cx).read(cx).current().clone();
                if let Some(slot) = route.slot() {
                    self.redirect(Route::login(Entry::for_slot(slot, Some(route.path()))), cx);
                }
            }
            CoreEvent::Keystore(Broadcast::Cleared { account_id }) => {
                self.checked.remove(account_id);
                self.publish_accounts(cx);
                if is_active(account_id) {
                    self.leave(cx);
                    self.active = None;
                    let core = Self::core(cx);
                    let next = core
                        .accounts()
                        .list()
                        .into_iter()
                        .find(|r| r.account_id != *account_id)
                        .map(|r| Route::inbox(r.slot))
                        .unwrap_or_else(|| Route::login(Entry::default()));
                    Self::nav(cx).update(cx, |nav, cx| nav.reset(next, cx));
                }
            }
            CoreEvent::Keystore(Broadcast::ClearedAll) => {
                self.checked.clear();
                self.leave(cx);
                self.active = None;
                self.publish_accounts(cx);
                Self::nav(cx).update(cx, |nav, cx| nav.reset(Route::login(Entry::default()), cx));
            }
            _ => {}
        }
    }
}
