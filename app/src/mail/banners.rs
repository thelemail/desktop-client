use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement as _, Styled, Task, Window, accesskit, div,
};
use thelemail_core::alerts::{self, Inputs, SystemAlert, gb};
use thelemail_i18n::m;
use thelemail_i18n::relative::format_moment;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::alert::{Alert, AlertTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::IconName;
use thelemail_ui::motion::unfold;
use thelemail_ui::theme::Theme;

use super::MailShell;
use crate::lifecycle;
use crate::nav::navigator;
use crate::router::{AccountPage, LifecyclePage, Route, SettingsSection};
use crate::services::Services;

pub const HOLD: Duration = Duration::from_millis(1500);

pub type Build = Rc<dyn Fn(Theme) -> AnyElement>;

pub struct Banner {
    pub key: SharedString,
    pub build: Build,
}

impl Banner {
    pub fn new(
        key: impl Into<SharedString>,
        build: impl Fn(Theme) -> AnyElement + 'static,
    ) -> Self {
        Self {
            key: key.into(),
            build: Rc::new(build),
        }
    }
}

struct Slot {
    key: SharedString,
    build: Build,
    live: bool,
    open: bool,
}

#[derive(Default)]
pub struct Stack {
    slots: Vec<Slot>,
    last_scroll: Option<Instant>,
    wake: Option<Task<()>>,
}

impl Stack {
    pub fn scrolled(&mut self) {
        self.last_scroll = Some(Instant::now());
    }

    fn held_for(&self, now: Instant) -> Option<Duration> {
        let since = now.saturating_duration_since(self.last_scroll?);
        HOLD.checked_sub(since).filter(|left| !left.is_zero())
    }

    fn sync(&mut self, banners: Vec<Banner>, now: Instant) -> Option<Duration> {
        let mut old = std::mem::take(&mut self.slots);
        let mut next: Vec<Slot> = banners
            .into_iter()
            .map(|banner| {
                let open = old
                    .iter()
                    .find(|s| s.key == banner.key && s.live)
                    .is_some_and(|s| s.open);
                Slot {
                    key: banner.key,
                    build: banner.build,
                    live: true,
                    open,
                }
            })
            .collect();
        for (index, slot) in old.drain(..).enumerate() {
            if next.iter().any(|s| s.key == slot.key) {
                continue;
            }
            let at = index.min(next.len());
            next.insert(
                at,
                Slot {
                    live: false,
                    open: false,
                    ..slot
                },
            );
        }
        let held = self.held_for(now);
        let waiting = next.iter().any(|s| s.live && !s.open);
        if held.is_none() {
            for slot in next.iter_mut().filter(|s| s.live) {
                slot.open = true;
            }
        }
        self.slots = next;
        held.filter(|_| waiting)
    }

    pub fn render(
        &mut self,
        banners: Vec<Banner>,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<MailShell>,
    ) -> Option<AnyElement> {
        if let Some(left) = self.sync(banners, Instant::now()) {
            self.wake = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        }
        let mut gone = Vec::new();
        let rows: Vec<AnyElement> = self
            .slots
            .iter()
            .filter_map(|slot| {
                let id = SharedString::from(format!("mail-banner-{}", slot.key));
                let row = unfold(id, slot.open, (slot.build)(theme), window, cx);
                if row.is_none() && !slot.live {
                    gone.push(slot.key.clone());
                }
                row
            })
            .collect();
        self.slots.retain(|s| s.live || !gone.contains(&s.key));
        (!rows.is_empty()).then(|| {
            div()
                .id("mail-banners")
                .role(Role::Status)
                .aria_label(m::mail_alerts_aria())
                .flex_none()
                .flex()
                .flex_col()
                .children(rows)
                .a11y_state(false, false)
                .live(accesskit::Live::Polite)
                .into_any_element()
        })
    }
}

pub fn collect(account_id: &str, slot: u8, cx: &App) -> Vec<Banner> {
    lifecycle::grace::banner(account_id, slot, cx)
        .into_iter()
        .chain(crate::updater::banners(cx))
        .chain(system(account_id, slot, cx))
        .collect()
}

fn system(account_id: &str, slot: u8, cx: &App) -> Vec<Banner> {
    let core = cx.global::<Services>().core();
    let subscription = core.account().subscription(account_id).data().cloned();
    let domains = core
        .domains()
        .list(account_id)
        .data()
        .map(|list| list.domains.clone())
        .unwrap_or_default();
    let found = alerts::system_alerts(Inputs {
        update_required: core.auth().update_required(),
        policy: Some(core.policy().standing()),
        subscription: subscription.as_ref(),
        domains: &domains,
    });
    if found.is_empty() {
        return Vec::new();
    }
    let manage = crate::settings::domains::can_manage(cx, account_id);
    let style = lifecycle::date_style(account_id, cx);
    found
        .into_iter()
        .map(|alert| {
            let key = alert.key();
            let deadline = match &alert {
                SystemAlert::DomainLapse { release_at, .. } => format_moment(*release_at, &style),
                _ => String::new(),
            };
            Banner::new(key, move |theme| {
                render(&alert, slot, manage, &deadline)
                    .theme(theme)
                    .into_any_element()
            })
        })
        .collect()
}

fn go(id: &'static str, label: &'static str, open: impl Fn(&mut App) + 'static) -> Button {
    Button::new(id)
        .variant(Variant::Neutral)
        .size(Size::Sm)
        .label(label)
        .trailing(IconName::Right)
        .on_click(move |_, _, cx| open(cx))
}

fn policy_work<F>(work: impl FnOnce(std::sync::Arc<thelemail_core::Core>) -> F, cx: &App)
where
    F: Future<Output = ()> + Send + 'static,
{
    let services = cx.global::<Services>();
    services.runtime().spawn(work(services.core().clone()));
}

fn settings(slot: u8, section: SettingsSection, cx: &mut App) {
    navigator(cx).update(cx, |nav, cx| {
        nav.push(
            Route::Account {
                slot,
                page: AccountPage::Settings(section),
            },
            cx,
        )
    });
}

fn render(alert: &SystemAlert, slot: u8, manage: bool, deadline: &str) -> Alert {
    match alert {
        SystemAlert::UpdateRequired => Alert::new(
            "mail-alert-update",
            AlertTone::Warning,
            IconName::Sync,
            m::mail_alerts_update_title(),
        )
        .detail(m::mail_alerts_update_detail_desktop())
        .action(
            Button::new("mail-alert-update-check")
                .variant(Variant::Neutral)
                .size(Size::Sm)
                .label(m::mail_update_check())
                .trailing(IconName::Sync)
                .on_click(|_, _, cx| crate::updater::check_now(cx)),
        ),
        SystemAlert::PolicyReset => Alert::new(
            "mail-alert-policy-reset",
            AlertTone::Danger,
            IconName::Sync,
            m::desktop_policy_reset_title(),
        )
        .detail(m::desktop_policy_reset_text())
        .action(
            Button::new("mail-alert-policy-reset-go")
                .variant(Variant::Neutral)
                .size(Size::Sm)
                .label(m::desktop_policy_reset_action())
                .on_click(|_, _, cx| policy_work(thelemail_core::policy::accept_reset, cx)),
        ),
        SystemAlert::SendsPaused => Alert::new(
            "mail-alert-policy-paused",
            AlertTone::Warning,
            IconName::Sync,
            m::desktop_policy_sends_paused_title(),
        )
        .detail(m::desktop_policy_sends_paused_text())
        .action(
            Button::new("mail-alert-policy-paused-retry")
                .variant(Variant::Neutral)
                .size(Size::Sm)
                .label(m::common_retry())
                .on_click(|_, _, cx| policy_work(thelemail_core::policy::retry, cx)),
        ),
        SystemAlert::PaymentOverdue => Alert::new(
            "mail-alert-payment",
            AlertTone::Danger,
            IconName::Billing,
            m::mail_alerts_payment_title(),
        )
        .detail(m::mail_alerts_payment_detail())
        .action(go(
            "mail-alert-payment-go",
            m::mail_alerts_payment_action(),
            move |cx| settings(slot, SettingsSection::Account, cx),
        )),
        SystemAlert::DomainLapse { id, domain, .. } => {
            let alert = Alert::new(
                SharedString::from(format!("mail-alert-lapse-{id}")),
                AlertTone::Danger,
                IconName::Domain,
                m::mail_alerts_domain_lapse_title(),
            )
            .rich(if manage {
                m::mail_alerts_domain_lapse_detail(domain, deadline)
            } else {
                m::mail_alerts_domain_lapse_detail_member(domain, deadline)
            });
            if !manage {
                return alert;
            }
            let id = id.clone();
            alert.action(
                Button::new(SharedString::from(format!("mail-alert-lapse-go-{id}")))
                    .variant(Variant::Neutral)
                    .size(Size::Sm)
                    .label(m::mail_alerts_domain_lapse_action())
                    .trailing(IconName::Right)
                    .on_click(move |_, _, cx| {
                        settings(slot, SettingsSection::Domain(id.clone()), cx)
                    }),
            )
        }
        SystemAlert::DnsFailing {
            id, domain, more, ..
        } => {
            let id = id.clone();
            Alert::new(
                "mail-alert-dns",
                AlertTone::Warning,
                IconName::Domain,
                m::mail_alerts_dns_title(),
            )
            .rich(match more {
                0 => m::mail_alerts_dns_detail_one(domain),
                n => m::mail_alerts_dns_detail_more(domain, *n),
            })
            .action(go(
                "mail-alert-dns-go",
                m::mail_alerts_dns_action(),
                move |cx| settings(slot, SettingsSection::Domain(id.clone()), cx),
            ))
        }
        SystemAlert::StorageAlmostFull { used, limit, free } => {
            let alert = Alert::new(
                "mail-alert-storage",
                AlertTone::Warning,
                IconName::Drive,
                m::mail_alerts_storage_title(),
            )
            .rich(m::mail_alerts_storage_detail(gb(*used, 1), gb(*limit, 0)));
            if *free {
                alert.action(
                    Button::new("mail-alert-storage-upgrade")
                        .primary()
                        .size(Size::Sm)
                        .label(m::mail_alerts_storage_upgrade())
                        .trailing(IconName::Right)
                        .on_click(move |_, _, cx| {
                            lifecycle::go(slot, LifecyclePage::BillingChoose, cx)
                        }),
                )
            } else {
                alert.action(go(
                    "mail-alert-storage-manage",
                    m::mail_alerts_storage_manage(),
                    move |cx| settings(slot, SettingsSection::Account, cx),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn banner(key: &'static str) -> Banner {
        Banner::new(key, |_| div().into_any_element())
    }

    fn state(stack: &Stack) -> Vec<(&str, bool, bool)> {
        stack
            .slots
            .iter()
            .map(|s| (s.key.as_ref(), s.live, s.open))
            .collect()
    }

    #[test]
    fn banners_open_at_once_when_nothing_scrolls() {
        let mut stack = Stack::default();
        let now = Instant::now();
        assert_eq!(stack.sync(vec![banner("a"), banner("b")], now), None);
        assert_eq!(state(&stack), [("a", true, true), ("b", true, true)]);
    }

    #[test]
    fn a_new_banner_waits_while_the_user_scrolls() {
        let mut stack = Stack::default();
        let now = Instant::now();
        stack.sync(vec![banner("a")], now);
        stack.last_scroll = Some(now);
        let wait = stack.sync(
            vec![banner("a"), banner("b")],
            now + Duration::from_millis(500),
        );
        assert_eq!(wait, Some(Duration::from_millis(1000)));
        assert_eq!(state(&stack), [("a", true, true), ("b", true, false)]);
        let later = now + HOLD;
        assert_eq!(stack.sync(vec![banner("a"), banner("b")], later), None);
        assert_eq!(state(&stack), [("a", true, true), ("b", true, true)]);
    }

    #[test]
    fn scrolling_with_nothing_new_schedules_no_wake() {
        let mut stack = Stack::default();
        let now = Instant::now();
        stack.sync(vec![banner("a")], now);
        stack.last_scroll = Some(now);
        assert_eq!(stack.sync(vec![banner("a")], now), None);
    }

    #[test]
    fn a_banner_that_goes_away_closes_in_place() {
        let mut stack = Stack::default();
        let now = Instant::now();
        stack.sync(vec![banner("a"), banner("b"), banner("c")], now);
        stack.sync(vec![banner("a"), banner("c")], now);
        assert_eq!(
            state(&stack),
            [("a", true, true), ("b", false, false), ("c", true, true)]
        );
    }

    #[test]
    fn a_banner_that_comes_back_while_closing_reopens() {
        let mut stack = Stack::default();
        let now = Instant::now();
        stack.sync(vec![banner("a")], now);
        stack.sync(vec![], now);
        stack.sync(vec![banner("a")], now);
        assert_eq!(state(&stack), [("a", true, true)]);
    }
}
