use thelemail_i18n::messages as m;

use crate::api::billing::{
    BillingInterval, Plan, PlanCatalog, PlanCode, PricingModel, PrioritySupport, WorkspaceType,
};

pub const MIN_SEATS: u32 = 3;
pub const MAX_SEATS: u32 = 50;
const MAX_ORDER_SEATS: u32 = 1000;
const GIB: u64 = 1024 * 1024 * 1024;
const ONE_YEAR_DAYS: i64 = 365;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Product {
    Personal,
    Family,
    Business,
}

impl Product {
    pub const ALL: [Self; 3] = [Self::Personal, Self::Family, Self::Business];

    pub fn kind(self) -> WorkspaceType {
        match self {
            Self::Personal => WorkspaceType::Personal,
            Self::Family => WorkspaceType::Family,
            Self::Business => WorkspaceType::Business,
        }
    }

    pub fn of(kind: &WorkspaceType) -> Option<Self> {
        match kind {
            WorkspaceType::Personal => Some(Self::Personal),
            WorkspaceType::Family => Some(Self::Family),
            WorkspaceType::Business => Some(Self::Business),
            WorkspaceType::Other(_) => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Family => "family",
            Self::Business => "business",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Personal => m::auth_plan_personal_name(),
            Self::Family => m::auth_plan_family_name(),
            Self::Business => m::auth_plan_business_name(),
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            Self::Personal => m::auth_plan_personal_tagline(),
            Self::Family => m::auth_plan_family_tagline(),
            Self::Business => m::auth_plan_business_tagline(),
        }
    }

    pub fn both_line(self) -> &'static str {
        match self {
            Self::Personal => m::auth_plan_personal_both(),
            Self::Family => m::auth_plan_family_both(),
            Self::Business => m::auth_plan_business_both(),
        }
    }

    pub fn badge(self) -> Option<&'static str> {
        (self == Self::Family).then(m::auth_plan_badge_most_chosen)
    }

    pub fn per_mailbox(self) -> bool {
        self == Self::Business
    }

    pub fn tiers(self) -> [PlanCode; 2] {
        match self {
            Self::Personal => [PlanCode::Personal, PlanCode::PersonalPlus],
            Self::Family => [PlanCode::Family, PlanCode::FamilyPlus],
            Self::Business => [PlanCode::Team, PlanCode::Business],
        }
    }

    pub fn holding(code: &PlanCode) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.tiers().contains(code))
    }
}

pub fn tier_name(code: &PlanCode) -> &'static str {
    match code {
        PlanCode::PersonalPlus => m::auth_plan_personal_plus_name(),
        PlanCode::Family => m::auth_plan_family_name(),
        PlanCode::FamilyPlus => m::auth_plan_family_plus_name(),
        PlanCode::Team => m::auth_plan_team_name(),
        PlanCode::Business => m::auth_plan_business_name(),
        PlanCode::Free => m::auth_plan_free_name(),
        PlanCode::FreeFamily => m::auth_plan_free_family_name(),
        PlanCode::Personal | PlanCode::Other(_) => m::auth_plan_personal_name(),
    }
}

pub fn tier_framing(code: &PlanCode) -> Option<&'static str> {
    match code {
        PlanCode::PersonalPlus => Some(m::auth_plan_personal_plus_framing()),
        PlanCode::FamilyPlus => Some(m::auth_plan_family_plus_framing()),
        PlanCode::Business => Some(m::auth_plan_business_framing()),
        _ => None,
    }
}

pub fn tier_badge(code: &PlanCode) -> Option<&'static str> {
    (code == &PlanCode::Family).then(m::auth_plan_badge_most_chosen)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Period {
    Year,
    Month,
}

impl Period {
    pub fn interval(self) -> BillingInterval {
        match self {
            Self::Year => BillingInterval::Year,
            Self::Month => BillingInterval::Month,
        }
    }

    pub fn of(interval: &BillingInterval) -> Option<Self> {
        match interval {
            BillingInterval::Year => Some(Self::Year),
            BillingInterval::Month => Some(Self::Month),
            BillingInterval::Other(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub product: Product,
    pub tier: Option<PlanCode>,
    pub seats: u32,
    pub period: Period,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            product: Product::Personal,
            tier: None,
            seats: MIN_SEATS,
            period: Period::Year,
        }
    }
}

impl Selection {
    pub fn pick_product(&mut self, product: Product) {
        self.product = product;
        self.tier = None;
    }

    pub fn pick_tier(&mut self, code: PlanCode) {
        if self.product.tiers().contains(&code) {
            self.tier = Some(code);
        }
    }

    pub fn set_seats(&mut self, seats: u32) {
        self.seats = seats.clamp(MIN_SEATS, MAX_SEATS);
    }

