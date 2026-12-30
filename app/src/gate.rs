use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::time::{Duration, Instant};

use gpui_kit::{App, AppContext, Context, Entity, Global, Subscription, Task};
use thelemail_core::guard::{self, Outcome};
use thelemail_core::notify::NotificationTarget;
use thelemail_core::{CoreEvent, boot, keystore, session};
use thelemail_keystore::Broadcast;
use thelemail_ui::overlay::Transition;
use thelemail_ui::state::Latest;

use crate::bridge::{self, Hub, HubEvent};
use crate::nav::{Navigator, navigator};
use crate::router::{AuthPage, Entry, Route, resolve_return_to};
use crate::services::Services;
use crate::slot::SlotServices;

const SLOW_CHECK: Duration = Duration::from_secs(10);

fn is_slow(phase: Phase, elapsed: Duration) -> bool {
    phase == Phase::Checking && elapsed >= SLOW_CHECK
}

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
    deleted: HashSet<String>,
    checking: Option<String>,
    latest: Latest,
    services: HashMap<String, SlotServices>,
    scope_prompt: Option<String>,
    scope_asked: Option<String>,
    transition: Option<Transition>,
    switch: Option<Switch>,
    opened: Option<NotificationTarget>,
    linked: Option<Route>,
    head_refused: Option<String>,
    started_at: Instant,
    phase_since: Instant,
    _check: Option<Task<()>>,
    _slow: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    pub serial: u64,
    pub kind: &'static str,
    pub to: Option<String>,
    pub at: Instant,
    pub arrived: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    Here,
    Switch,
    Wait,
}

