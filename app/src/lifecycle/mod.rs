mod cancel;
mod choose;
mod deletion;
mod downgrade;
mod expiry;
mod export;
pub mod grace;
mod parts;
mod restore;
mod suspended;

use std::sync::Arc;

use gpui_kit::{AnyView, App, AppContext as _, Context, Window};
use thelemail_core::api::billing::Subscription;
use thelemail_core::api::me::Me;
use thelemail_core::guard::{self, Stage};
use thelemail_core::lifecycle::{self, Context as Ladder};
use thelemail_core::members::Membership;
use thelemail_core::{Core, CoreEvent};
use thelemail_i18n::DateStyle;
use thelemail_i18n::dates::{format_date_long, format_date_short, format_weekday};

use crate::bridge::{Hub, HubEvent};
use crate::nav::navigator;
use crate::router::{AccountPage, LifecyclePage, Route};
use crate::services::Services;

pub fn view(slot: u8, page: LifecyclePage, window: &mut Window, cx: &mut App) -> Option<AnyView> {
    Some(match page {
        LifecyclePage::Suspended => cx
            .new(|cx| suspended::Suspended::new(slot, window, cx))
            .into(),
        LifecyclePage::Expired => cx.new(|cx| expiry::Expiry::new(slot, cx)).into(),
        LifecyclePage::Restore => cx.new(|cx| restore::Restore::new(slot, window, cx)).into(),
        LifecyclePage::Export => cx.new(|cx| export::Export::new(slot, cx)).into(),
        LifecyclePage::Downgrade => cx
            .new(|cx| downgrade::Downgrade::new(slot, window, cx))
            .into(),
        LifecyclePage::DeletionPending => {
            cx.new(|cx| deletion::DeletionPending::new(slot, cx)).into()
        }
        LifecyclePage::BillingChoose => cx.new(|cx| choose::Choose::new(slot, window, cx)).into(),
        LifecyclePage::BillingCancel => cx
            .new(|cx| cancel::Cancellation::new(slot, window, cx))
            .into(),
        LifecyclePage::BillingReturn => return None,
    })
}

pub(crate) fn core(cx: &App) -> Arc<Core> {
    cx.global::<Services>().core().clone()
}

pub(crate) fn account_id(slot: u8, cx: &App) -> Option<String> {
    cx.global::<Services>()
        .core()
        .accounts()
        .by_slot(slot)
        .map(|record| record.account_id)
}

pub(crate) fn profile(account_id: &str, cx: &App) -> Option<Me> {
    core(cx).account().profile(account_id).data().cloned()
}

pub(crate) fn subscription(account_id: &str, cx: &App) -> Option<Subscription> {
    core(cx).account().subscription(account_id).data().cloned()
}

pub(crate) fn membership(account_id: &str, cx: &App) -> Option<Membership> {
    core(cx).members().get(account_id).data().cloned()
}

pub(crate) fn is_owner(account_id: &str, cx: &App) -> bool {
    membership(account_id, cx).is_some_and(|m| m.is_owner(account_id))
}

pub(crate) fn can_move_to_free(account_id: &str, cx: &App) -> bool {
    is_owner(account_id, cx)
        && lifecycle::entry_point_visible(subscription(account_id, cx).as_ref())
}

pub(crate) fn stage(account_id: &str, cx: &App) -> Stage {
    let me = profile(account_id, cx);
    guard::derive_stage(me.as_ref().and_then(|me| me.lifecycle.as_ref()))
}

pub(crate) fn read_only(account_id: &str, cx: &App) -> bool {
    stage(account_id, cx) == Stage::Grace
}

pub(crate) use crate::settings::security::declined;

pub(crate) fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

pub(crate) fn context(account_id: &str, cx: &App) -> Ladder {
    let me = profile(account_id, cx);
    lifecycle::context(
        me.as_ref().and_then(|me| me.lifecycle.as_ref()),
        now_ms(),
        None,
    )
}

pub(crate) fn date_style(account_id: &str, cx: &App) -> DateStyle {
    core(cx).account().date_style(account_id)
}

