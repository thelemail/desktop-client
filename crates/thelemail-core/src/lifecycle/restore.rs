use crate::Core;
use crate::api::ApiError;
use crate::api::billing::{
    self, BillingInterval, Checkout, Plan, PlanCatalog, PlanCode, PricingModel, SubscriptionStatus,
    WorkspaceType,
};
use crate::register::checkout::return_url;

const GIB: f64 = 1_073_741_824.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mailboxes {
    One,
    UpTo(u32),
    PerSeat,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub code: PlanCode,
    pub gb: u64,
    pub bytes: u64,
    pub mailboxes: Mailboxes,
    pub domains: i64,
    pub seats: Option<u32>,
    pub yearly_cents: i64,
    pub monthly_cents: i64,
}

impl Offer {
    fn of(plan: &Plan) -> Self {
        let per_mailbox = plan.pricing_model == PricingModel::PerMailbox;
        let mailboxes = match (per_mailbox, plan.max_seats) {
            (true, _) => Mailboxes::PerSeat,
            (false, Some(n)) if n > 1 => Mailboxes::UpTo(n),
            _ => Mailboxes::One,
        };
        let seats = per_mailbox.then_some(plan.min_seats.max(1));
        let scale = i64::from(seats.unwrap_or(1));
        Self {
            code: plan.code.clone(),
            gb: (plan.storage_bytes_per_mailbox as f64 / GIB).round() as u64,
            bytes: plan.storage_bytes_per_mailbox,
            mailboxes,
            domains: plan.custom_domains_limit,
            seats,
            yearly_cents: plan.yearly_amount_cents * scale,
            monthly_cents: plan.monthly_amount_cents * scale,
        }
    }

    pub fn price(&self, interval: &BillingInterval) -> i64 {
        match interval {
            BillingInterval::Month => self.monthly_cents,
            _ => self.yearly_cents,
        }
    }

    pub fn locked(&self, stored: u64) -> bool {
        self.bytes < stored
    }

    pub fn shared_storage(&self) -> bool {
        self.mailboxes != Mailboxes::One
    }
}

pub fn offers(catalog: &PlanCatalog, kind: &WorkspaceType) -> Vec<Offer> {
    let mut plans: Vec<&Plan> = catalog
        .plans
        .iter()
        .filter(|plan| &plan.workspace_type == kind && plan.yearly_amount_cents > 0)
        .collect();
    plans.sort_by_key(|plan| plan.yearly_amount_cents);
    plans.into_iter().map(Offer::of).collect()
}

pub fn stored_gb(bytes: u64) -> String {
    if bytes == 0 {
        return "0".to_owned();
    }
    let tenths = ((bytes as f64 / GIB) * 10.0).round().max(1.0) as u64;
    match tenths % 10 {
        0 => (tenths / 10).to_string(),
        rest => format!("{}.{rest}", tenths / 10),
    }
}

