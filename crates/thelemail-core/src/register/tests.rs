use std::sync::Mutex;

use serde_json::{Value, json};
use thelemail_i18n::messages as m;

use super::plans::{self, Order, Period, Product, Selection};
use super::*;
use crate::api::billing::{BillingInterval, PlanCatalog, WorkspaceType};
use crate::opaque_server::Server;
use crate::stub::{Seen, Stub, error, json as reply};

const EMAIL: &str = "nora.vale@temail.test";
const PASSWORD: &str = "a long and sturdy passphrase";

#[test]
fn handles_follow_the_signup_pattern() {
    for ok in ["ada", "nora.vale", "n0r4", "a-b_c.d", &"a".repeat(30)] {
        assert!(is_valid_handle(ok), "{ok}");
    }
    for bad in [
        "",
        "ab",
        ".ada",
        "ada.",
        "-ada",
        "Ada",
        "ad a",
        "adá",
        &"a".repeat(31),
    ] {
        assert!(!is_valid_handle(bad), "{bad}");
    }
}

#[test]
fn handle_input_is_lowercased_without_spaces() {
    assert_eq!(normalize_handle(" Nora Vale "), "noravale");
    assert_eq!(normalize_handle(&"x".repeat(40)).len(), MAX_HANDLE);
}

#[test]
fn suggestions_match_the_web_vectors() {
    assert_eq!(suggestions("ada"), ["ada.mail", "adamail", "ada.post"]);
    assert_eq!(suggestions("ada."), ["ada.mail", "adamail", "ada.post"]);
    assert_eq!(
        suggestions("ada.mail"),
        ["ada.mail.mail", "ada.mailmail", "ada.mail.post"]
    );
    assert!(suggestions("-").is_empty());
}

#[test]
fn names_are_one_to_120_characters_after_trimming() {
    assert!(is_valid_name(" Nora "));
    assert!(!is_valid_name("   "));
    assert!(is_valid_name(&"é".repeat(120)));
    assert!(!is_valid_name(&"é".repeat(121)));
}