pub(crate) fn medium(ms: i64, style: &DateStyle) -> String {
    format!(
        "{}, {}",
        format_weekday(ms, false, style),
        format_date_short(ms, style)
    )
}

pub(crate) fn full(ms: i64, style: &DateStyle) -> String {
    format!(
        "{}, {}",
        format_weekday(ms, false, style),
        format_date_long(ms, style)
    )
}

pub(crate) fn email_domain(account_id: &str, cx: &App) -> String {
    let email = profile(account_id, cx)
        .map(|me| me.email)
        .or_else(|| {
            core(cx)
                .accounts()
                .by_id(account_id)
                .map(|record| record.email)
        })
        .unwrap_or_default();
    email
        .split_once('@')
        .map(|(_, domain)| domain.to_owned())
        .unwrap_or_default()
}

pub(crate) fn go(slot: u8, page: LifecyclePage, cx: &mut App) {
    navigator(cx).update(cx, |nav, cx| {
        nav.push(
            Route::Account {
                slot,
                page: AccountPage::Lifecycle(page),
            },
            cx,
        )
    });
}

pub(crate) fn replace(slot: u8, page: LifecyclePage, cx: &mut App) {
    navigator(cx).update(cx, |nav, cx| {
        nav.replace(
            Route::Account {
                slot,
                page: AccountPage::Lifecycle(page),
            },
            cx,
        )
    });
}

pub(crate) fn inbox(slot: u8, cx: &mut App) {
    navigator(cx).update(cx, |nav, cx| nav.reset(Route::inbox(slot), cx));
}

pub(crate) async fn refresh(core: &Arc<Core>, account_id: &str) {
    thelemail_core::account::load_profile(core, account_id).await;
    thelemail_core::account::load_billing(core, account_id).await;
}

pub(crate) fn watch<T: 'static>(slot: u8, cx: &mut Context<T>) -> gpui_kit::Subscription {
    let account_id = account_id(slot, cx).unwrap_or_default();
    prime(&account_id, cx);
    let hub = cx.global::<Hub>().0.clone();
    cx.subscribe(&hub, move |_, _, event, cx| {
        let HubEvent::Core(event) = event else {
            return;
        };
        match event {
            CoreEvent::ProfileChanged { account_id: id }
            | CoreEvent::BillingChanged { account_id: id }
            | CoreEvent::MembersChanged { account_id: id }
                if *id == account_id =>
            {
                cx.notify()
            }
            _ => {}
        }
    })
}

fn prime(account_id: &str, cx: &App) {
    if account_id.is_empty() {
        return;
    }
    let core = core(cx);
    let account = core.account();
    let profile = account.profile(account_id).is_loaded();
    let billing = account.subscription(account_id).is_loaded() && account.catalog().is_loaded();
    let members = core.members().get(account_id).is_loaded();
    if profile && billing && members {
        return;
    }
    let id = account_id.to_owned();
    cx.global::<Services>().runtime().spawn(async move {
        if !profile {
            thelemail_core::account::load_profile(&core, &id).await;
        }
        if !billing {
            thelemail_core::account::load_billing(&core, &id).await;
        }
        if !members {
            thelemail_core::members::load(&core, &id).await;
        }
    });
}

pub(crate) fn leave_when_not<T: 'static>(
    slot: u8,
    page: LifecyclePage,
    wanted: Stage,
    cx: &mut Context<T>,
) -> gpui_kit::Subscription {
    let account_id = account_id(slot, cx).unwrap_or_default();
    let here = Route::Account {
        slot,
        page: AccountPage::Lifecycle(page),
    };
    let hub = cx.global::<Hub>().0.clone();
    cx.subscribe(&hub, move |_, _, event, cx| {
        let HubEvent::Core(CoreEvent::ProfileChanged { account_id: id }) = event else {
            return;
        };
        if *id != account_id || *navigator(cx).read(cx).current() != here {
            return;
        }
        if profile(&account_id, cx).is_some() && stage(&account_id, cx) != wanted {
            inbox(slot, cx);
        }
    })
}