    pub fn order(&self) -> Option<Order> {
        let plan = self.tier.clone()?;
        Some(Order {
            plan,
            interval: self.period.interval(),
            kind: self.product.kind(),
            seats: self.product.per_mailbox().then_some(self.seats),
        })
    }
}

pub fn price_cents(plan: &Plan, period: Period) -> i64 {
    match period {
        Period::Year => plan.yearly_amount_cents,
        Period::Month => plan.monthly_amount_cents,
    }
}

pub fn per_month_cents(plan: &Plan, period: Period) -> i64 {
    match period {
        Period::Month => plan.monthly_amount_cents,
        Period::Year => (plan.yearly_amount_cents + 6) / 12,
    }
}

pub fn total_cents(plan: &Plan, selection: &Selection) -> i64 {
    let price = price_cents(plan, selection.period);
    if selection.product.per_mailbox() {
        price * i64::from(selection.seats)
    } else {
        price
    }
}

pub fn saving_percent(plan: &Plan) -> i64 {
    let month_year = plan.monthly_amount_cents * 12;
    if month_year <= 0 {
        return 0;
    }
    let saved = (month_year - plan.yearly_amount_cents) * 100;
    (saved * 2 + month_year) / (month_year * 2)
}

pub fn eur(cents: i64) -> String {
    let whole = cents / 100;
    let rest = cents % 100;
    if rest == 0 {
        format!("€{whole}")
    } else {
        format!("€{whole}.{rest:02}")
    }
}

pub fn per_period(cents: i64, period: Period) -> String {
    match period {
        Period::Month => m::auth_price_per_month(eur(cents)),
        Period::Year => m::auth_price_per_year(eur(cents)),
    }
}

fn gib(bytes: u64) -> String {
    m::auth_plan_value_gb(bytes / GIB)
}

pub fn tier_rows(plan: &Plan) -> Vec<(&'static str, String)> {
    let storage = gib(plan.storage_bytes_per_mailbox);
    let domains = plan.custom_domains_limit;
    let unlimited = m::auth_plan_value_unlimited().to_owned();
    if plan.pricing_model == PricingModel::PerMailbox {
        let retention = if plan.audit_retention_days >= ONE_YEAR_DAYS {
            m::auth_plan_value_retention_one_year().to_owned()
        } else {
            m::auth_plan_value_retention_days(plan.audit_retention_days)
        };
        let support = match plan.priority_support {
            PrioritySupport::SameBusinessDay => m::auth_plan_value_same_business_day(),
            _ => m::auth_plan_value_included(),
        };
        return vec![
            (m::auth_plan_row_storage_per_mailbox(), storage),
            (
                m::auth_plan_row_custom_domains(),
                m::auth_plan_value_up_to(domains),
            ),
            (m::auth_plan_row_domain_addresses(), unlimited),
            (
                m::auth_plan_row_roles(),
                m::auth_plan_value_included().to_owned(),
            ),
            (m::auth_plan_row_audit_logs(), retention),
            (m::auth_plan_row_priority_support(), support.to_owned()),
        ];
    }
    let seats = plan.max_seats.unwrap_or(1);
    let (mailboxes, storage_row) = if seats > 1 {
        (
            m::auth_plan_value_up_to(seats),
            m::auth_plan_row_storage_per_mailbox(),
        )
    } else {
        ("1".to_owned(), m::auth_plan_row_storage())
    };
    vec![
        (m::auth_plan_row_mailboxes(), mailboxes),
        (storage_row, storage),
        (m::auth_plan_row_custom_domains(), domains.to_string()),
        (m::auth_plan_row_domain_addresses(), unlimited),
    ]
}

pub fn offered(catalog: &PlanCatalog) -> bool {
    Product::ALL
        .iter()
        .flat_map(|p| p.tiers())
        .all(|code| catalog.plan(&code).is_some())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    pub plan: PlanCode,
    pub interval: BillingInterval,
    pub kind: WorkspaceType,
    pub seats: Option<u32>,
}

impl Order {
    pub fn query(&self) -> Vec<(&'static str, String)> {
        let mut out = vec![
            ("plan", self.plan.as_str().to_owned()),
            ("interval", self.interval.as_str().to_owned()),
            ("type", self.kind.as_str().to_owned()),
        ];
        if let Some(seats) = self.seats {
            out.push(("seats", seats.to_string()));
        }
        out
    }

    pub fn from_query<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Option<Self> {
        let plan = PlanCode::from(get("plan")?.to_owned());
        Product::holding(&plan)?;
        let interval = BillingInterval::from(get("interval")?.to_owned());
        Period::of(&interval)?;
        let kind = WorkspaceType::from(get("type")?.to_owned());
        Product::of(&kind)?;
        let seats = match get("seats") {
            None => None,
            Some(raw) => {
                let n: u32 = raw.parse().ok()?;
                (1..=MAX_ORDER_SEATS).contains(&n).then_some(n)?;
                Some(n)
            }
        };
        Some(Self {
            plan,
            interval,
            kind,
            seats,
        })
    }

    pub fn selection(&self) -> Option<Selection> {
        let product = Product::holding(&self.plan)?;
        Some(Selection {
            product,
            tier: Some(self.plan.clone()),
            seats: self.seats.unwrap_or(MIN_SEATS),
            period: Period::of(&self.interval)?,
        })
    }
}
