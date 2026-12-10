use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Subscription, Task, Text, Window, div,
};
use thelemail_core::api::ApiError;
use thelemail_core::api::billing::{self, PlanCode, Subscription as Plan};
use thelemail_core::register::checkout;
use thelemail_core::register::plans::{Order, tier_name};
use thelemail_i18n::m;
use thelemail_ui::auth::{AuthCard, DoneMark, HandoffCard};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::feedback::{Note, Status, Tone};
use thelemail_ui::icons::IconName;
use thelemail_ui::rich::Spans;
use thelemail_ui::spinner::Spinner;
use thelemail_ui::state::Latest;
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use crate::nav::navigator;
use crate::router::{AccountPage, LifecyclePage, Route};
use crate::services::Services;

const APP_HOST: &str = "Thelemail";
const SPINNER: f32 = 36.0;

fn account_id(slot: u8, cx: &App) -> Option<String> {
    cx.global::<Services>()
        .core()
        .accounts()
        .by_slot(slot)
        .map(|record| record.account_id)
}

pub struct Checkout {
    slot: u8,
    order: Option<Order>,
    failed: bool,
    attempt: Latest,
    _task: Option<Task<()>>,
}

impl Checkout {
    pub fn new(
        slot: u8,
        order: Option<Order>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            slot,
            order,
            failed: false,
            attempt: Latest::new(),
            _task: None,
        };
        this.start(window, cx);
        this
    }

    pub fn is_for(&self, slot: u8, order: &Option<Order>) -> bool {
        self.slot == slot && &self.order == order
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slot = self.slot;
        let token = self.attempt.begin();
        self.failed = false;
        cx.notify();
        let (Some(order), Some(id)) = (self.order.clone(), account_id(slot, cx)) else {
            self._task = Some(cx.spawn_in(window, async move |_, cx| {
                let _ = cx.update(|_, cx| {
                    navigator(cx).update(cx, |nav, cx| {
                        nav.replace(
                            Route::Account {
                                slot,
                                page: AccountPage::Lifecycle(LifecyclePage::BillingChoose),
                            },
                            cx,
                        )
                    })
                });
            }));
            return;
        };
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let url = runtime
                .spawn(async move { checkout::start(&core, &id, u32::from(slot), &order).await })
                .await
                .ok()
                .and_then(|r| {
                    r.map_err(|e| tracing::warn!("checkout: session failed: {e}"))
                        .ok()
                });
            let _ = this.update(cx, |this, cx| {
                if !this.attempt.is_current(token) {
                    return;
                }
                let opened = url.as_deref().map(|url| {
                    thelemail_core::shell::open_external(url)
                        .map_err(|e| tracing::warn!("checkout: open failed: {e}"))
                        .is_ok()
                });
                if opened == Some(true) {
                    navigator(cx).update(cx, |nav, cx| {
                        nav.replace(
                            Route::Account {
                                slot,
                                page: AccountPage::Lifecycle(LifecyclePage::BillingReturn),
                            },
                            cx,
                        )
                    });
                } else {
                    this.failed = true;
                    cx.notify();
                }
            });
        }));
    }
}

impl Render for Checkout {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.entity().downgrade();
        let card: AnyElement = if self.failed {
            AuthCard::new("checkout-failed-card", m::handoff_checkout_title())
                .lede(m::desktop_checkout_lede())
                .theme(theme)
                .child(Note::error("checkout-failed").theme(theme).child(Text::new(
                    "text".into(),
                    m::billing_choose_checkout_failed().into(),
                )))
                .child(
                    Button::new("checkout-retry")
                        .primary()
                        .size(Size::Lg)
                        .block()
                        .label(m::common_retry())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.start(window, cx)).ok();
                        }),
                )
                .into_any_element()
        } else {
            HandoffCard::new(
                "checkout-handoff",
                m::handoff_checkout_title(),
                m::desktop_checkout_lede(),
            )
            .route(APP_HOST, m::handoff_checkout_host())
            .theme(theme)
            .on_retry(move |window, cx| {
                this.update(cx, |this, cx| this.start(window, cx)).ok();
            })
            .into_any_element()
        };
        crate::auth_shell::bare(theme, cx).child(card)
    }
}

