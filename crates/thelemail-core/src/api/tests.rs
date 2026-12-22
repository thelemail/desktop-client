use std::time::Duration;

use thelemail_api::Net;
use tokio::sync::broadcast;

use super::*;
use crate::CoreEvent;
use crate::stub::{ACCOUNT, Stub, error, json, no_content, refreshed, with_headers};

struct Rig {
    stub: Stub,
    net: Net,
    auth: Auth,
    events: broadcast::Receiver<CoreEvent>,
}

impl Rig {
    async fn new(
        route: impl Fn(&crate::stub::Seen, usize) -> String + Send + Sync + 'static,
    ) -> Self {
        let stub = Stub::start(route).await;
        let net = Net::new(stub.config()).expect("net");
        let (tx, events) = broadcast::channel(16);
        Self {
            stub,
            net,
            auth: Auth::new(tx),
            events,
        }
    }

    fn api(&self) -> Api<'_> {
        Api::new(&self.net, &self.auth)
    }

    fn signed_in(self, token: &str) -> Self {
        self.auth
            .adopt(ACCOUNT, token, Duration::from_secs(900), None);
        self
    }
}

fn bearer(seen: &crate::stub::Seen) -> &str {
    seen.header("authorization").unwrap_or_default()
}

#[tokio::test]
async fn every_call_carries_the_desktop_binding_and_a_stable_device() {
    let rig = Rig::new(|_, _| json("200 OK", "{}")).await.signed_in("t1");
    let call = || Call::get("/v1/me").header("X-Client", "web");
    rig.api().empty(ACCOUNT, call()).await.unwrap();
    rig.api().empty(ACCOUNT, call()).await.unwrap();
    let seen = rig.stub.requests();
    assert_eq!(seen.len(), 2);
    for s in &seen {
        assert_eq!(s.header("x-client"), Some("desktop"));
        assert_eq!(
            s.header("x-client-version"),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert!(s.header("user-agent").is_some_and(|ua| {
            ua.starts_with(&format!("Thelemail/{} ", env!("CARGO_PKG_VERSION")))
        }));
        assert_eq!(s.header("x-account-id"), Some(ACCOUNT));
        assert_eq!(bearer(s), "Bearer t1");
    }
    let device = seen[0].header("x-device-id").unwrap();
    assert_eq!(uuid::Uuid::parse_str(device).map(|_| ()), Ok(()));
    assert_eq!(seen[1].header("x-device-id"), Some(device));
}

#[tokio::test]
async fn an_account_without_a_token_refreshes_before_its_first_call() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => refreshed("fresh"),
        _ => json("200 OK", "{}"),
    })
    .await;
    rig.api().empty(ACCOUNT, Call::get("/v1/me")).await.unwrap();
    let seen = rig.stub.requests();
    assert_eq!(seen[0].path, "/v1/auth/refresh");
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].header("authorization"), None);
    assert_eq!(seen[0].header("x-refresh-rotation"), Some("1"));
    assert_eq!(seen[0].header("x-account-id"), Some(ACCOUNT));
    assert_eq!(bearer(&seen[1]), "Bearer fresh");
}

#[tokio::test]
async fn a_token_inside_the_skew_is_renewed_first() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => refreshed("next"),
        _ => json("200 OK", "{}"),
    })
    .await;
    rig.auth
        .adopt(ACCOUNT, "old", REFRESH_SKEW - Duration::from_secs(1), None);
    rig.api().empty(ACCOUNT, Call::get("/v1/me")).await.unwrap();
    assert_eq!(rig.stub.hits("/v1/auth/refresh"), 1);
    assert_eq!(bearer(&rig.stub.requests()[1]), "Bearer next");
}

#[tokio::test]
async fn concurrent_unauthorized_calls_share_one_refresh() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => refreshed("new"),
        _ if bearer(s) == "Bearer new" => json("200 OK", "{}"),
        _ => error("401 Unauthorized", "invalid_credentials"),
    })
    .await
    .signed_in("old");
    let api = rig.api();
    let calls = (0..6).map(|i| api.empty(ACCOUNT, Call::get(format!("/v1/item/{i}"))));
    let results = futures_util::future::join_all(calls).await;
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(rig.stub.hits("/v1/auth/refresh"), 1);
}

#[tokio::test]
async fn a_refused_refresh_loses_the_session_and_stops_calling() {
    let mut rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => error("401 Unauthorized", "invalid_credentials"),
        _ => error("401 Unauthorized", "invalid_credentials"),
    })
    .await
    .signed_in("old");
    let err = rig
        .api()
        .empty(ACCOUNT, Call::get("/v1/me"))
        .await
        .unwrap_err();
    assert_eq!(err, ApiError::SessionLost);
    assert!(rig.auth.is_lost(ACCOUNT));
    assert!(matches!(
        rig.events.try_recv(),
        Ok(CoreEvent::SessionLost { ref account_id }) if account_id == ACCOUNT
    ));
    let before = rig.stub.requests().len();
    let again = rig
        .api()
        .empty(ACCOUNT, Call::get("/v1/me"))
        .await
        .unwrap_err();
    assert_eq!(again, ApiError::SessionLost);
    assert_eq!(rig.stub.requests().len(), before);
    rig.auth
        .adopt(ACCOUNT, "back", Duration::from_secs(900), None);
    assert!(!rig.auth.is_lost(ACCOUNT));
}

#[tokio::test]
async fn a_network_failure_during_refresh_is_not_a_lost_session() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => error("503 Service Unavailable", "service_unavailable"),
        _ => error("401 Unauthorized", "invalid_credentials"),
    })
    .await
    .signed_in("old");
    let err = rig
        .api()
        .empty(ACCOUNT, Call::get("/v1/me"))
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Unauthorized(_)), "{err:?}");
    assert!(!rig.auth.is_lost(ACCOUNT));
}

#[tokio::test]
async fn a_credential_check_is_never_refreshed_and_replayed() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => refreshed("new"),
        _ => error("401 Unauthorized", "invalid_credentials"),
    })
    .await
    .signed_in("old");
    let call = Call::post("/v1/2fa/step-up/opaque/confirm")
        .json(&serde_json::json!({"ke3": "x"}))
        .credential_check();
    let err = rig.api().empty(ACCOUNT, call).await.unwrap_err();
    assert_eq!(err.code(), Some(&ErrorCode::InvalidCredentials));
    assert_eq!(rig.stub.hits("/v1/2fa/step-up/opaque/confirm"), 1);
    assert_eq!(rig.stub.hits("/v1/auth/refresh"), 0);
}

#[tokio::test]
async fn a_call_still_refused_after_refresh_is_not_retried_again() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => refreshed("new"),
        _ => error("401 Unauthorized", "invalid_credentials"),
    })
    .await
    .signed_in("old");
    let err = rig
        .api()
        .empty(ACCOUNT, Call::get("/v1/me"))
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Unauthorized(_)));
    assert_eq!(rig.stub.hits("/v1/me"), 2);
    assert_eq!(rig.stub.hits("/v1/auth/refresh"), 1);
}