#[test]
fn signup_sessions_are_32_hex_characters() {
    let session = new_signup_session();
    assert_eq!(session.len(), 32);
    assert!(session.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(session, new_signup_session());
}

fn catalog() -> PlanCatalog {
    serde_json::from_value(json!({"plans": [
        {"code":"team","workspaceType":"business","displayName":"Team","pricingModel":"per_mailbox","currency":"eur","yearlyAmountCents":5400,"monthlyAmountCents":600,"minSeats":3,"storageBytesPerMailbox":26843545600u64,"customDomainsLimit":5,"auditRetentionDays":90,"prioritySupport":"priority"},
        {"code":"business","workspaceType":"business","displayName":"Business","pricingModel":"per_mailbox","currency":"eur","yearlyAmountCents":8400,"monthlyAmountCents":900,"minSeats":3,"storageBytesPerMailbox":107374182400u64,"customDomainsLimit":10,"auditRetentionDays":365,"prioritySupport":"same_business_day"},
        {"code":"family","workspaceType":"family","displayName":"Family","pricingModel":"flat","currency":"eur","yearlyAmountCents":6000,"monthlyAmountCents":650,"minSeats":1,"maxSeats":6,"storageBytesPerMailbox":10737418240u64,"customDomainsLimit":2,"auditRetentionDays":30,"prioritySupport":"none"},
        {"code":"family_plus","workspaceType":"family","displayName":"Family Plus","pricingModel":"flat","currency":"eur","yearlyAmountCents":9600,"monthlyAmountCents":1000,"minSeats":1,"maxSeats":6,"storageBytesPerMailbox":32212254720u64,"customDomainsLimit":4,"auditRetentionDays":30,"prioritySupport":"none"},
        {"code":"personal","workspaceType":"personal","displayName":"Personal","pricingModel":"flat","currency":"eur","yearlyAmountCents":2400,"monthlyAmountCents":300,"minSeats":1,"maxSeats":1,"storageBytesPerMailbox":16106127360u64,"customDomainsLimit":1,"auditRetentionDays":30,"prioritySupport":"none"},
        {"code":"personal_plus","workspaceType":"personal","displayName":"Personal Plus","pricingModel":"flat","currency":"eur","yearlyAmountCents":4800,"monthlyAmountCents":500,"minSeats":1,"maxSeats":1,"storageBytesPerMailbox":53687091200u64,"customDomainsLimit":3,"auditRetentionDays":30,"prioritySupport":"none"}
    ]}))
    .unwrap()
}

#[test]
fn prices_format_like_the_web() {
    assert_eq!(plans::eur(2400), "€24");
    assert_eq!(plans::eur(650), "€6.50");
    assert_eq!(plans::eur(450), "€4.50");
    let c = catalog();
    let team = c.plan(&PlanCode::Team).unwrap();
    let family = c.plan(&PlanCode::Family).unwrap();
    let personal = c.plan(&PlanCode::Personal).unwrap();
    assert_eq!(plans::per_month_cents(team, Period::Year), 450);
    assert_eq!(plans::per_month_cents(family, Period::Year), 500);
    assert_eq!(plans::per_month_cents(family, Period::Month), 650);
    assert_eq!(plans::saving_percent(personal), 33);
    assert_eq!(plans::saving_percent(family), 23);
    assert_eq!(plans::saving_percent(team), 25);
}

#[test]
fn per_mailbox_totals_multiply_by_seats() {
    let c = catalog();
    let mut sel = Selection::default();
    sel.pick_product(Product::Business);
    sel.pick_tier(PlanCode::Team);
    sel.set_seats(5);
    assert_eq!(
        plans::total_cents(c.plan(&PlanCode::Team).unwrap(), &sel),
        27000
    );
    sel.set_seats(1);
    assert_eq!(sel.seats, plans::MIN_SEATS);
    sel.set_seats(99);
    assert_eq!(sel.seats, plans::MAX_SEATS);
    sel.pick_tier(PlanCode::Family);
    assert_eq!(sel.tier, Some(PlanCode::Team));
}

#[test]
fn tier_rows_come_from_the_catalog() {
    let c = catalog();
    let rows = plans::tier_rows(c.plan(&PlanCode::Family).unwrap());
    let values: Vec<&str> = rows.iter().map(|(_, v)| v.as_str()).collect();
    assert_eq!(
        values,
        [
            m::auth_plan_value_up_to(6).as_str(),
            m::auth_plan_value_gb(10).as_str(),
            "2",
            m::auth_plan_value_unlimited()
        ]
    );
    let business = plans::tier_rows(c.plan(&PlanCode::Business).unwrap());
    assert_eq!(business[0].1, m::auth_plan_value_gb(100));
    assert_eq!(business[4].1, m::auth_plan_value_retention_one_year());
    assert_eq!(business[5].1, m::auth_plan_value_same_business_day());
    let team = plans::tier_rows(c.plan(&PlanCode::Team).unwrap());
    assert_eq!(team[4].1, m::auth_plan_value_retention_days(90));
    assert!(plans::offered(&c));
}

#[test]
fn orders_round_trip_through_the_query() {
    let mut sel = Selection::default();
    sel.pick_product(Product::Business);
    sel.pick_tier(PlanCode::Business);
    sel.period = Period::Month;
    sel.set_seats(7);
    let order = sel.order().unwrap();
    let query = order.query();
    let get = |k: &str| query.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
    assert_eq!(Order::from_query(get), Some(order.clone()));
    assert_eq!(order.selection(), Some(sel));
    let personal = Selection {
        tier: Some(PlanCode::PersonalPlus),
        ..Selection::default()
    }
    .order()
    .unwrap();
    assert_eq!(personal.seats, None);
    assert_eq!(personal.kind, WorkspaceType::Personal);
    assert_eq!(personal.interval, BillingInterval::Year);
}

#[test]
fn invalid_orders_are_refused() {
    let cases: [&[(&str, &str)]; 6] = [
        &[("interval", "year"), ("type", "personal")],
        &[("plan", "free"), ("interval", "year"), ("type", "personal")],
        &[
            ("plan", "personal"),
            ("interval", "week"),
            ("type", "personal"),
        ],
        &[("plan", "personal"), ("interval", "year"), ("type", "solo")],
        &[
            ("plan", "team"),
            ("interval", "year"),
            ("type", "business"),
            ("seats", "0"),
        ],
        &[
            ("plan", "team"),
            ("interval", "year"),
            ("type", "business"),
            ("seats", "1001"),
        ],
    ];
    for case in cases {
        let get = |k: &str| case.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
        assert_eq!(Order::from_query(get), None, "{case:?}");
    }
}

fn challenge() -> Value {
    json!({
        "parameters": {
            "algorithm": "PBKDF2/SHA-256",
            "nonce": "515273eca48095b0c64945aa",
            "salt": "7eb2b73ed6f1b0fedc2049e0",
            "cost": 100,
            "keyLength": 32,
            "keyPrefix": "00",
            "expiresAt": 4102444800u64,
            "data": { "p": "register" }
        },
        "signature": "b54f4015c02f1b10db2224685389853fc691a066a6b26f8f596ea1b1eccff8fe"
    })
}

fn body(seen: &Seen) -> Value {
    serde_json::from_str(&seen.body).unwrap_or(Value::Null)
}

type Extra = dyn Fn(&Seen, usize) -> Option<String> + Send + Sync;

struct Fixture {
    core: Arc<Core>,
    stub: Stub,
    account: String,
    _server: Arc<Server>,
}

async fn fixture(
    extra: impl Fn(&Seen, usize) -> Option<String> + Send + Sync + 'static,
) -> Fixture {
    let server = Arc::new(Server::start());
    let answering = server.clone();
    let account = uuid::Uuid::new_v4().to_string();
    let id = account.clone();
    let registered: Arc<Mutex<Option<Value>>> = Arc::default();
    let extra: Arc<Extra> = Arc::new(extra);
    let stub = Stub::start(move |seen, hit| {
        if let Some(answer) = extra(seen, hit) {
            return answer;
        }
        match seen.path.as_str() {
            "/v1/auth/registration/challenge" => reply("200 OK", &challenge().to_string()),
            "/v1/auth/registration/init" => {
                let response = answering.ask(json!({
                    "op": "register", "accountId": id,
                    "message": body(seen)["registrationRequest"], "recovery": false
                }));
                reply(
                    "200 OK",
                    &json!({"registrationId": "r1", "accountId": id, "registrationResponse": response, "ttlSeconds": 600}).to_string(),
                )
            }
            "/v1/auth/register" => {
                *registered.lock().unwrap() = Some(body(seen));
                reply("200 OK", r#"{"status":"accepted"}"#)
            }
            "/v1/workspace-invites/register-and-accept" => {
                *registered.lock().unwrap() = Some(body(seen));
                reply("201 Created", r#"{"accountId":"ignored"}"#)
            }
            "/v1/auth/login/init" => {
                let Some(account) = registered.lock().unwrap().clone() else {
                    return error("401 Unauthorized", "invalid_credentials");
                };
                let ke2 = answering.ask(json!({
                    "op": "login", "accountId": id, "message": body(seen)["ke1"],
                    "record": account["opaqueRecord"], "recovery": false
                }));
                reply(
                    "200 OK",
                    &json!({"challengeId": "c1", "challengeTtlSeconds": 60, "accountId": id, "ke2": ke2}).to_string(),
                )
            }
            "/v1/auth/login/complete" => {
                let account = registered.lock().unwrap().clone().unwrap();
                reply(
                    "200 OK",
                    &json!({
                        "accessToken": "access", "tokenType": "Bearer", "expiresInSeconds": 900,
                        "accountId": id, "csrfToken": "csrf",
                        "encryptedPrivateKey": account["encryptedPrivateKey"],
                        "wrappedMasterKey": account["wrappedMasterKey"],
                        "masterKeyId": account["masterKeyId"],
                        "opaqueParamsVersion": account["opaqueParamsVersion"]
                    })
                    .to_string(),
                )
            }
            "/v1/me" => reply(
                "200 OK",
                &json!({
                    "accountId": id, "email": EMAIL, "fullName": "Nora Vale",
                    "status": "active", "createdAt": "t", "keyFingerprint": "ab", "keyVersion": 1
                })
                .to_string(),
            ),
            _ => error("404 Not Found", "not_found"),
        }
    })
    .await;
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    Fixture {
        core,
        stub,
        account,
        _server: server,
    }
}

fn account(plan: Option<PlanCode>) -> NewAccount {
    NewAccount {
        email: EMAIL.to_owned(),
        full_name: "  Nora Vale ".to_owned(),
        password: Zeroizing::new(PASSWORD.to_owned()),
        plan,
        remember: false,
    }
}

async fn run(f: &Fixture, plan: Option<PlanCode>) -> (Result<Created, RegisterError>, Vec<Stage>) {
    let stages: Arc<Mutex<Vec<Stage>>> = Arc::default();
    let seen = stages.clone();
    let proofs = Proofs::default();
    let (_tx, rx) = watch::channel(false);
    let outcome = create(
        &f.core,
        &proofs,
        &account(plan),
        Via::Signup {
            session: "0123456789abcdef0123456789abcdef",
        },
        rx,
        &move |s| seen.lock().unwrap().push(s),
    )
    .await;
    let stages = stages.lock().unwrap().clone();
    (outcome, stages)
}

fn last(stub: &Stub, path: &str) -> Seen {
    stub.requests()
        .into_iter()
        .rev()
        .find(|s| s.path == path)
        .unwrap_or_else(|| panic!("no request to {path}"))
}

#[tokio::test]
async fn a_new_account_is_registered_and_signed_in() {
    let f = fixture(|_, _| None).await;
    let (outcome, stages) = run(&f, Some(PlanCode::PersonalPlus)).await;
    let Ok(Created::SignedIn(signed)) = outcome else {
        panic!("expected a signed-in account, got {outcome:?}");
    };
    assert_eq!(signed.account_id, f.account);
    assert_eq!(stages, [Stage::Keys, Stage::Account, Stage::Opening]);
    let init = body(&last(&f.stub, "/v1/auth/registration/init"));
    assert_eq!(init["email"], EMAIL);
    assert!(init["proof"].as_str().is_some_and(|p| !p.is_empty()));
    let register = last(&f.stub, "/v1/auth/register");
    assert_eq!(
        register.header("X-Signup-Session"),
        Some("0123456789abcdef0123456789abcdef")
    );
    let sent = body(&register);
    assert_eq!(sent["fullName"], "Nora Vale");
    assert_eq!(sent["source"], "desktop-register");
    assert_eq!(sent["plan"], "personal_plus");
    assert_eq!(sent["registrationId"], "r1");
    assert!(
        sent["publicKey"]
            .as_str()
            .is_some_and(|k| k.contains("PUBLIC KEY"))
    );
    assert!(f.core.auth().has_token(&f.account));
    assert_eq!(
        f.core.accounts().active().as_deref(),
        Some(f.account.as_str())
    );
}

async fn invited(f: &Fixture) -> Result<Created, RegisterError> {
    let (_tx, rx) = watch::channel(false);
    create(
        &f.core,
        &Proofs::default(),
        &account(None),
        Via::Invite { token: "inv-1" },
        rx,
        &|_| {},
    )
    .await
}

#[tokio::test]
async fn an_invite_registers_through_the_invite_and_signs_in() {
    let f = fixture(|_, _| None).await;
    let outcome = invited(&f).await;
    let Ok(Created::SignedIn(signed)) = outcome else {
        panic!("expected a signed-in account, got {outcome:?}");
    };
    assert_eq!(signed.account_id, f.account);
    assert_eq!(f.stub.hits("/v1/auth/register"), 0);
    let sent = body(&last(&f.stub, "/v1/workspace-invites/register-and-accept"));
    assert_eq!(sent["token"], "inv-1");
    assert_eq!(sent["email"], EMAIL);
    assert_eq!(sent["fullName"], "Nora Vale");
    assert_eq!(sent["registrationId"], "r1");
    assert!(sent.get("source").is_none());
    assert!(sent.get("plan").is_none());
    assert!(f.core.auth().has_token(&f.account));
}

#[tokio::test]
async fn a_paused_policy_stops_registration_before_any_request() {
    let f = fixture(|_, _| None).await;
    f.core.policy().hold(crate::policy::Standing::NeedsReset);
    assert_eq!(invited(&f).await, Err(RegisterError::Paused));
    assert_eq!(f.stub.hits("/v1/workspace-invites/register-and-accept"), 0);
}

#[tokio::test]
async fn an_invite_that_can_no_longer_be_used_is_reported_as_such() {
    let f = fixture(|seen, _| {
        (seen.path == "/v1/workspace-invites/register-and-accept")
            .then(|| error("409 Conflict", "invite_not_acceptable"))
    })
    .await;
    assert_eq!(invited(&f).await, Err(RegisterError::InviteUnavailable));
    assert_eq!(f.stub.hits("/v1/auth/login/init"), 0);
}

#[tokio::test]
async fn a_free_account_sends_no_plan() {
    let f = fixture(|_, _| None).await;
    let (outcome, _) = run(&f, None).await;
    assert!(matches!(outcome, Ok(Created::SignedIn(_))));
    assert!(
        body(&last(&f.stub, "/v1/auth/register"))
            .get("plan")
            .is_none()
    );
}

#[tokio::test]
async fn a_taken_address_stops_before_any_key_is_sent() {
    let f = fixture(|seen, _| {
        (seen.path == "/v1/auth/registration/challenge")
            .then(|| error("409 Conflict", "address_taken"))
    })
    .await;
    let (outcome, _) = run(&f, None).await;
    assert_eq!(outcome, Err(RegisterError::AddressTaken));
    assert_eq!(f.stub.hits("/v1/auth/registration/init"), 0);
    assert_eq!(f.stub.hits("/v1/auth/register"), 0);
}

#[tokio::test]
async fn a_rejected_proof_is_solved_again_once() {
    let f = fixture(|seen, hit| {
        (seen.path == "/v1/auth/registration/init" && hit == 1)
            .then(|| error("422 Unprocessable Entity", "proof_reused"))
    })
    .await;
    let (outcome, _) = run(&f, None).await;
    assert!(matches!(outcome, Ok(Created::SignedIn(_))));
    assert_eq!(f.stub.hits("/v1/auth/registration/init"), 2);
    assert_eq!(f.stub.hits("/v1/auth/registration/challenge"), 2);
}

#[tokio::test]
async fn a_busy_server_is_reported_as_busy() {
    let f = fixture(|seen, _| {
        (seen.path == "/v1/auth/registration/init")
            .then(|| error("429 Too Many Requests", "rate_limited"))
    })
    .await;
    let (outcome, _) = run(&f, None).await;
    assert_eq!(outcome, Err(RegisterError::Busy));
}

#[tokio::test]
async fn a_silently_refused_signup_asks_to_sign_in() {
    let f = fixture(|seen, _| match seen.path.as_str() {
        "/v1/auth/register" => Some(reply("202 Accepted", r#"{"status":"accepted"}"#)),
        "/v1/auth/login/init" => Some(error("401 Unauthorized", "invalid_credentials")),
        _ => None,
    })
    .await;
    let (outcome, _) = run(&f, None).await;
    assert_eq!(outcome, Ok(Created::SignIn));
    assert!(!f.core.auth().has_token(&f.account));
}

#[tokio::test]
async fn availability_offers_free_suggestions() {
    let f = fixture(|seen, _| {
        seen.path
            .starts_with("/v1/auth/address-available")
            .then(|| {
                let free = seen.path.ends_with("=ada.mail") || seen.path.ends_with("=ada.post");
                reply("200 OK", &json!({ "available": free }).to_string())
            })
    })
    .await;
    assert_eq!(
        check_handle(&f.core, "ada", "s").await,
        HandleCheck::Taken(vec!["ada.mail".into(), "ada.post".into()])
    );
    assert_eq!(
        check_handle(&f.core, "ada.mail", "s").await,
        HandleCheck::Available
    );
    let asked = last(&f.stub, "/v1/auth/address-available?localPart=ada.mail");
    assert_eq!(asked.header("X-Signup-Session"), Some("s"));
}

#[tokio::test]
async fn an_unreachable_availability_check_does_not_block() {
    let f = fixture(|seen, _| {
        seen.path
            .starts_with("/v1/auth/address-available")
            .then(|| error("503 Service Unavailable", "service_unavailable"))
    })
    .await;
    assert_eq!(
        check_handle(&f.core, "ada", "s").await,
        HandleCheck::Unknown
    );
}

#[tokio::test]
async fn a_prepared_proof_is_used_for_the_same_address() {
    let f = fixture(|_, _| None).await;
    let proofs = Proofs::default();
    proofs.prepare(&Handle::current(), &f.core, "other@temail.test");
    proofs.prepare(&Handle::current(), &f.core, EMAIL);
    proofs.prepare(&Handle::current(), &f.core, EMAIL);
    let (_tx, rx) = watch::channel(false);
    let outcome = create(
        &f.core,
        &proofs,
        &account(None),
        Via::Signup { session: "s" },
        rx,
        &|_| {},
    )
    .await;
    assert!(matches!(outcome, Ok(Created::SignedIn(_))));
    let asked: Vec<Value> = f
        .stub
        .requests()
        .iter()
        .filter(|s| s.path == "/v1/auth/registration/challenge")
        .map(body)
        .collect();
    assert_eq!(asked.last().map(|b| b["email"].clone()), Some(json!(EMAIL)));
    assert_eq!(asked.iter().filter(|b| b["email"] == EMAIL).count(), 1);
}