pub fn checkout(
    slot: u8,
    order: Option<Order>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Checkout> {
    cx.new(|cx| Checkout::new(slot, order, window, cx))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Confirming,
    Slow,
    Active,
}

pub struct BillingReturn {
    slot: u8,
    phase: Phase,
    polls: u32,
    checking: bool,
    failed: bool,
    plan: Option<PlanCode>,
    _poll: Option<Task<()>>,
    _check: Option<Task<()>>,
    _activation: Subscription,
}

impl BillingReturn {
    pub fn new(slot: u8, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.phase != Phase::Active {
                this.check_now(window, cx);
            }
        });
        let mut this = Self {
            slot,
            phase: Phase::Confirming,
            polls: 0,
            checking: false,
            failed: false,
            plan: None,
            _poll: None,
            _check: None,
            _activation: activation,
        };
        this._poll = Some(this.poll(window, cx));
        this
    }

    pub fn slot(&self) -> u8 {
        self.slot
    }

    fn fetch(&self, cx: &App) -> Task<Result<Plan, ApiError>> {
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let id = account_id(self.slot, cx);
        cx.background_executor().spawn(async move {
            let Some(id) = id else {
                return Err(ApiError::Network);
            };
            runtime
                .spawn(async move { billing::subscription(core.api(), &id).await })
                .await
                .unwrap_or(Err(ApiError::Network))
        })
    }

    fn settle(&mut self, result: &Result<Plan, ApiError>, cx: &mut Context<Self>) -> bool {
        match result {
            Ok(subscription) if checkout::paid(subscription) => {
                self.phase = Phase::Active;
                self.plan = subscription.plan_code.clone();
                self.failed = false;
                self.load_billing(cx);
                cx.notify();
                true
            }
            other => {
                self.failed = other.is_err();
                cx.notify();
                false
            }
        }
    }

    fn poll(&self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let Ok(fetch) = this.update(cx, |this, cx| this.fetch(cx)) else {
                    return;
                };
                let result = fetch.await;
                let delay = this.update(cx, |this, cx| {
                    if this.phase == Phase::Active || this.settle(&result, cx) {
                        return None;
                    }
                    this.polls += 1;
                    if checkout::slow(this.polls) && this.phase == Phase::Confirming {
                        this.phase = Phase::Slow;
                        cx.notify();
                    }
                    Some(checkout::next_poll(this.polls))
                });
                let Ok(Some(delay)) = delay else {
                    return;
                };
                cx.background_executor().timer(delay).await;
            }
        })
    }

    fn check_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking || self.phase == Phase::Active {
            return;
        }
        self.checking = true;
        cx.notify();
        let fetch = self.fetch(cx);
        self._check = Some(cx.spawn_in(window, async move |this, cx| {
            let result = fetch.await;
            let _ = this.update(cx, |this, cx| {
                this.checking = false;
                if this.phase != Phase::Active {
                    this.settle(&result, cx);
                }
                cx.notify();
            });
        }));
    }

    fn load_billing(&self, cx: &mut Context<Self>) {
        let Some(id) = account_id(self.slot, cx) else {
            return;
        };
        let core = cx.global::<Services>().core().clone();
        cx.global::<Services>().runtime().spawn(async move {
            thelemail_core::account::load_billing(&core, &id).await;
        });
    }

    fn open_mailbox(&mut self, cx: &mut Context<Self>) {
        let slot = self.slot;
        navigator(cx).update(cx, |nav, cx| nav.reset(Route::inbox(slot), cx));
    }
}

impl Render for BillingReturn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.entity().downgrade();
        let card = match self.phase {
            Phase::Active => {
                let lede = match &self.plan {
                    Some(plan) => Spans::new(&m::billing_return_active_plan(tier_name(plan)))
                        .text("lede", &theme)
                        .into_any_element(),
                    None => Text::new("lede".into(), m::billing_return_active().into())
                        .into_any_element(),
                };
                AuthCard::new("billing-return-active", m::billing_return_active_title())
                    .lede_content(lede)
                    .theme(theme)
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .child(DoneMark::new("billing-return-mark").theme(theme)),
                    )
                    .child(
                        Button::new("billing-open-mailbox")
                            .primary()
                            .size(Size::Lg)
                            .block()
                            .icon(IconName::Envelope)
                            .label(m::billing_open_mailbox())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| this.open_mailbox(cx)).ok();
                            }),
                    )
            }
            Phase::Slow => AuthCard::new("billing-return-slow", m::billing_return_slow_title())
                .lede(m::billing_return_slow_body())
                .theme(theme)
                .child(
                    Button::new("billing-check-again")
                        .size(Size::Lg)
                        .block()
                        .label(m::billing_return_check_again())
                        .busy(self.checking)
                        .busy_label(m::common_loading())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| this.check_now(window, cx)).ok();
                        }),
                )
                .child(
                    Status::new("billing-return-status")
                        .tone(if self.failed && !self.checking {
                            Tone::Bad
                        } else {
                            Tone::Hint
                        })
                        .text(if self.failed && !self.checking {
                            m::billing_return_check_failed()
                        } else {
                            ""
                        })
                        .theme(theme),
                ),
            Phase::Confirming => AuthCard::new(
                "billing-return-confirming",
                m::billing_return_confirming_title(),
            )
            .lede(m::desktop_billing_return_confirming_body())
            .theme(theme)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .pt(px(4.0))
                    .child(Spinner::new(
                        "billing-return-spinner",
                        SPINNER,
                        theme.color(ColorToken::Pine700),
                    )),
            ),
        };
        crate::auth_shell::bare(theme, cx).child(card)
    }
}

pub fn billing_return(slot: u8, window: &mut Window, cx: &mut App) -> Entity<BillingReturn> {
    cx.new(|cx| BillingReturn::new(slot, window, cx))
}