fn opening(active: Option<&str>, target: &str, switching: bool) -> Opening {
    match active {
        Some(active) if active != target && switching => Opening::Wait,
        Some(active) if active != target => Opening::Switch,
        _ => Opening::Here,
    }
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
        deleted: HashSet::new(),
        checking: None,
        latest: Latest::new(),
        services: HashMap::new(),
        scope_prompt: None,
        scope_asked: None,
        transition: None,
        switch: None,
        opened: None,
        linked: None,
        head_refused: None,
        started_at: Instant::now(),
        phase_since: Instant::now(),
        _check: None,
        _slow: None,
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

pub fn open_link(route: Route, cx: &mut App) {
    let gate = gate(cx);
    gate.update(cx, |gate, cx| gate.open_route(route, cx));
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
    pub fn head_refused(&self) -> Option<&str> {
        self.head_refused.as_deref()
    }

    pub fn dismiss_refusal(&mut self, cx: &mut Context<Self>) {
        self.head_refused = None;
        cx.notify();
    }

    pub fn sign_in_again(&mut self, cx: &mut Context<Self>) {
        let Some(account_id) = self.head_refused.take() else {
            return;
        };
        let entry = Self::core(cx)
            .accounts()
            .recent()
            .into_iter()
            .find(|r| r.account_id == account_id)
            .map(|r| Entry::for_slot(r.slot, None))
            .unwrap_or_default();
        self.redirect(Route::login(entry), cx);
        cx.notify();
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn slow(&self) -> bool {
        is_slow(self.phase, self.phase_since.elapsed())
    }

    pub fn scope_prompt(&self) -> Option<&str> {
        self.scope_prompt.as_deref()
    }

    pub fn transition(&self) -> Option<Transition> {
        self.transition.clone()
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn mirror_opened(
        &self,
        account_id: &str,
    ) -> Option<tokio::sync::watch::Receiver<Option<bool>>> {
        self.services
            .get(account_id)
            .map(SlotServices::mirror_opened)
    }

    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    pub fn switch(&self) -> Option<&Switch> {
        self.switch.as_ref()
    }

    pub fn switch_to(&mut self, account_id: &str, cx: &mut Context<Self>) {
        if self.active.as_deref() == Some(account_id) || self.transition.is_some() {
            return;
        }
        if crate::leave::pending(cx) {
            let id = account_id.to_string();
            crate::leave::request(cx, move |cx| {
                gate(cx).update(cx, |gate, cx| gate.switch_now(&id, cx))
            });
            return;
        }
        self.switch_now(account_id, cx);
    }

    fn switch_now(&mut self, account_id: &str, cx: &mut Context<Self>) {
        self.switch_into(account_id, None, cx);
    }

    fn switch_into(&mut self, account_id: &str, route: Option<Route>, cx: &mut Context<Self>) {
        if self.active.as_deref() == Some(account_id) || self.transition.is_some() {
            return;
        }
        let core = Self::core(cx);
        let Some(record) = core.accounts().by_id(account_id) else {
            return;
        };
        self.mark("switch", Some(account_id.to_string()));
        self.transition = Some(Transition::switch(record.email.clone()));
        cx.notify();
        let nav = Self::nav(cx);
        let route = route.unwrap_or_else(|| nav.read(cx).mail_route(record.slot));
        nav.update(cx, |nav, cx| nav.push(route, cx));
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        if crate::leave::pending(cx) {
            crate::leave::request(cx, |cx| {
                gate(cx).update(cx, |gate, cx| gate.sign_out_now(cx))
            });
            return;
        }
        self.sign_out_now(cx);
    }

    fn sign_out_now(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active.clone() else {
            return;
        };
        if self.transition.is_some() {
            return;
        }
        let core = Self::core(cx);
        let next = core
            .accounts()
            .recent()
            .into_iter()
            .find(|r| r.account_id != id)
            .map(|r| r.account_id);
        self.mark("sign out", next);
        self.transition = Some(Transition::sign_out());
        cx.notify();
        on_core(
            cx,
            async move { session::sign_out(&core, &id).await },
            |gate, result, cx| gate.signed_out(result, cx),
        )
        .detach();
    }

    pub fn hold_deleted(&mut self, account_id: &str, cx: &mut Context<Self>) {
        self.deleted.insert(account_id.to_owned());
        self.stop_services(account_id, cx);
    }

    pub fn sign_out_all(&mut self, cx: &mut Context<Self>) {
        if crate::leave::pending(cx) {
            crate::leave::request(cx, |cx| {
                gate(cx).update(cx, |gate, cx| gate.sign_out_all_now(cx))
            });
            return;
        }
        self.sign_out_all_now(cx);
    }

    fn sign_out_all_now(&mut self, cx: &mut Context<Self>) {
        if self.transition.is_some() {
            return;
        }
        let core = Self::core(cx);
        self.mark("sign out of all", None);
        self.transition = Some(Transition::sign_out());
        cx.notify();
        on_core(
            cx,
            async move { session::sign_out_all(&core).await },
            |gate, result, cx| gate.signed_out(result, cx),
        )
        .detach();
    }

    fn signed_out(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        if let Err(err) = result {
            tracing::warn!("gate: signing out left something behind: {err}");
        }
        self.publish_accounts(cx);
        self.evaluate(cx);
    }

    fn mark(&mut self, kind: &'static str, to: Option<String>) {
        let serial = self.switch.as_ref().map_or(1, |s| s.serial + 1);
        self.switch = Some(Switch {
            serial,
            kind,
            to,
            at: Instant::now(),
            arrived: false,
        });
    }

    fn arrive(&mut self) {
        if let Some(switch) = self.switch.as_mut()
            && !switch.arrived
            && switch.to.as_deref() == self.active.as_deref()
        {
            switch.arrived = true;
        }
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
        let core = Self::core(cx);
        let account = account_id.to_owned();
        cx.global::<Services>().runtime().spawn(async move {
            let outcome = thelemail_core::postquantum::activate(&core, &account).await;
            tracing::info!(?outcome, "post-quantum key after sign-in");
        });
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
        if let Some(target) = self.opened.take() {
            self.open_target(&target, cx);
        }
        if let Some(route) = self.linked.take() {
            self.open_route(route, cx);
        }
        let running = core.clone();
        on_core(
            cx,
            async move {
                boot::run(&running).await;
                let status = tokio::task::spawn_blocking(move || {
                    let ids: Vec<String> = keystore::status(&running)
                        .accounts
                        .into_iter()
                        .filter(|a| a.unlocked && !running.auth().is_lost(&a.account_id))
                        .map(|a| a.account_id)
                        .collect();
                    ids
                })
                .await;
                status.unwrap_or_default()
            },
            |gate, unlocked, cx| {
                gate.unlocked = true;
                gate.run_background(unlocked, cx);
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
            self.phase_since = Instant::now();
            self._slow = (phase == Phase::Checking).then(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SLOW_CHECK).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
            });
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
        if self.transition.is_some() {
            self.arrive();
            self.transition = None;
            cx.notify();
        }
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
            if let Some(previous) = self.active.take() {
                bridge::invalidate(cx, &previous);
            }
            self.leave();
            core.accounts().activate(&id);
            self.active = Some(id.clone());
        }
        if let Some(mut verdict) = record.verdict {
            if verdict.recovery_enabled == Some(false) && core.accounts().recovery_deferred(&id) {
                verdict.recovery_enabled = None;
            }
            let target = guard::decide(&verdict, slot, &route.pathname(), &route.search());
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
        if self.deleted.contains(&account_id) {
            return;
        }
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

    fn run_services(&mut self, account_id: &str, cx: &mut Context<Self>) {
        if !self.services.contains_key(account_id) {
            let services = SlotServices::start(account_id, cx);
            self.services.insert(account_id.to_string(), services);
            cx.notify();
        }
    }

    fn stop_services(&mut self, account_id: &str, cx: &mut Context<Self>) {
        if let Some(services) = self.services.remove(account_id) {
            services.stop(cx);
        }
    }

    fn stop_all_services(&mut self, cx: &mut Context<Self>) {
        for (_, services) in self.services.drain() {
            services.stop(cx);
        }
    }

    fn run_background(&mut self, unlocked: Vec<String>, cx: &mut Context<Self>) {
        for id in unlocked {
            self.run_services(&id, cx);
        }
        tracing::info!("gate: {} account(s) syncing", self.services.len());
    }

    fn enter(&mut self, account_id: &str, cx: &mut Context<Self>) {
        if self.scope_checked(account_id) {
            return;
        }
        self.run_services(account_id, cx);
        let Some(mut opened) = self
            .services
            .get(account_id)
            .map(SlotServices::mirror_opened)
        else {
            return;
        };
        self.scope_asked = Some(account_id.to_string());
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

    fn scope_checked(&self, account_id: &str) -> bool {
        self.scope_asked.as_deref() == Some(account_id)
    }

    fn leave(&mut self) {
        self.scope_prompt = None;
        self.scope_asked = None;
        self.checking = None;
        self.latest.invalidate();
    }

    fn open_route(&mut self, route: Route, cx: &mut Context<Self>) {
        if !self.booted {
            self.linked = Some(route);
            return;
        }
        crate::leave::request(cx, move |cx| {
            navigator(cx).update(cx, |nav, cx| nav.push(route, cx));
        });
    }

    fn open_target(&mut self, target: &NotificationTarget, cx: &mut Context<Self>) {
        if !self.booted {
            self.opened = Some(target.clone());
            return;
        }
        let core = Self::core(cx);
        let Some(record) = core.accounts().by_id(&target.account_id) else {
            return;
        };
        let Some(route) =
            Route::for_notification(target, &[(record.account_id.clone(), record.slot)])
        else {
            return;
        };
        match opening(
            self.active.as_deref(),
            &record.account_id,
            self.transition.is_some(),
        ) {
            Opening::Here => Self::nav(cx).update(cx, |nav, cx| nav.push(route, cx)),
            Opening::Wait => {}
            Opening::Switch if crate::leave::pending(cx) => {
                let id = record.account_id.clone();
                crate::leave::request(cx, move |cx| {
                    gate(cx).update(cx, |gate, cx| gate.switch_into(&id, Some(route), cx))
                });
            }
            Opening::Switch => self.switch_into(&record.account_id, Some(route), cx),
        }
    }

    fn on_event(&mut self, event: &HubEvent, cx: &mut Context<Self>) {
        let HubEvent::Core(event) = event else {
            return;
        };
        let active = self.active.clone();
        let is_active = |id: &str| active.as_deref() == Some(id);
        match event {
            CoreEvent::ProfileChanged { account_id } | CoreEvent::BillingChanged { account_id }
                if is_active(account_id)
                    && self.checked.contains(account_id)
                    && !self.deleted.contains(account_id) =>
            {
                self.checked.remove(account_id);
                self.evaluate(cx);
            }
            CoreEvent::SessionLost { account_id } => {
                self.stop_services(account_id, cx);
                if !is_active(account_id) || self.deleted.contains(account_id) {
                    return;
                }
                self.checked.remove(account_id);
                let route = Self::nav(cx).read(cx).current().clone();
                if let Some(slot) = route.slot() {
                    self.redirect(Route::login(Entry::for_slot(slot, Some(route.path()))), cx);
                }
            }
            CoreEvent::AccountHeadRefused { account_id } => {
                self.head_refused = Some(account_id.clone());
                cx.notify();
            }
            CoreEvent::Keystore(Broadcast::Locked { account_id }) => {
                self.stop_services(account_id, cx);
            }
            CoreEvent::Keystore(Broadcast::Cleared { account_id }) => {
                self.checked.remove(account_id);
                self.deleted.remove(account_id);
                self.stop_services(account_id, cx);
                self.publish_accounts(cx);
                if is_active(account_id) {
                    self.leave();
                    self.active = None;
                    let core = Self::core(cx);
                    let nav = Self::nav(cx);
                    let next = core
                        .accounts()
                        .recent()
                        .into_iter()
                        .find(|r| r.account_id != *account_id)
                        .map(|r| nav.read(cx).mail_route(r.slot))
                        .unwrap_or_else(|| Route::login(Entry::default()));
                    nav.update(cx, |nav, cx| nav.reset(next, cx));
                }
            }
            CoreEvent::Keystore(Broadcast::ClearedAll) => {
                self.checked.clear();
                self.stop_all_services(cx);
                self.leave();
                self.active = None;
                self.publish_accounts(cx);
                Self::nav(cx).update(cx, |nav, cx| nav.reset(Route::login(Entry::default()), cx));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f";
    const B: &str = "0a0a0a0a-0a0a-4a0a-8a0a-0a0a0a0a0a0a";

    #[test]
    fn a_notification_for_the_open_account_opens_in_place() {
        assert_eq!(opening(Some(A), A, false), Opening::Here);
        assert_eq!(opening(Some(A), A, true), Opening::Here);
    }

    #[test]
    fn a_notification_for_another_account_switches_to_it() {
        assert_eq!(opening(Some(A), B, false), Opening::Switch);
    }

    #[test]
    fn a_notification_during_a_switch_never_starts_a_second_one() {
        assert_eq!(opening(Some(A), B, true), Opening::Wait);
    }

    #[test]
    fn with_no_account_open_the_route_decides() {
        assert_eq!(opening(None, B, false), Opening::Here);
    }

    #[test]
    fn only_a_server_check_past_ten_seconds_is_slow() {
        let ten = Duration::from_secs(10);
        assert!(!is_slow(Phase::Checking, ten - Duration::from_millis(1)));
        assert!(is_slow(Phase::Checking, ten));
        assert!(!is_slow(Phase::Starting, ten * 6));
        assert!(!is_slow(Phase::Open, ten * 6));
    }
}
