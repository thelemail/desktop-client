use std::time::Duration;

use crate::Core;
use crate::api::ApiError;
use crate::api::billing::{self, Checkout, PlanCode, Subscription, WorkspaceType};

use super::plans::Order;

pub const FAST_POLL: Duration = Duration::from_secs(2);
pub const SLOW_POLL: Duration = Duration::from_secs(10);
pub const SLOW_AFTER_POLLS: u32 = 45;

pub fn return_url(origin: &str, slot: u32) -> String {
    format!("{}/u/{slot}/billing/return", origin.trim_end_matches('/'))
}

pub fn cancel_url(origin: &str, slot: u32) -> String {
    format!(
        "{}/u/{slot}/billing/choose?canceled=1",
        origin.trim_end_matches('/')
    )
}

pub async fn start(
    core: &Core,
    account_id: &str,
    slot: u32,
    order: &Order,
) -> Result<String, ApiError> {
    if order.kind != WorkspaceType::Personal {
        billing::change_workspace_type(core.api(), account_id, &order.kind).await?;
    }
    let origin = core.net().config().web_origin.clone();
    let success = return_url(&origin, slot);
    let cancel = cancel_url(&origin, slot);
    billing::checkout_session(
        core.api(),
        account_id,
        &Checkout {
            plan_code: &order.plan,
            interval: &order.interval,
            seats: order.seats,
            success_url: &success,
            cancel_url: &cancel,
        },
    )
    .await
}

pub fn paid(subscription: &Subscription) -> bool {
    subscription.entitled
        && subscription
            .plan_code
            .as_ref()
            .is_some_and(|code| !matches!(code, PlanCode::Free | PlanCode::FreeFamily))
}

pub fn slow(polls: u32) -> bool {
    polls >= SLOW_AFTER_POLLS
}

pub fn next_poll(polls: u32) -> Duration {
    if slow(polls) { SLOW_POLL } else { FAST_POLL }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;
    use crate::api::billing::BillingInterval;
    use crate::stub::{ACCOUNT, Stub, error, json as reply, no_content};

    async fn core_with(stub: &Stub) -> Arc<Core> {
        let core = Arc::new(Core::with_net(
            thelemail_api::Net::new(stub.config()).expect("net"),
        ));
        core.auth()
            .adopt(ACCOUNT, "t", Duration::from_secs(900), None);
        core
    }

    fn order(kind: WorkspaceType, seats: Option<u32>) -> Order {
        Order {
            plan: PlanCode::Team,
            interval: BillingInterval::Month,
            kind,
            seats,
        }
    }

    fn session() -> String {
        reply(
            "200 OK",
            r#"{"url":"https://checkout.stripe.test/c/pay_1"}"#,
        )
    }

    #[tokio::test]
    async fn a_team_order_sets_the_workspace_type_then_opens_a_session_back_to_the_web_origin() {
        let stub = Stub::start(|seen, _| match seen.path.as_str() {
            "/v1/me/workspace" => no_content(),
            _ => session(),
        })
        .await;
        let core = core_with(&stub).await;
        let url = start(&core, ACCOUNT, 2, &order(WorkspaceType::Business, Some(7)))
            .await
            .expect("session");
        assert_eq!(url, "https://checkout.stripe.test/c/pay_1");
        let seen = stub.requests();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].method, "PATCH");
        assert_eq!(
            serde_json::from_str::<Value>(&seen[0].body).expect("json"),
            json!({"type": "business"})
        );
        assert_eq!(seen[1].path, "/v1/billing/checkout-session");
        assert_eq!(
            serde_json::from_str::<Value>(&seen[1].body).expect("json"),
            json!({
                "planCode": "team",
                "interval": "month",
                "seats": 7,
                "successUrl": "http://127.0.0.1/u/2/billing/return",
                "cancelUrl": "http://127.0.0.1/u/2/billing/choose?canceled=1",
            })
        );
    }

    #[tokio::test]
    async fn a_personal_order_leaves_the_workspace_alone() {
        let stub = Stub::start(|_, _| session()).await;
        let core = core_with(&stub).await;
        start(&core, ACCOUNT, 0, &order(WorkspaceType::Personal, None))
            .await
            .expect("session");
        assert_eq!(stub.hits("/v1/me/workspace"), 0);
        let body: Value = serde_json::from_str(&stub.requests()[0].body).expect("json");
        assert!(body.get("seats").is_none());
    }

    #[tokio::test]
    async fn a_failed_workspace_change_stops_before_checkout() {
        let stub =
            Stub::start(|_, _| error("503 Service Unavailable", "service_unavailable")).await;
        let core = core_with(&stub).await;
        assert!(
            start(&core, ACCOUNT, 0, &order(WorkspaceType::Family, None))
                .await
                .is_err()
        );
        assert_eq!(stub.hits("/v1/billing/checkout-session"), 0);
    }

    fn subscription(entitled: bool, plan: &str) -> Subscription {
        serde_json::from_value(json!({
            "status": if entitled { "active" } else { "incomplete" },
            "entitled": entitled,
            "planCode": plan,
        }))
        .expect("subscription")
    }

    #[test]
    fn only_an_entitled_paid_plan_counts_as_paid() {
        assert!(paid(&subscription(true, "personal_plus")));
        assert!(!paid(&subscription(true, "free")));
        assert!(!paid(&subscription(false, "team")));
    }

    #[test]
    fn polling_slows_down_after_45_tries() {
        assert_eq!(next_poll(0), FAST_POLL);
        assert_eq!(next_poll(44), FAST_POLL);
        assert!(!slow(44));
        assert!(slow(45));
        assert_eq!(next_poll(45), SLOW_POLL);
    }

    #[test]
    fn the_return_urls_drop_a_trailing_slash() {
        assert_eq!(
            return_url("https://app.thelemail.com/", 1),
            "https://app.thelemail.com/u/1/billing/return"
        );
    }
}