#[tokio::test]
async fn a_step_up_grant_is_minted_once_and_bound_to_the_request() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/step-up/grants" => json("200 OK", r#"{"grant":"g-1"}"#),
        _ if s.header("x-step-up-grant") == Some("g-1") => no_content(),
        _ => error("403 Forbidden", "step_up_grant_required"),
    })
    .await
    .signed_in("t");
    let body = serde_json::json!({"enabled": true});
    rig.api()
        .empty(ACCOUNT, Call::put("/v1/account/thing?x=1").json(&body))
        .await
        .unwrap();
    let seen = rig.stub.requests();
    let grant = seen
        .iter()
        .find(|s| s.path == "/v1/auth/step-up/grants")
        .unwrap();
    let asked: serde_json::Value = serde_json::from_str(&grant.body).unwrap();
    use base64::Engine;
    use sha2::Digest;
    let digest = base64::engine::general_purpose::STANDARD
        .encode(sha2::Sha256::digest(serde_json::to_string(&body).unwrap()));
    assert_eq!(
        asked,
        serde_json::json!({"method": "PUT", "path": "/v1/account/thing", "bodyDigest": digest})
    );
}

#[tokio::test]
async fn a_refused_granted_retry_does_not_ask_twice() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/step-up/grants" => json("200 OK", r#"{"grant":"g"}"#),
        _ => error("403 Forbidden", "step_up_grant_required"),
    })
    .await
    .signed_in("t");
    let err = rig
        .api()
        .empty(ACCOUNT, Call::delete("/v1/thing"))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Some(&ErrorCode::StepUpGrantRequired));
    assert_eq!(rig.stub.hits("/v1/auth/step-up/grants"), 1);
    assert_eq!(rig.stub.hits("/v1/thing"), 2);
}

#[tokio::test]
async fn lifecycle_refusals_ask_for_a_profile_reload() {
    let rig = Rig::new(|_, _| error("403 Forbidden", "read_only"))
        .await
        .signed_in("t");
    let mut lifecycle = rig.auth.take_lifecycle().unwrap();
    let err = rig
        .api()
        .empty(ACCOUNT, Call::post("/v1/x"))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Some(&ErrorCode::ReadOnly));
    assert_eq!(lifecycle.try_recv().ok().as_deref(), Some(ACCOUNT));
}

#[tokio::test]
async fn rate_limits_carry_the_retry_after_header() {
    let rig = Rig::new(|_, _| {
        with_headers(
            "429 Too Many Requests",
            "Retry-After: 9",
            r#"{"error":{"code":"rate_limited","message":"slow"}}"#,
        )
    })
    .await
    .signed_in("t");
    let err = rig
        .api()
        .empty(ACCOUNT, Call::get("/v1/x"))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        ApiError::RateLimited {
            retry_after: Some(9),
            ..
        }
    ));
}

#[tokio::test]
async fn csrf_goes_only_where_asked_once_a_refresh_supplied_it() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => refreshed("t"),
        _ => no_content(),
    })
    .await;
    rig.api().empty(ACCOUNT, Call::get("/v1/a")).await.unwrap();
    rig.api()
        .empty(ACCOUNT, Call::post("/v1/auth/logout").anonymous().csrf())
        .await
        .unwrap();
    let seen = rig.stub.requests();
    assert_eq!(seen[1].header("x-csrf-token"), None);
    assert_eq!(seen[2].header("x-csrf-token"), Some("csrf-t"));
    assert_eq!(seen[2].header("authorization"), None);
}

#[tokio::test]
async fn paths_must_stay_on_the_api_origin() {
    let rig = Rig::new(|_, _| no_content()).await.signed_in("t");
    for path in ["v1/me", "//evil.test/v1/me", "https://evil.test/v1/me"] {
        let err = rig.api().empty(ACCOUNT, Call::get(path)).await.unwrap_err();
        assert_eq!(err, ApiError::Request, "{path}");
    }
    let err = rig
        .api()
        .empty("not-an-id", Call::get("/v1/me"))
        .await
        .unwrap_err();
    assert_eq!(err, ApiError::Request);
    assert!(rig.stub.requests().is_empty());
}

#[tokio::test]
async fn a_public_call_names_no_account_and_sends_no_token() {
    let rig = Rig::new(|_, _| json("200 OK", r#"{"challengeId":"c"}"#))
        .await
        .signed_in("t");
    let v: serde_json::Value = rig
        .api()
        .public(Call::post("/v1/auth/login/init").json(&serde_json::json!({"email": "a"})))
        .await
        .unwrap();
    assert_eq!(v["challengeId"], "c");
    let seen = &rig.stub.requests()[0];
    assert_eq!(seen.header("x-account-id"), None);
    assert_eq!(seen.header("authorization"), None);
    assert_eq!(seen.header("x-client"), Some("desktop"));
    assert_eq!(
        seen.header("x-client-version"),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert!(seen.header("x-device-id").is_some());
}

#[tokio::test]
async fn signing_in_again_wakes_whoever_waits_on_a_lost_session() {
    let rig = Rig::new(|_, _| error("401 Unauthorized", "invalid_credentials")).await;
    let revived = rig.auth.revived(ACCOUNT);
    assert_eq!(
        rig.api().empty(ACCOUNT, Call::get("/v1/me")).await,
        Err(ApiError::SessionLost)
    );
    let waiter = tokio::spawn(async move { revived.notified().await });
    tokio::task::yield_now().await;
    rig.auth.adopt(ACCOUNT, "t", Duration::from_secs(900), None);
    tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("woken in time")
        .unwrap();
}

#[tokio::test]
async fn the_server_half_is_fetched_without_a_bearer_but_with_csrf() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => refreshed("t"),
        _ => json("200 OK", r#"{"serverHalf":"aGFsZg=="}"#),
    })
    .await;
    rig.auth.fresh(&rig.net, ACCOUNT).await.unwrap();
    let half = session::persistent_half(rig.api(), ACCOUNT).await.unwrap();
    assert_eq!(half.as_str(), "aGFsZg==");
    let seen = rig.stub.requests();
    assert_eq!(seen[1].path, "/v1/auth/session/persistent-half");
    assert_eq!(seen[1].method, "POST");
    assert_eq!(seen[1].header("authorization"), None);
    assert_eq!(seen[1].header("x-csrf-token"), Some("csrf-t"));
}

#[tokio::test]
async fn a_refused_server_half_does_not_lose_the_session() {
    let rig = Rig::new(|_, _| error("401 Unauthorized", "invalid_credentials"))
        .await
        .signed_in("t");
    let err = session::persistent_half(rig.api(), ACCOUNT)
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Unauthorized(_)), "{err:?}");
    assert!(!rig.auth.is_lost(ACCOUNT));
    assert_eq!(rig.stub.hits("/v1/auth/refresh"), 0);
}

