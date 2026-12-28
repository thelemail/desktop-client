mod cards;
mod plan;

pub(crate) use cards::open_legal;

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Subscription, Task, Window,
};
use thelemail_core::api::billing::{self as billing_api, PlanCatalog};
use thelemail_core::api::register as register_api;
use thelemail_core::password::{self, Confirmation, Requirements};
use thelemail_core::register::plans::{self, Product, Selection};
use thelemail_core::register::{
    self, Created, HandleCheck, NewAccount, Proofs, RegisterError, Stage, Via,
};
use thelemail_i18n::m;
use thelemail_ui::field::{FieldSize, PasswordField};
use thelemail_ui::state::Latest;
use thelemail_ui::theme::ActiveTokens;
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::gate::gate;
use crate::language;
use crate::nav::navigator;
use crate::router::{AccountPage, AuthPage, Entry, Route, resolve_return_to};
use crate::services::Services;

const CHECK_DELAY: Duration = Duration::from_millis(400);
const RETRY_DELAY: Duration = Duration::from_secs(3);
const DONE_PAUSE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Address,
    Details,
    Plan,
    Payment,
    Working,
    Submitted,
}

impl Step {
    fn view(self) -> &'static str {
        match self {
            Step::Address => "address",
            Step::Details => "details",
            Step::Plan => "plan",
            Step::Payment => "payment",
            Step::Working => "working",
            Step::Submitted => "submitted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    Idle,
    Invalid,
    Checking,
    Taken,
    Available,
    Unknown,
}

pub struct Register {
    entry: Entry,
    step: Step,
    paid: bool,
    selection: Selection,
    domains: Vec<String>,
    domain: Option<String>,
    catalog: Option<PlanCatalog>,
    handle: Entity<InputState>,
    name: Entity<InputState>,
    password: Entity<PasswordField>,
    confirm: Entity<PasswordField>,
    check: Check,
    checked: String,
    suggestions: Vec<String>,
    terms: bool,
    accepted: bool,
    stage: usize,
    ready: bool,
    submitting: bool,
    error: Option<SharedString>,
    session: String,
    proofs: Arc<Proofs>,
    lookup: Latest,
    attempt: Latest,
    cancel: Option<watch::Sender<bool>>,
    _check: Option<Task<()>>,
    _loads: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Register {
    pub fn new(entry: Entry, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle =
            cx.new(|cx| InputState::new(window, cx).placeholder(m::auth_s_handle_placeholder()));
        let name = cx.new(|cx| InputState::new(window, cx));
        let password = cx.new(|cx| {
            PasswordField::new("register-password", window, cx)
                .size(FieldSize::Lg)
                .label(m::common_password())
        });
        let confirm = cx.new(|cx| {
            PasswordField::new("register-confirm", window, cx)
                .size(FieldSize::Lg)
                .label(m::auth_register_confirm_label())
        });
        language::follow(&handle, window, cx, |h, window, cx| {
            h.set_placeholder(m::auth_s_handle_placeholder(), window, cx)
        });
        language::follow(&password, window, cx, |p, _, cx| {
            p.set_label(m::common_password(), cx)
        });
        language::follow(&confirm, window, cx, |p, _, cx| {
            p.set_label(m::auth_register_confirm_label(), cx)
        });
        let mut subscriptions = vec![
            cx.subscribe_in(
                &handle,
                window,
                |this, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let raw = state.read(cx).value().to_string();
                        let clean = register::normalize_handle(&raw);
                        if clean != raw {
                            state.update(cx, |s, cx| s.set_value(clean, window, cx));
                        }
                        this.handle_edited(window, cx);
                    }
                    InputEvent::PressEnter { .. } => this.open_details(window, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &name,
                window,
                |this, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let raw = state.read(cx).value().to_string();
                        if raw.chars().count() > register::MAX_NAME {
                            let cut: String = raw.chars().take(register::MAX_NAME).collect();
                            state.update(cx, |s, cx| s.set_value(cut, window, cx));
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.continue_details(window, cx),
                    _ => {}
                },
            ),
        ];
        for field in [&password, &confirm] {
            let input = field.read(cx).state().clone();
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.password_edited(cx),
                    InputEvent::PressEnter { .. } => this.continue_details(window, cx),
                    _ => {}
                },
            ));
        }
        let mut this = Self {
            entry,
            step: Step::Address,
            paid: false,
            selection: Selection::default(),
            domains: Vec::new(),
            domain: None,
            catalog: None,
            handle,
            name,
            password,
            confirm,
            check: Check::Idle,
            checked: String::new(),
            suggestions: Vec::new(),
            terms: false,
            accepted: false,
            stage: 0,
            ready: false,
            submitting: false,
            error: None,
            session: register::new_signup_session(),
            proofs: Arc::new(Proofs::default()),
            lookup: Latest::new(),
            attempt: Latest::new(),
            cancel: None,
            _check: None,
            _loads: Vec::new(),
            _subscriptions: subscriptions,
        };
        this._loads = vec![this.load_domains(window, cx), this.load_catalog(window, cx)];
        this.handle.update(cx, |s, cx| s.focus(window, cx));
        this
    }

    pub fn entry(&self) -> &Entry {
        &self.entry
    }

    fn load_domains(&self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let core = core.clone();
                let loaded = runtime
                    .spawn(async move { register_api::platform_domains(core.api()).await })
                    .await
                    .ok()
                    .and_then(Result::ok);
                if let Some(domains) = loaded.filter(|d| d.signup().is_some()) {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.domain = domains.signup();
                        this.domains = domains.all();
                        this.handle_edited(window, cx);
                    });
                    return;
                }
                cx.background_executor().timer(RETRY_DELAY).await;
                if this.update(cx, |_, _| ()).is_err() {
                    return;
                }
            }
        })
    }

    fn load_catalog(&self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let core = core.clone();
                let loaded = runtime
                    .spawn(async move { billing_api::plans(core.api()).await })
                    .await
                    .ok()
                    .and_then(Result::ok);
                if let Some(catalog) = loaded.filter(plans::offered) {
                    let _ = this.update(cx, |this, cx| {
                        this.catalog = Some(catalog);
                        cx.notify();
                    });
                    return;
                }
                cx.background_executor().timer(RETRY_DELAY).await;
                if this.update(cx, |_, _| ()).is_err() {
                    return;
                }
            }
        })
    }

    fn handle_value(&self, cx: &App) -> String {
        register::normalize_handle(&self.handle.read(cx).value())
    }

    fn address(&self, cx: &App) -> String {
        format!(
            "{}@{}",
            self.handle_value(cx),
            self.domain.as_deref().unwrap_or_default()
        )
    }

    fn full_name(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn handle_ready(&self) -> bool {
        matches!(self.check, Check::Available | Check::Unknown) && self.domain.is_some()
    }

    fn handle_edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.handle_value(cx);
        if handle == self.checked && self.check != Check::Idle {
            return;
        }
        self.checked.clone_from(&handle);
        self.suggestions.clear();
        let token = self.lookup.begin();
        if handle.is_empty() {
            self.check = Check::Idle;
            self._check = None;
            cx.notify();
            return;
        }
        let valid = register::is_valid_handle(&handle);
        self.check = if valid { Check::Checking } else { Check::Idle };
        cx.notify();
        if self.domain.is_none() && valid {
            return;
        }
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let session = self.session.clone();
        self._check = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(CHECK_DELAY).await;
            if !valid {
                let _ = this.update(cx, |this, cx| {
                    if this.lookup.is_current(token) {
                        this.check = Check::Invalid;
                        cx.notify();
                    }
                });
                return;
            }
            let result = runtime
                .spawn(async move { register::check_handle(&core, &handle, &session).await })
                .await
                .unwrap_or(HandleCheck::Unknown);
            let _ = this.update(cx, |this, cx| {
                if !this.lookup.is_current(token) {
                    return;
                }
                match result {
                    HandleCheck::Available => this.check = Check::Available,
                    HandleCheck::Unknown => this.check = Check::Unknown,
                    HandleCheck::Taken(found) => {
                        this.check = Check::Taken;
                        this.suggestions = found;
                    }
                }
                cx.notify();
            });
        }));
    }

    fn pick_suggestion(&mut self, handle: String, window: &mut Window, cx: &mut Context<Self>) {
        self.handle.update(cx, |s, cx| {
            s.set_value(handle, window, cx);
            s.focus(window, cx);
        });
        self.handle_edited(window, cx);
    }

    fn open_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Address || !self.handle_ready() {
            return;
        }
        self.step = Step::Details;
        self.error = None;
        let address = self.address(cx);
        let runtime = cx.global::<Services>().runtime().clone();
        let core = cx.global::<Services>().core().clone();
        self.proofs.prepare(&runtime, &core, &address);
        self.name.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn change_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        self.step = Step::Address;
        self.error = None;
        self.handle.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn password_value(field: &Entity<PasswordField>, cx: &App) -> Zeroizing<String> {
        Zeroizing::new(field.read(cx).state().read(cx).value().to_string())
    }

    fn password_edited(&mut self, cx: &mut Context<Self>) {
        let password = Self::password_value(&self.password, cx);
        let confirm = Self::password_value(&self.confirm, cx);
        let bad = password::confirmation(&password, &confirm) == Confirmation::Mismatch;
        self.error = None;
        self.confirm.update(cx, |f, cx| f.set_invalid(bad, cx));
        cx.notify();
    }

    fn password_ready(&self, cx: &App) -> bool {
        let password = Self::password_value(&self.password, cx);
        let confirm = Self::password_value(&self.confirm, cx);
        Requirements::of(&password).all_met()
            && password::confirmation(&password, &confirm) == Confirmation::Matches
    }

    fn can_create(&self, cx: &App) -> bool {
        self.handle_ready()
            && register::is_valid_name(&self.full_name(cx))
            && self.password_ready(cx)
            && (self.paid || self.terms)
    }

    fn continue_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Details || self.submitting || !self.can_create(cx) {
            return;
        }
        if self.paid {
            self.step = if self.selection.tier.is_some() {
                Step::Payment
            } else {
                Step::Plan
            };
            cx.notify();
        } else {
            self.create(window, cx);
        }
    }

    fn choose_paid(&mut self, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        self.paid = true;
        self.error = None;
        self.step = Step::Plan;
        cx.notify();
    }

    fn choose_free(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        self.paid = false;
        self.selection = Selection {
            period: self.selection.period,
            ..Selection::default()
        };
        self.error = None;
        self.step = Step::Details;
        self.name.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn back_to_details(&mut self, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        self.step = Step::Details;
        cx.notify();
    }

    fn open_plan(&mut self, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        self.error = None;
        self.step = Step::Plan;
        cx.notify();
    }

    fn open_payment(&mut self, cx: &mut Context<Self>) {
        if self.selection.order().is_some() {
            self.step = Step::Payment;
            cx.notify();
        }
    }

    fn pick_product(&mut self, product: Product, cx: &mut Context<Self>) {
        if self.selection.product != product {
            self.selection.pick_product(product);
            cx.notify();
        }
    }

    fn pick_tier(&mut self, raw: &str, cx: &mut Context<Self>) {
        let code = billing_api::PlanCode::from(raw.to_owned());
        self.selection.pick_tier(code);
        cx.notify();
    }

    fn pick_period(&mut self, period: plans::Period, cx: &mut Context<Self>) {
        self.selection.period = period;
        cx.notify();
    }

    fn set_seats(&mut self, seats: u32, cx: &mut Context<Self>) {
        self.selection.set_seats(seats);
        cx.notify();
    }

    fn pill_total(&self) -> usize {
        if self.paid { 4 } else { 3 }
    }

    fn stop(&mut self) {
        self.attempt.invalidate();
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(true);
        }
    }

    fn clear_passwords(&self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.password, &self.confirm] {
            let state = field.read(cx).state().clone();
            state.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    fn set_fields_disabled(&self, disabled: bool, cx: &mut Context<Self>) {
        for field in [&self.password, &self.confirm] {
            field.update(cx, |f, cx| f.set_disabled(disabled, cx));
        }
    }

    fn pay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Payment || !self.accepted || self.submitting {
            return;
        }
        if self.selection.order().is_none() {
            self.step = Step::Plan;
            cx.notify();
            return;
        }
        self.create(window, cx);
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting || !self.password_ready(cx) || !self.handle_ready() {
            return;
        }
        let order = if self.paid {
            let Some(order) = self.selection.order() else {
                return;
            };
            Some(order)
        } else {
            None
        };
        let account = NewAccount {
            email: self.address(cx),
            full_name: self.full_name(cx),
            password: Self::password_value(&self.password, cx),
            plan: order.as_ref().map(|o| o.plan.clone()),
            remember: false,
        };
        self.submitting = true;
        self.ready = false;
        self.error = None;
        self.stage = 0;
        if !self.paid {
            self.step = Step::Working;
        }
        self.set_fields_disabled(true, cx);
        cx.notify();
        let token = self.attempt.begin();
        let (cancel, cancelled) = watch::channel(false);
        self.cancel = Some(cancel);
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let proofs = self.proofs.clone();
        let session = self.session.clone();
        let (stage_tx, stage_rx) = async_channel::unbounded::<Stage>();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let on_stage = move |stage: Stage| {
                let _ = stage_tx.try_send(stage);
            };
            let result = register::create(
                &core,
                &proofs,
                &account,
                Via::Signup { session: &session },
                cancelled,
                &on_stage,
            )
            .await;
            drop(account);
            let _ = done_tx.send(result).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(stage) = stage_rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    if this.attempt.is_current(token) {
                        this.stage = match stage {
                            Stage::Keys => 0,
                            Stage::Account => 1,
                            Stage::Opening => 2,
                        };
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = done_rx.recv().await else {
                return;
            };
            let signed = this
                .update_in(cx, |this, window, cx| {
                    if !this.attempt.is_current(token) {
                        return None;
                    }
                    this.cancel = None;
                    this.created(result, order.is_some(), window, cx)
                })
                .ok()
                .flatten();
            let Some(signed) = signed else {
                return;
            };
            if order.is_none() {
                cx.background_executor().timer(DONE_PAUSE).await;
            }
            let _ = this.update(cx, |this, cx| {
                if !this.attempt.is_current(token) {
                    return;
                }
                let route = match &order {
                    Some(order) => Route::Account {
                        slot: signed.slot,
                        page: AccountPage::Checkout(Some(order.clone())),
                    },
                    None => resolve_return_to(this.entry.redirect.as_deref(), signed.slot),
                };
                let id = signed.account_id.clone();
                gate(cx).update(cx, |gate, cx| gate.signed_in(&id, cx));
                navigator(cx).update(cx, |nav, cx| nav.reset(route, cx));
            });
        })
        .detach();
    }

    fn created(
        &mut self,
        result: Result<Created, RegisterError>,
        paid: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<thelemail_core::signin::SignedIn> {
        match result {
            Ok(Created::SignedIn(signed)) => {
                self.session = register::new_signup_session();
                if !paid {
                    self.ready = true;
                }
                cx.notify();
                Some(signed)
            }
            Ok(Created::SignIn) => {
                self.session = register::new_signup_session();
                self.submitting = false;
                self.clear_passwords(window, cx);
                self.set_fields_disabled(false, cx);
                self.step = Step::Submitted;
                cx.notify();
                None
            }
            Err(RegisterError::Cancelled) => None,
            Err(err) => {
                tracing::warn!("register: create failed: {err}");
                self.submitting = false;
                self.set_fields_disabled(false, cx);
                self.error = Some(self.message(&err, cx));
                if self.step == Step::Working {
                    self.step = Step::Details;
                }
                cx.notify();
                None
            }
        }
    }

    fn message(&self, err: &RegisterError, cx: &App) -> SharedString {
        match err {
            RegisterError::Busy => m::auth_register_busy_error().into(),
            RegisterError::Paused => m::desktop_policy_keys_paused().into(),
            RegisterError::KeysFailed => m::auth_register_keys_failed().into(),
            RegisterError::AddressTaken => m::auth_s_handle_taken(self.address(cx)).into(),
            RegisterError::Refused(message) if !message.is_empty() => message.clone().into(),
            _ => m::auth_register_failed().into(),
        }
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        self.stop();
        let entry = Entry {
            add_account: self.entry.add_account,
            slot: None,
            redirect: self.entry.redirect.clone(),
        };
        navigator(cx).update(cx, |nav, cx| nav.replace(Route::login(entry), cx));
    }
}

impl Drop for Register {
    fn drop(&mut self) {
        self.stop();
        self.proofs.clear();
    }
}

impl Render for Register {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        self.password
            .update(cx, |p, cx| p.set_label(m::common_password(), cx));
        self.confirm.update(cx, |p, cx| {
            p.set_label(m::auth_register_confirm_label(), cx)
        });
        let page = AuthPage::Register(self.entry.clone());
        let card = match self.step {
            Step::Address => self.address_card(&theme, window, cx),
            Step::Details => self.details_card(&theme, window, cx),
            Step::Plan => self.plan_card(&theme, cx),
            Step::Payment => self.payment_card(&theme, cx),
            Step::Working => self.working_card(&theme, window, cx),
            Step::Submitted => self.submitted_card(&theme, cx),
        };
        crate::auth_shell::shell(&page, theme, cx)
            .view(self.step.view())
            .child(card)
    }
}

pub fn new(entry: Entry, window: &mut Window, cx: &mut App) -> Entity<Register> {
    cx.new(|cx| Register::new(entry, window, cx))
}