pub fn pick(offers: &[Offer], wanted: Option<&PlanCode>, stored: u64) -> Option<usize> {
    let open = |i: &usize| !offers[*i].locked(stored);
    wanted
        .and_then(|wanted| offers.iter().position(|o| &o.code == wanted))
        .filter(open)
        .or_else(|| (0..offers.len()).find(open))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payment {
    Entitled,
    Open(String),
}

pub fn restore_url(origin: &str, slot: u32) -> String {
    format!(
        "{}/u/{slot}/lifecycle/restore",
        origin.trim_end_matches('/')
    )
}

pub async fn pay(
    core: &Core,
    account_id: &str,
    slot: u32,
    offer: &Offer,
    interval: &BillingInterval,
) -> Result<Payment, ApiError> {
    let origin = core.net().config().web_origin.clone();
    let back = return_url(&origin, slot);
    let result = async {
        let sub = billing::subscription(core.api(), account_id).await?;
        if sub.entitled {
            return Ok(Payment::Entitled);
        }
        if sub.status == SubscriptionStatus::PastDue {
            return billing::portal_session(core.api(), account_id, &back)
                .await
                .map(Payment::Open);
        }
        let cancel = restore_url(&origin, slot);
        billing::checkout_session(
            core.api(),
            account_id,
            &Checkout {
                plan_code: &offer.code,
                interval,
                seats: offer.seats,
                success_url: &back,
                cancel_url: &cancel,
            },
        )
        .await
        .map(Payment::Open)
    }
    .await;
    match result {
        Err(ApiError::Conflict(_)) => Ok(Payment::Entitled),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::stub::{ACCOUNT, Stub, error, json};

    async fn core_with(stub: &Stub) -> Arc<Core> {
        let core = Arc::new(Core::with_net(
            thelemail_api::Net::new(stub.config()).expect("net"),
        ));
        core.auth()
            .adopt(ACCOUNT, "t", std::time::Duration::from_secs(900), None);
        core
    }

    fn business() -> Offer {
        offers(&catalog(), &WorkspaceType::Business).pop().unwrap()
    }

    #[tokio::test]
    async fn a_lapsed_plan_opens_checkout_with_its_seats() {
        let stub = Stub::start(|s, _| match s.path.as_str() {
            "/v1/billing/subscription" => json(
                "200 OK",
                r#"{"status":"canceled","entitled":false,"cancelAtPeriodEnd":false}"#,
            ),
            _ => json("200 OK", r#"{"url":"https://checkout.stripe.test/c"}"#),
        })
        .await;
        let core = core_with(&stub).await;
        let paid = pay(&core, ACCOUNT, 2, &business(), &BillingInterval::Month)
            .await
            .unwrap();
        assert_eq!(paid, Payment::Open("https://checkout.stripe.test/c".into()));
        let seen = stub.requests();
        assert_eq!(seen[1].path, "/v1/billing/checkout-session");
        let body: serde_json::Value = serde_json::from_str(&seen[1].body).unwrap();
        assert_eq!(body["planCode"], "business");
        assert_eq!(body["interval"], "month");
        assert_eq!(body["seats"], 3);
        assert!(
            body["successUrl"]
                .as_str()
                .unwrap()
                .ends_with("/u/2/billing/return")
        );
        assert!(
            body["cancelUrl"]
                .as_str()
                .unwrap()
                .ends_with("/u/2/lifecycle/restore")
        );
    }

    #[tokio::test]
    async fn a_failed_payment_goes_to_the_portal() {
        let stub = Stub::start(|s, _| match s.path.as_str() {
            "/v1/billing/subscription" => json(
                "200 OK",
                r#"{"status":"past_due","entitled":false,"cancelAtPeriodEnd":false}"#,
            ),
            _ => json("200 OK", r#"{"url":"https://billing.stripe.test/p"}"#),
        })
        .await;
        let core = core_with(&stub).await;
        let paid = pay(&core, ACCOUNT, 0, &business(), &BillingInterval::Year)
            .await
            .unwrap();
        assert_eq!(paid, Payment::Open("https://billing.stripe.test/p".into()));
        assert_eq!(stub.requests()[1].path, "/v1/billing/portal-session");
    }

    #[tokio::test]
    async fn an_entitled_or_conflicting_account_just_enters() {
        let stub = Stub::start(|s, _| match s.path.as_str() {
            "/v1/billing/subscription" => json(
                "200 OK",
                r#"{"status":"active","entitled":false,"cancelAtPeriodEnd":false}"#,
            ),
            _ => error("409 Conflict", "conflict"),
        })
        .await;
        let core = core_with(&stub).await;
        let paid = pay(&core, ACCOUNT, 0, &business(), &BillingInterval::Year)
            .await
            .unwrap();
        assert_eq!(paid, Payment::Entitled);
    }

    fn catalog() -> PlanCatalog {
        serde_json::from_value(serde_json::json!({ "plans": [
            {"code":"free","workspaceType":"personal","displayName":"Free","pricingModel":"flat","currency":"eur","yearlyAmountCents":0,"monthlyAmountCents":0,"minSeats":1,"maxSeats":1,"storageBytesPerMailbox":1073741824u64,"customDomainsLimit":0,"auditRetentionDays":0,"prioritySupport":"none"},
            {"code":"personal","workspaceType":"personal","displayName":"Personal","pricingModel":"flat","currency":"eur","yearlyAmountCents":2400,"monthlyAmountCents":300,"minSeats":1,"maxSeats":1,"storageBytesPerMailbox":16106127360u64,"customDomainsLimit":1,"auditRetentionDays":0,"prioritySupport":"none"},
            {"code":"personal_plus","workspaceType":"personal","displayName":"Personal Plus","pricingModel":"flat","currency":"eur","yearlyAmountCents":4800,"monthlyAmountCents":500,"minSeats":1,"maxSeats":1,"storageBytesPerMailbox":53687091200u64,"customDomainsLimit":3,"auditRetentionDays":0,"prioritySupport":"none"},
            {"code":"family","workspaceType":"family","displayName":"Family","pricingModel":"flat","currency":"eur","yearlyAmountCents":6000,"monthlyAmountCents":650,"minSeats":1,"maxSeats":6,"storageBytesPerMailbox":10737418240u64,"customDomainsLimit":2,"auditRetentionDays":0,"prioritySupport":"none"},
            {"code":"team","workspaceType":"business","displayName":"Team","pricingModel":"per_mailbox","currency":"eur","yearlyAmountCents":5400,"monthlyAmountCents":600,"minSeats":1,"maxSeats":50,"storageBytesPerMailbox":26843545600u64,"customDomainsLimit":5,"auditRetentionDays":90,"prioritySupport":"none"},
            {"code":"business","workspaceType":"business","displayName":"Business","pricingModel":"per_mailbox","currency":"eur","yearlyAmountCents":8400,"monthlyAmountCents":900,"minSeats":3,"maxSeats":50,"storageBytesPerMailbox":107374182400u64,"customDomainsLimit":10,"auditRetentionDays":365,"prioritySupport":"priority"}
        ]}))
        .unwrap()
    }

    #[test]
    fn offers_are_the_paid_plans_of_the_workspace_type_cheapest_first() {
        let personal = offers(&catalog(), &WorkspaceType::Personal);
        let codes: Vec<_> = personal.iter().map(|o| o.code.clone()).collect();
        assert_eq!(codes, vec![PlanCode::Personal, PlanCode::PersonalPlus]);
        assert_eq!(personal[0].gb, 15);
        assert_eq!(personal[0].mailboxes, Mailboxes::One);
        assert_eq!(personal[0].seats, None);
        assert_eq!(personal[1].price(&BillingInterval::Month), 500);

        let family = offers(&catalog(), &WorkspaceType::Family);
        assert_eq!(family.len(), 1);
        assert_eq!(family[0].mailboxes, Mailboxes::UpTo(6));
        assert_eq!(family[0].gb, 10);
        assert!(family[0].shared_storage());

        let business = offers(&catalog(), &WorkspaceType::Business);
        let codes: Vec<_> = business.iter().map(|o| o.code.clone()).collect();
        assert_eq!(codes, vec![PlanCode::Team, PlanCode::Business]);
        assert_eq!(business[1].mailboxes, Mailboxes::PerSeat);
        assert_eq!(business[1].seats, Some(3));
        assert_eq!(business[1].price(&BillingInterval::Year), 25200);
        assert_eq!(business[1].price(&BillingInterval::Month), 2700);
    }

    #[test]
    fn the_previous_plan_is_preselected_unless_it_is_too_small() {
        let gib = 1_073_741_824;
        let personal = offers(&catalog(), &WorkspaceType::Personal);
        assert_eq!(pick(&personal, None, 4 * gib), Some(0));
        assert_eq!(
            pick(&personal, Some(&PlanCode::PersonalPlus), 4 * gib),
            Some(1)
        );
        assert_eq!(
            pick(&personal, Some(&PlanCode::Personal), 20 * gib),
            Some(1)
        );
        assert_eq!(pick(&personal, Some(&PlanCode::Family), 28_957), Some(0));
        assert_eq!(pick(&personal, None, 500 * gib), None);
        assert!(personal[0].locked(15 * gib + 1));
        assert!(!personal[0].locked(15 * gib));
        let business = offers(&catalog(), &WorkspaceType::Business);
        assert_eq!(pick(&business, Some(&PlanCode::Team), 0), Some(0));
    }

    #[test]
    fn stored_size_reads_in_tenths_of_a_gigabyte() {
        let gib = 1_073_741_824;
        assert_eq!(stored_gb(0), "0");
        assert_eq!(stored_gb(28_957), "0.1");
        assert_eq!(stored_gb(4 * gib), "4");
        assert_eq!(stored_gb(gib + gib / 2), "1.5");
        assert_eq!(stored_gb(12 * gib + gib / 4), "12.3");
    }
}