#[tokio::test]
async fn expiry_is_reported_per_account() {
    let rig = Rig::new(|_, _| json("200 OK", "{}")).await;
    rig.auth.adopt(ACCOUNT, "t", Duration::from_secs(120), None);
    let left = rig.auth.expires_in(ACCOUNT).unwrap();
    assert!(left > Duration::from_secs(110) && left <= Duration::from_secs(120));
    assert_eq!(rig.auth.expires_in("other"), None);
}

#[tokio::test]
async fn reauthentication_asks_once_and_replays_the_call() {
    let rig = Rig::new(|_, hit| {
        if hit == 1 {
            error("403 Forbidden", "reauthentication_required")
        } else {
            json("200 OK", "{}")
        }
    })
    .await
    .signed_in("t");
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = asked.clone();
    rig.auth
        .set_reauth(Some(std::sync::Arc::new(move |id: String| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async move { id == ACCOUNT })
        })));
    rig.api()
        .empty(ACCOUNT, Call::post("/v1/me/keys"))
        .await
        .unwrap();
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(rig.stub.hits("/v1/me/keys"), 2);
}

#[tokio::test]
async fn without_a_reauth_prompt_the_refusal_stands() {
    let rig = Rig::new(|_, _| error("403 Forbidden", "reauthentication_required"))
        .await
        .signed_in("t");
    let err = rig
        .api()
        .empty(ACCOUNT, Call::post("/v1/me/keys"))
        .await
        .unwrap_err();
    assert_eq!(err.code(), Some(&ErrorCode::ReauthenticationRequired));
    assert_eq!(rig.stub.hits("/v1/me/keys"), 1);
}

#[tokio::test]
async fn a_declined_reauth_is_not_replayed() {
    let rig = Rig::new(|_, _| error("403 Forbidden", "reauthentication_required"))
        .await
        .signed_in("t");
    rig.auth
        .set_reauth(Some(std::sync::Arc::new(|_| Box::pin(async { false }))));
    assert!(
        rig.api()
            .empty(ACCOUNT, Call::post("/v1/me/keys"))
            .await
            .is_err()
    );
    assert_eq!(rig.stub.hits("/v1/me/keys"), 1);
}

#[test]
fn list_params_follow_the_web_query_string() {
    let params = messages::ListParams {
        direction: Some("sent"),
        mailbox: Some("inbox"),
        unread: true,
        label_ids: vec!["a".into(), "b".into()],
        direct: true,
        cursor: Some("c 1".into()),
        limit: 50,
        ..Default::default()
    };
    assert_eq!(
        params.query(),
        "direction=sent&mailbox=inbox&unread=true&labelIds=a%2Cb&descendants=false&sort=newest&cursor=c+1&limit=50"
    );
}

#[tokio::test]
async fn threads_never_carry_a_direction() {
    let rig = Rig::new(|_, _| json("200 OK", r#"{"items":[]}"#))
        .await
        .signed_in("t");
    let params = messages::ListParams {
        direction: Some("received"),
        mailbox: Some("inbox"),
        limit: 50,
        ..Default::default()
    };
    messages::list_threads(rig.api(), ACCOUNT, &params)
        .await
        .expect("threads");
    assert_eq!(
        rig.stub.requests()[0].path,
        "/v1/threads?mailbox=inbox&sort=newest&limit=50"
    );
}

#[tokio::test]
async fn a_refused_move_to_inbox_reads_as_missing() {
    let rig = Rig::new(|_, _| {
        json(
            "200 OK",
            r#"{"results":[{"messageId":"m1","outcome":"not_found"}]}"#,
        )
    })
    .await
    .signed_in("t");
    let err = messages::move_to_inbox(rig.api(), ACCOUNT, "m1")
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)));
    let seen = &rig.stub.requests()[0];
    assert_eq!(seen.path, "/v1/mail/batch/move");
    assert_eq!(seen.body, r#"{"messageIds":["m1"],"destination":"inbox"}"#);
}

#[tokio::test]
async fn an_outdated_client_is_flagged_once() {
    let mut rig = Rig::new(|_, _| error("426 Upgrade Required", "client_update_required"))
        .await
        .signed_in("t1");
    assert!(!rig.auth.update_required());
    for _ in 0..2 {
        let err = rig
            .api()
            .empty(ACCOUNT, Call::post("/v1/messages"))
            .await
            .unwrap_err();
        assert_eq!(err.code(), Some(&ErrorCode::ClientUpdateRequired));
        assert_eq!(
            crate::send::SendError::from_api(&err),
            crate::send::SendError::UpdateRequired
        );
    }
    assert!(rig.auth.update_required());
    assert!(matches!(
        rig.events.try_recv(),
        Ok(CoreEvent::ClientUpdateRequired)
    ));
    assert!(rig.events.try_recv().is_err());
}

const DOMAIN_DETAIL: &str = r#"{"domain":{"id":"d1","workspaceId":"w1","domain":"calloway.test","status":"owned","addressCount":0,"createdAt":"x","updatedAt":"x","ownershipVerifiedAt":"2026-12-01T10:00:00Z","lastError":"dkim_missing","actionableStage":"sending","check":{"stage":"sending","state":"running","startedAt":"2026-12-01T10:00:00Z","deadlineAt":"2026-12-03T10:00:00Z","attempts":2,"lastCheckedAt":null,"nextCheckAt":"2026-12-01T10:05:00Z","result":"spf_mismatch"}},"records":[{"kind":"dkim","phase":"sending","type":"CNAME","host":"a._domainkey.calloway.test","value":"a.dkim.thelemail.test","required":true,"status":"missing","verifiedAt":null},{"kind":"wkd","phase":"sending","type":"CNAME","host":"openpgpkey.calloway.test","value":"wkd.thelemail.test","required":false,"status":"ok","verifiedAt":"2026-12-01T10:00:00Z"}]}"#;

#[tokio::test]
async fn a_new_domain_is_posted_to_its_workspace() {
    let rig = Rig::new(|_, _| json("201 Created", DOMAIN_DETAIL))
        .await
        .signed_in("t");
    let made = domains::create(rig.api(), ACCOUNT, "w 1", "calloway.test")
        .await
        .expect("created");
    let seen = &rig.stub.requests()[0];
    assert_eq!(seen.method, "POST");
    assert_eq!(seen.path, "/v1/workspaces/w+1/domains");
    assert_eq!(seen.body, r#"{"domain":"calloway.test"}"#);
    assert_eq!(made.domain.id, "d1");
    assert_eq!(
        made.domain.actionable_stage,
        Some(domains::CheckStage::Sending)
    );
    assert_eq!(
        made.domain.last_error,
        Some(domains::CheckResult::DkimMissing)
    );
    let check = made.domain.check.expect("check");
    assert_eq!(check.result, Some(domains::CheckResult::SpfMismatch));
    assert_eq!(check.next_check_at.as_deref(), Some("2026-12-01T10:05:00Z"));
    assert_eq!(check.attempts, 2);
    assert_eq!(made.records.len(), 2);
    assert_eq!(made.records[0].record_type, domains::RecordType::Cname);
    assert_eq!(made.records[0].status, domains::RecordStatus::Missing);
    assert!(!made.records[1].required);
}

#[tokio::test]
async fn a_check_names_its_stage() {
    let rig = Rig::new(|_, _| json("200 OK", DOMAIN_DETAIL))
        .await
        .signed_in("t");
    domains::start_check(
        rig.api(),
        ACCOUNT,
        "w1",
        "d1",
        &domains::CheckStage::Routing,
    )
    .await
    .expect("check");
    let seen = &rig.stub.requests()[0];
    assert_eq!(seen.method, "POST");
    assert_eq!(seen.path, "/v1/workspaces/w1/domains/d1/checks");
    assert_eq!(seen.body, r#"{"stage":"routing"}"#);
}

#[tokio::test]
async fn a_domain_is_read_and_removed_by_id() {
    let rig = Rig::new(|req, _| {
        if req.method == "DELETE" {
            no_content()
        } else {
            json("200 OK", DOMAIN_DETAIL)
        }
    })
    .await
    .signed_in("t");
    domains::get(rig.api(), ACCOUNT, "w1", "d1")
        .await
        .expect("detail");
    domains::delete(rig.api(), ACCOUNT, "w1", "d1")
        .await
        .expect("removed");
    let seen = rig.stub.requests();
    assert_eq!(seen[0].method, "GET");
    assert_eq!(seen[0].path, "/v1/workspaces/w1/domains/d1");
    assert_eq!(seen[1].method, "DELETE");
    assert_eq!(seen[1].path, "/v1/workspaces/w1/domains/d1");
}

const ISSUED: &str = r#"{"invite":{"id":"i1","workspaceId":"w1","kind":"provision","customDomainId":"d1","email":"ada@calloway.test","role":"admin","createdAt":"x","expiresAt":"2026-12-12T10:00:00Z","deliverTo":"ada@elsewhere.test"},"token":"tok"}"#;

const INVITES: &str = r#"{"invites":[{"id":"i1","workspaceId":"w1","kind":"join","inviteeAccountId":"a2","email":"bo@thelemail.test","role":"member","createdAt":"x","expiresAt":"2026-12-12T10:00:00Z"}]}"#;

#[tokio::test]
async fn a_domain_invite_posts_the_mailbox_it_provisions() {
    let rig = Rig::new(|_, _| json("201 Created", ISSUED))
        .await
        .signed_in("t");
    let input = workspaces::DomainInvite {
        custom_domain_id: "d1",
        local_part: "ada",
        role: &workspaces::MemberRole::Admin,
        deliver_to: Some("ada@elsewhere.test"),
    };
    let issued = workspaces::invite(rig.api(), ACCOUNT, "w1", &input)
        .await
        .expect("invited");
    let seen = &rig.stub.requests()[0];
    assert_eq!(seen.method, "POST");
    assert_eq!(seen.path, "/v1/workspaces/w1/invites");
    assert_eq!(
        seen.body,
        r#"{"customDomainId":"d1","localPart":"ada","role":"admin","deliverTo":"ada@elsewhere.test"}"#
    );
    assert_eq!(issued.token, "tok");
    assert_eq!(issued.invite.kind, workspaces::InviteKind::Provision);
    assert_eq!(issued.invite.role, workspaces::MemberRole::Admin);
}

#[tokio::test]
async fn member_calls_reach_their_paths() {
    let rig = Rig::new(|req, _| match (req.method.as_str(), req.path.as_str()) {
        ("DELETE", _) => no_content(),
        ("PATCH", "/v1/me/workspace") | ("POST", "/v1/me/workspace/leave") => json(
            "200 OK",
            r#"{"id":"w1","ownerAccountId":"o","name":"Calloways","type":"family"}"#,
        ),
        ("PATCH", _) => json(
            "200 OK",
            r#"{"accountId":"m1","role":"admin","email":"m@x.test","fullName":"M"}"#,
        ),
        ("GET", _) => json("200 OK", INVITES),
        _ => json("200 OK", ISSUED),
    })
    .await
    .signed_in("t");
    let api = rig.api();
    let invites = workspaces::invites(api, ACCOUNT, "w1").await.expect("list");
    assert_eq!(invites[0].id, "i1");
    workspaces::invite_to_family(api, ACCOUNT, "w1", "bo@thelemail.test")
        .await
        .expect("family");
    workspaces::resend_invite(api, ACCOUNT, "i1")
        .await
        .expect("resend");
    workspaces::revoke_invite(api, ACCOUNT, "i1")
        .await
        .expect("revoke");
    let promoted = workspaces::set_role(api, ACCOUNT, "w1", "m1", &workspaces::MemberRole::Admin)
        .await
        .expect("role");
    assert_eq!(promoted.role, workspaces::MemberRole::Admin);
    workspaces::remove_member(api, ACCOUNT, "w1", "m1")
        .await
        .expect("remove");
    let family = workspaces::start_family(api, ACCOUNT, "Calloways")
        .await
        .expect("family");
    assert_eq!(family.name, "Calloways");
    workspaces::leave(api, ACCOUNT).await.expect("leave");
    let seen: Vec<_> = rig
        .stub
        .requests()
        .into_iter()
        .map(|s| (s.method, s.path, s.body))
        .collect();
    let want = [
        ("GET", "/v1/workspaces/w1/invites", ""),
        (
            "POST",
            "/v1/workspaces/w1/family-invites",
            r#"{"email":"bo@thelemail.test"}"#,
        ),
        ("POST", "/v1/workspace-invites/i1/resend", ""),
        ("DELETE", "/v1/workspace-invites/i1", ""),
        (
            "PATCH",
            "/v1/workspaces/w1/members/m1",
            r#"{"role":"admin"}"#,
        ),
        ("DELETE", "/v1/workspaces/w1/members/m1", ""),
        (
            "PATCH",
            "/v1/me/workspace",
            r#"{"type":"family","name":"Calloways"}"#,
        ),
        ("POST", "/v1/me/workspace/leave", ""),
    ];
    assert_eq!(seen.len(), want.len());
    for ((method, path, body), (m, p, b)) in seen.iter().zip(want) {
        assert_eq!((method.as_str(), path.as_str(), body.as_str()), (m, p, b));
    }
}

#[tokio::test]
async fn the_billing_portal_returns_its_url() {
    let rig = Rig::new(|_, _| json("200 OK", r#"{"url":"https://billing.stripe.test/p"}"#))
        .await
        .signed_in("t");
    let url = billing::portal_session(
        rig.api(),
        ACCOUNT,
        "https://app.thelemail.test/u/0/settings/account",
    )
    .await
    .expect("portal");
    assert_eq!(url, "https://billing.stripe.test/p");
    let seen = &rig.stub.requests()[0];
    assert_eq!(seen.path, "/v1/billing/portal-session");
    assert_eq!(
        seen.body,
        r#"{"returnUrl":"https://app.thelemail.test/u/0/settings/account"}"#
    );
}

#[tokio::test]
async fn a_deletion_confirm_carries_the_second_factor_and_is_never_retried() {
    let rig = Rig::new(|req, _| match req.path.as_str() {
        "/v1/me/deletion/opaque/init" => json(
            "200 OK",
            r#"{"challengeId":"c1","ke2":"k2","challengeTtlSeconds":60}"#,
        ),
        _ => error("401 Unauthorized", "invalid_credentials"),
    })
    .await
    .signed_in("t");
    let challenge = deletion::opaque_init(rig.api(), ACCOUNT, "k1")
        .await
        .expect("init");
    assert_eq!(challenge.challenge_id, "c1");
    let proof = twofactor::Proof::totp("123456");
    let refused = deletion::opaque_confirm(rig.api(), ACCOUNT, "c1", "k3", Some(&proof)).await;
    assert!(matches!(refused, Err(ApiError::Unauthorized(_))));
    let seen = rig.stub.requests();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].body, r#"{"ke1":"k1"}"#);
    assert_eq!(seen[1].path, "/v1/me/deletion/opaque/confirm");
    assert_eq!(
        seen[1].body,
        r#"{"challengeId":"c1","ke3":"k3","proof":{"method":"totp","code":"123456"}}"#
    );
}

#[tokio::test]
async fn plan_changes_and_lifecycle_steps_hit_their_routes() {
    let sub =
        r#"{"status":"active","entitled":true,"cancelAtPeriodEnd":true,"planCode":"personal"}"#;
    let rig = Rig::new(move |s, _| match (s.method.as_str(), s.path.as_str()) {
        ("GET", "/v1/billing/downgrade") => json(
            "200 OK",
            r#"{"eligible":true,"blocked":false,"currentPlanCode":"personal","findings":[]}"#,
        ),
        ("GET", "/v1/me/notification-email") => json(
            "200 OK",
            r#"{"email":"ada@calloway.test","verified":false}"#,
        ),
        ("POST", "/v1/lifecycle/expiry-shown")
        | ("PUT", "/v1/me/notification-email")
        | ("DELETE", "/v1/me/deletion") => no_content(),
        _ => json("200 OK", sub),
    })
    .await
    .signed_in("t");
    let api = rig.api();
    let changed = billing::change_plan(
        api,
        ACCOUNT,
        &billing::PlanChange {
            plan_code: &billing::PlanCode::Personal,
            interval: None,
            seats: None,
        },
    )
    .await
    .expect("change");
    assert!(changed.cancel_at_period_end);
    billing::cancel(api, ACCOUNT).await.expect("cancel");
    billing::resume(api, ACCOUNT).await.expect("resume");
    let preview = billing::downgrade_preview(api, ACCOUNT)
        .await
        .expect("preview");
    assert_eq!(preview["eligible"], serde_json::Value::Bool(true));
    billing::request_downgrade(api, ACCOUNT)
        .await
        .expect("downgrade");
    billing::cancel_downgrade(api, ACCOUNT).await.expect("undo");
    lifecycle::mark_expiry_shown(api, ACCOUNT)
        .await
        .expect("shown");
    let email = lifecycle::notification_email(api, ACCOUNT)
        .await
        .expect("email");
    assert_eq!(email.email.as_deref(), Some("ada@calloway.test"));
    lifecycle::set_notification_email(api, ACCOUNT, "ada@calloway.test")
        .await
        .expect("set");
    deletion::cancel(api, ACCOUNT).await.expect("keep");
    let seen: Vec<_> = rig
        .stub
        .requests()
        .into_iter()
        .map(|s| (s.method, s.path, s.body))
        .collect();
    let want = [
        (
            "POST",
            "/v1/billing/change-plan",
            r#"{"planCode":"personal"}"#,
        ),
        ("POST", "/v1/billing/cancel", ""),
        ("POST", "/v1/billing/resume", ""),
        ("GET", "/v1/billing/downgrade", ""),
        ("POST", "/v1/billing/downgrade", ""),
        ("DELETE", "/v1/billing/downgrade", ""),
        ("POST", "/v1/lifecycle/expiry-shown", ""),
        ("GET", "/v1/me/notification-email", ""),
        (
            "PUT",
            "/v1/me/notification-email",
            r#"{"email":"ada@calloway.test"}"#,
        ),
        ("DELETE", "/v1/me/deletion", ""),
    ];
    assert_eq!(seen.len(), want.len());
    for ((method, path, body), (m, p, b)) in seen.iter().zip(want) {
        assert_eq!((method.as_str(), path.as_str(), body.as_str()), (m, p, b));
    }
}

#[tokio::test]
async fn invite_and_confirmation_links_hit_their_routes() {
    let rig = Rig::new(|seen, _| match seen.path.as_str() {
        p if p.starts_with("/v1/workspace-invites/preview") => json(
            "200 OK",
            r#"{"kind":"join","workspaceName":"Calloways","workspaceType":"family","inviterDisplayName":"Ada","inviteeEmail":"bo@thelemail.test","role":"member","expiresAt":"2026-12-12T00:00:00Z"}"#,
        ),
        "/v1/forwarding/confirm" => json("200 OK", r#"{"alreadyConfirmed":true}"#),
        "/v1/notification-email/confirm" => error("410 Gone", "confirmation_link_expired"),
        _ => json("200 OK", "{}"),
    })
    .await
    .signed_in("t1");
    let api = rig.api();
    let preview = workspaces::preview_invite(api, "a+b/c")
        .await
        .expect("preview");
    assert_eq!(preview.kind, workspaces::InviteKind::Join);
    assert_eq!(preview.invitee_email, "bo@thelemail.test");
    workspaces::accept_invite(api, ACCOUNT, "tok")
        .await
        .expect("accept");
    workspaces::register_from_invite(
        api,
        &workspaces::InviteRegistration {
            token: "tok",
            email: "cy@calloway.test",
            full_name: "Cy",
            registration_id: "r",
            opaque_record: "o",
            wrapped_master_key: "w",
            master_key_id: "k",
            opaque_params_version: 1,
            public_key: "p",
            encrypted_private_key: "e",
        },
    )
    .await
    .expect("register");
    let forwarding = read_delegations::confirm(api, "f1")
        .await
        .expect("forwarding");
    assert!(forwarding.already_confirmed);
    let expired = lifecycle::confirm_notification_email(api, "n1")
        .await
        .expect_err("expired");
    assert_eq!(expired.code(), Some(&ErrorCode::ConfirmationLinkExpired));
    let seen = rig.stub.requests();
    let routes: Vec<_> = seen
        .iter()
        .map(|s| (s.method.as_str(), s.path.as_str(), s.body.as_str()))
        .collect();
    assert_eq!(
        routes,
        [
            ("GET", "/v1/workspace-invites/preview?token=a%2Bb%2Fc", ""),
            ("POST", "/v1/workspace-invites/accept", r#"{"token":"tok"}"#),
            (
                "POST",
                "/v1/workspace-invites/register-and-accept",
                r#"{"token":"tok","email":"cy@calloway.test","fullName":"Cy","registrationId":"r","opaqueRecord":"o","wrappedMasterKey":"w","masterKeyId":"k","opaqueParamsVersion":1,"publicKey":"p","encryptedPrivateKey":"e"}"#,
            ),
            ("POST", "/v1/forwarding/confirm", r#"{"token":"f1"}"#),
            (
                "POST",
                "/v1/notification-email/confirm",
                r#"{"token":"n1"}"#
            ),
        ]
    );
    for public in [&seen[0], &seen[2], &seen[3], &seen[4]] {
        assert_eq!(public.header("authorization"), None);
    }
    assert_eq!(bearer(&seen[1]), "Bearer t1");
}

#[tokio::test]
async fn a_failed_refresh_backs_off_instead_of_retrying_at_once() {
    let rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => {
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nConnection: close\r\n\r\nForbidden"
                .to_owned()
        }
        _ => json("200 OK", "{}"),
    })
    .await;
    for _ in 0..5 {
        let err = rig
            .api()
            .empty(ACCOUNT, Call::get("/v1/me"))
            .await
            .unwrap_err();
        assert_eq!(err, ApiError::Forbidden(None));
    }
    assert_eq!(rig.stub.hits("/v1/auth/refresh"), 1);
    assert!(rig.stub.hits("/v1/me") == 0);
}

const GENERATION: &str = "a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1";
const SOURCE: &str = "b2b2b2b2-b2b2-4b2b-8b2b-b2b2b2b2b2b2";
const LIMITS: &str = r#"{"maxBytes":1,"maxObjects":1,"batchItems":200,"batchBytes":8388608,"minArtifactBytes":4096,"maxArtifactBytes":8388608,"pageSize":500}"#;

fn ascii_frame(manifest: &str, items: &[&str]) -> String {
    let mut head = manifest.to_owned();
    while head.len() % 256 >= 128 || (head.len() / 256) % 256 >= 128 {
        head.push(' ');
    }
    let mut out = String::from_utf8((head.len() as u32).to_be_bytes().to_vec()).unwrap();
    out.push_str(&head);
    for item in items {
        out.push_str(item);
    }
    out
}

#[tokio::test]
async fn search_sync_is_read_and_turned_on() {
    let rig = Rig::new(|_, _| {
        json(
            "200 OK",
            &format!(r#"{{"enabled":true,"policyRevision":1,"usedBytes":0,"usedObjects":0,"limits":{LIMITS},"defaultOn":true}}"#),
        )
    })
    .await
    .signed_in("t");
    let state = search_sync::state(rig.api(), ACCOUNT).await.unwrap();
    assert!(state.enabled && state.default_on && state.generation.is_none());
    assert_eq!(state.limits.batch_items, 200);
    search_sync::enable(rig.api(), ACCOUNT).await.unwrap();
    let seen = rig.stub.requests();
    assert_eq!(
        (seen[0].method.as_str(), seen[0].path.as_str()),
        ("GET", "/v1/search/sync/state")
    );
    assert_eq!(
        (seen[1].method.as_str(), seen[1].path.as_str()),
        ("PUT", "/v1/search/sync/settings")
    );
    assert_eq!(seen[1].body, r#"{"enabled":true}"#);
}

#[tokio::test]
async fn a_generation_is_registered_only_if_none_is_current() {
    let rig = Rig::new(|_, hits| {
        if hits == 1 {
            json(
                "201 Created",
                &format!(r#"{{"generationId":"{GENERATION}","productKeyEpoch":2,"bundle":"YQ==","createdAt":"2026-12-14T10:00:00Z"}}"#),
            )
        } else {
            error("412 Precondition Failed", "search_generation_exists")
        }
    })
    .await
    .signed_in("t");
    let fresh = search_sync::NewGeneration {
        generation_id: GENERATION.to_owned(),
        product_key_epoch: 2,
        bundle: "YQ==".to_owned(),
    };
    let first = search_sync::register(rig.api(), ACCOUNT, &fresh)
        .await
        .unwrap();
    assert!(
        matches!(first, search_sync::Registered::Created(ref g) if g.generation_id == GENERATION)
    );
    let second = search_sync::register(rig.api(), ACCOUNT, &fresh)
        .await
        .unwrap();
    assert_eq!(second, search_sync::Registered::Exists);
    let seen = &rig.stub.requests()[0];
    assert_eq!(seen.path, "/v1/search/sync/generations");
    assert_eq!(seen.header("if-none-match"), Some("*"));
    assert_eq!(
        seen.body,
        format!(r#"{{"generationId":"{GENERATION}","productKeyEpoch":2,"bundle":"YQ=="}}"#)
    );
}

#[tokio::test]
async fn artifacts_are_listed_by_sequence() {
    let rig = Rig::new(|_, _| {
        json(
            "200 OK",
            &format!(r#"{{"items":[{{"kind":"document","sourceKind":"message","sourceId":"{SOURCE}","contentRevision":7,"componentEpoch":1001,"extractionRevision":1,"length":4096,"sha256":"00","seq":12}}],"throughSeq":12,"complete":true}}"#),
        )
    })
    .await
    .signed_in("t");
    let page = search_sync::list(rig.api(), ACCOUNT, GENERATION, 5, 500)
        .await
        .unwrap();
    assert!(page.complete);
    assert_eq!(page.items[0].content_revision, 7);
    assert_eq!(
        rig.stub.requests()[0].path,
        format!("/v1/search/artifacts?generationId={GENERATION}&afterSeq=5&limit=500")
    );
}

#[tokio::test]
async fn fetched_artifacts_are_split_out_of_the_frame() {
    let manifest = format!(
        r#"{{"items":[{{"kind":"document","sourceKind":"message","sourceId":"{SOURCE}","contentRevision":7,"componentEpoch":1001,"status":"ready","extractionRevision":2,"length":5}},{{"kind":"document","sourceKind":"message","sourceId":"{GENERATION}","contentRevision":1,"componentEpoch":1001,"status":"gone"}},{{"kind":"document","sourceKind":"message","sourceId":"{ACCOUNT}","contentRevision":1,"componentEpoch":1001,"status":"ready","length":3}}]}}"#
    );
    let frame = ascii_frame(&manifest, &["hello", "abc"]);
    let rig = Rig::new(move |_, _| {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{frame}",
            frame.len()
        )
    })
    .await
    .signed_in("t");
    let key = search_sync::ArtifactKey {
        kind: search_sync::ArtifactKind::Document,
        source_kind: search_sync::MESSAGE.to_owned(),
        source_id: SOURCE.to_owned(),
        content_revision: 7,
        component_epoch: 1001,
    };
    let got = search_sync::fetch(rig.api(), ACCOUNT, GENERATION, &[key])
        .await
        .unwrap();
    assert_eq!(got.len(), 3);
    assert_eq!(got[0].bytes.as_deref(), Some(&b"hello"[..]));
    assert_eq!(got[0].item.extraction_revision, Some(2));
    assert_eq!(got[1].item.status, search_sync::FetchStatus::Gone);
    assert!(got[1].bytes.is_none());
    assert_eq!(got[2].bytes.as_deref(), Some(&b"abc"[..]));
    let seen = &rig.stub.requests()[0];
    assert_eq!(
        (seen.method.as_str(), seen.path.as_str()),
        ("POST", "/v1/search/artifacts/fetch")
    );
    assert_eq!(
        seen.body,
        format!(
            r#"{{"generationId":"{GENERATION}","items":[{{"kind":"document","sourceKind":"message","sourceId":"{SOURCE}","contentRevision":7,"componentEpoch":1001}}]}}"#
        )
    );
}

#[test]
fn a_broken_frame_is_refused() {
    let good = search_sync::encode_frames(&serde_json::json!({"items": []}), &[]).unwrap();
    assert!(search_sync::decode_fetch(&good).unwrap().is_empty());
    assert!(search_sync::decode_fetch(&good[..3]).is_err());
    let mut trailing = good.clone();
    trailing.push(0);
    assert!(search_sync::decode_fetch(&trailing).is_err());
    let short = search_sync::encode_frames(
        &serde_json::json!({"items": [{"kind":"document","sourceKind":"message","sourceId":SOURCE,"contentRevision":1,"componentEpoch":1001,"status":"ready","length":4}]}),
        &[b"abc"],
    )
    .unwrap();
    assert!(search_sync::decode_fetch(&short).is_err());
    let mut huge = vec![0, 4, 0, 1];
    huge.extend_from_slice(b"{}");
    assert!(search_sync::decode_fetch(&huge).is_err());
}

#[tokio::test]
async fn uploads_frame_the_manifest_before_the_bytes() {
    let rig = Rig::new(|_, _| {
        json(
            "200 OK",
            &format!(r#"{{"results":[{{"kind":"document","sourceKind":"message","sourceId":"{SOURCE}","contentRevision":7,"componentEpoch":1001,"extractionRevision":1,"status":"stored","seq":3}}]}}"#),
        )
    })
    .await
    .signed_in("t");
    let item = search_sync::UploadItem {
        kind: search_sync::ArtifactKind::Document,
        source_kind: search_sync::MESSAGE.to_owned(),
        source_id: SOURCE.to_owned(),
        content_revision: 7,
        component_epoch: 1001,
        extraction_revision: 1,
        length: 4,
        sha256: "ab".repeat(32),
    };
    let out = search_sync::upload(rig.api(), ACCOUNT, GENERATION, &[(item, vec![1, 2, 3, 4])])
        .await
        .unwrap();
    assert_eq!(out.results[0].status, search_sync::UploadStatus::Stored);
    let seen = &rig.stub.requests()[0];
    assert_eq!(
        (seen.method.as_str(), seen.path.as_str()),
        ("PUT", "/v1/search/artifacts")
    );
    assert_eq!(
        seen.header("content-type"),
        Some("application/octet-stream")
    );
    let (_, claims) = seen.proof().expect("upload proof");
    assert_eq!(claims["htm"], "PUT");
    assert_eq!(
        claims["htu"],
        format!("{}v1/search/artifacts", rig.stub.base)
    );
    assert_eq!(claims["ath"], ath("t"));
    let size = u32::from_be_bytes(seen.bytes[..4].try_into().unwrap()) as usize;
    let manifest: serde_json::Value = serde_json::from_slice(&seen.bytes[4..4 + size]).unwrap();
    assert_eq!(manifest["generationId"], GENERATION);
    assert_eq!(manifest["items"][0]["sha256"], "ab".repeat(32));
    assert_eq!(manifest["items"][0]["extractionRevision"], 1);
    assert_eq!(&seen.bytes[4 + size..], &[1, 2, 3, 4]);
}

#[tokio::test]
async fn claims_are_taken_renewed_released_and_listed_as_failed() {
    let rig = Rig::new(|s, _| match s.path.split('?').next().unwrap_or_default() {
        "/v1/search/claims" => json(
            "200 OK",
            &format!(r#"{{"claimId":"{GENERATION}","expiresAt":"2026-12-14T10:10:00Z","items":[{{"kind":"document","sourceKind":"message","sourceId":"{SOURCE}","contentRevision":7}}]}}"#),
        ),
        "/v1/search/claims/renew" => json(
            "200 OK",
            &format!(r#"{{"claimId":"{GENERATION}","expiresAt":"2026-12-14T10:20:00Z","renewed":1}}"#),
        ),
        "/v1/search/claims/release" => no_content(),
        "/v1/search/claims/failed" => json(
            "200 OK",
            &format!(r#"{{"items":[{{"kind":"document","sourceKind":"message","sourceId":"{SOURCE}","contentRevision":7,"reason":"malformed"}}],"next":"c1"}}"#),
        ),
        _ => json(
            "200 OK",
            &format!(r#"{{"results":[{{"kind":"message","sourceId":"{SOURCE}","status":"ready","descriptor":{{"contentRevision":9}}}}],"deferred":[]}}"#),
        ),
    })
    .await
    .signed_in("t");
    let api = rig.api();
    let batch = search_sync::claim(
        api,
        ACCOUNT,
        &search_sync::ClaimRequest {
            generation_id: GENERATION,
            kinds: &[search_sync::ArtifactKind::Document],
            device_class: search_sync::DESKTOP,
            limit: 50,
        },
    )
    .await
    .unwrap();
    assert_eq!(batch.items[0].content_revision, 7);
    let renewal = search_sync::renew(api, ACCOUNT, GENERATION, &batch.claim_id)
        .await
        .unwrap();
    assert_eq!(renewal.renewed, 1);
    let report = search_sync::ClaimReport {
        kind: search_sync::ArtifactKind::Document,
        source_kind: search_sync::MESSAGE.to_owned(),
        source_id: SOURCE.to_owned(),
        content_revision: 7,
        outcome: search_sync::Outcome::Failed,
        reason: Some("malformed".to_owned()),
    };
    search_sync::release(api, ACCOUNT, GENERATION, &batch.claim_id, &[report])
        .await
        .unwrap();
    let page = search_sync::failed(api, ACCOUNT, GENERATION, Some("c0"))
        .await
        .unwrap();
    assert_eq!(page.next.as_deref(), Some("c1"));
    assert_eq!(page.items[0].reason, "malformed");
    let found = search_sync::descriptors(api, ACCOUNT, &[SOURCE.to_owned()])
        .await
        .unwrap();
    assert_eq!(
        found.results[0]
            .descriptor
            .as_ref()
            .map(|d| d.content_revision),
        Some(9)
    );
    let seen = rig.stub.requests();
    assert_eq!(
        seen[0].body,
        format!(
            r#"{{"generationId":"{GENERATION}","kinds":["document"],"deviceClass":"desktop","limit":50}}"#
        )
    );
    assert_eq!(
        seen[1].body,
        format!(r#"{{"generationId":"{GENERATION}","claimId":"{GENERATION}"}}"#)
    );
    assert_eq!(
        seen[2].body,
        format!(
            r#"{{"generationId":"{GENERATION}","claimId":"{GENERATION}","items":[{{"kind":"document","sourceKind":"message","sourceId":"{SOURCE}","contentRevision":7,"outcome":"failed","reason":"malformed"}}]}}"#
        )
    );
    assert_eq!(
        seen[3].path,
        format!("/v1/search/claims/failed?generationId={GENERATION}&after=c0")
    );
    assert_eq!(seen[4].path, "/v1/search/sources/descriptors");
    assert_eq!(
        seen[4].body,
        format!(r#"{{"items":[{{"kind":"message","sourceId":"{SOURCE}"}}]}}"#)
    );
}

fn ath(token: &str) -> String {
    crate::dpop::proof::access_token_hash(token)
}

#[tokio::test]
async fn a_bound_token_goes_out_under_the_dpop_scheme_with_a_fresh_proof_each_time() {
    let rig = Rig::new(|_, _| json("200 OK", "{}")).await;
    rig.auth.adopt_typed(
        ACCOUNT,
        "t1",
        TokenType::Dpop,
        Duration::from_secs(900),
        None,
    );
    rig.api()
        .empty(ACCOUNT, Call::get("/v1/me?x=1"))
        .await
        .unwrap();
    rig.api()
        .empty(ACCOUNT, Call::post("/v1/me"))
        .await
        .unwrap();
    let seen = rig.stub.requests();
    let (header, first) = seen[0].proof().expect("proof");
    let (again, second) = seen[1].proof().expect("proof");
    assert_eq!(bearer(&seen[0]), "DPoP t1");
    assert_eq!(header["typ"], "dpop+jwt");
    assert_eq!(header["jwk"], again["jwk"]);
    assert_eq!(first["htm"], "GET");
    assert_eq!(second["htm"], "POST");
    assert_eq!(first["htu"], format!("{}v1/me", rig.stub.base));
    assert_eq!(first["ath"], ath("t1"));
    assert_ne!(first["jti"], second["jti"]);
}

#[tokio::test]
async fn an_unbound_token_stays_bearer_but_still_carries_a_proof() {
    let rig = Rig::new(|_, _| json("200 OK", "{}")).await.signed_in("t1");
    rig.api().empty(ACCOUNT, Call::get("/v1/me")).await.unwrap();
    let seen = rig.stub.requests();
    assert_eq!(bearer(&seen[0]), "Bearer t1");
    assert!(seen[0].proof().is_some());
}

fn nonce_challenge(nonce: &str) -> String {
    with_headers(
        "400 Bad Request",
        &format!(
            "DPoP-Nonce: {nonce}\r\nWWW-Authenticate: DPoP algs=\"ES256\", error=\"use_dpop_nonce\""
        ),
        r#"{"error":{"code":"use_dpop_nonce","message":"nonce"}}"#,
    )
}

#[tokio::test]
async fn a_nonce_challenge_on_refresh_is_answered_once_and_the_token_type_is_kept() {
    let rig = Rig::new(|s, hit| match (s.path.as_str(), hit) {
        ("/v1/auth/refresh", 1) => nonce_challenge("n1"),
        ("/v1/auth/refresh", _) => with_headers(
            "200 OK",
            "DPoP-Nonce: n2",
            &format!(
                r#"{{"accessToken":"bound","tokenType":"DPoP","expiresInSeconds":900,"accountId":"{ACCOUNT}"}}"#
            ),
        ),
        _ => json("200 OK", "{}"),
    })
    .await;
    rig.api().empty(ACCOUNT, Call::get("/v1/me")).await.unwrap();
    let seen = rig.stub.requests();
    let refreshes: Vec<_> = seen
        .iter()
        .filter(|s| s.path == "/v1/auth/refresh")
        .collect();
    assert_eq!(refreshes.len(), 2);
    let (_, first) = refreshes[0].proof().expect("proof");
    let (_, retried) = refreshes[1].proof().expect("proof");
    assert!(first.get("nonce").is_none());
    assert!(first.get("ath").is_none());
    assert_eq!(retried["nonce"], "n1");
    assert_ne!(first["jti"], retried["jti"]);
    let me = seen.iter().find(|s| s.path == "/v1/me").expect("me");
    assert_eq!(bearer(me), "DPoP bound");
    assert_eq!(me.proof().expect("proof").1["nonce"], "n2");
}

#[tokio::test]
async fn a_second_nonce_challenge_is_not_chased() {
    let rig = Rig::new(|s, hit| match s.path.as_str() {
        "/v1/auth/refresh" => nonce_challenge(&format!("n{hit}")),
        _ => json("200 OK", "{}"),
    })
    .await;
    let err = rig.api().empty(ACCOUNT, Call::get("/v1/me")).await;
    assert!(err.is_err());
    assert_eq!(rig.stub.hits("/v1/auth/refresh"), 2);
    assert_eq!(rig.stub.hits("/v1/me"), 0);
}

#[tokio::test]
async fn a_nonce_challenge_does_not_use_up_the_refresh_retry() {
    let rig = Rig::new(|s, hit| match (s.path.as_str(), hit) {
        ("/v1/me", 1) => with_headers(
            "401 Unauthorized",
            "DPoP-Nonce: n1\r\nWWW-Authenticate: DPoP error=\"use_dpop_nonce\"",
            r#"{"error":{"code":"use_dpop_nonce","message":"nonce"}}"#,
        ),
        ("/v1/me", 2) => error("401 Unauthorized", "invalid_credentials"),
        ("/v1/auth/refresh", _) => refreshed("fresh"),
        _ => json("200 OK", "{}"),
    })
    .await
    .signed_in("stale");
    rig.api().empty(ACCOUNT, Call::get("/v1/me")).await.unwrap();
    assert_eq!(rig.stub.hits("/v1/me"), 3);
    assert_eq!(rig.stub.hits("/v1/auth/refresh"), 1);
    let me = rig.stub.requests();
    let me: Vec<_> = me.iter().filter(|s| s.path == "/v1/me").collect();
    assert_eq!(me[1].proof().expect("proof").1["nonce"], "n1");
    assert_eq!(bearer(me[2]), "Bearer fresh");
}

#[tokio::test]
async fn a_refused_refresh_of_a_bound_session_ends_it_cleanly() {
    let mut rig = Rig::new(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => error("401 Unauthorized", "invalid_credentials"),
        _ => json("200 OK", "{}"),
    })
    .await;
    let err = rig.api().empty(ACCOUNT, Call::get("/v1/me")).await;
    assert_eq!(err, Err(ApiError::SessionLost));
    assert!(rig.auth.is_lost(ACCOUNT));
    assert!(matches!(
        rig.events.try_recv(),
        Ok(CoreEvent::SessionLost { .. })
    ));
    assert_eq!(rig.stub.hits("/v1/auth/refresh"), 1);
}
