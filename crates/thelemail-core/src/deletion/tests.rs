use zeroize::Zeroizing;

use super::*;
use crate::signin::tests::{PASSWORD, body, fixture, last, signed_in};
use crate::stub::{ACCOUNT, error};

#[tokio::test]
async fn a_deletion_is_proven_with_the_password_and_the_second_factor() {
    let f = fixture(|_, _, _| None).await;
    signed_in(&f).await;
    let password = Zeroizing::new(PASSWORD.to_owned());
    let scheduled = request(&f.core, ACCOUNT, &password, Some(Proof::totp("123456")))
        .await
        .expect("scheduled");
    assert_eq!(scheduled.purge_at, "2027-01-04T10:00:00Z");
    let confirm = last(&f.stub, "/v1/me/deletion/opaque/confirm");
    assert_eq!(body(&confirm)["challengeId"], "s1");
    assert!(
        body(&confirm)["ke3"]
            .as_str()
            .is_some_and(|k| !k.is_empty())
    );
    assert_eq!(body(&confirm)["proof"]["method"], "totp");
}

#[tokio::test]
async fn a_wrong_password_never_reaches_confirm() {
    let f = fixture(|_, _, _| None).await;
    signed_in(&f).await;
    let password = Zeroizing::new("not it".to_owned());
    assert_eq!(
        request(&f.core, ACCOUNT, &password, None).await,
        Err(DeletionError::Password)
    );
    assert_eq!(f.stub.hits("/v1/me/deletion/opaque/confirm"), 0);
}

#[tokio::test]
async fn refusals_map_to_their_messages() {
    for (path, status, code, with_code, expected) in [
        (
            "/v1/me/deletion/opaque/confirm",
            "401 Unauthorized",
            "invalid_credentials",
            true,
            DeletionError::NotVerified,
        ),
        (
            "/v1/me/deletion/opaque/confirm",
            "401 Unauthorized",
            "invalid_credentials",
            false,
            DeletionError::Password,
        ),
        (
            "/v1/me/deletion/opaque/init",
            "409 Conflict",
            "conflict",
            false,
            DeletionError::AlreadyScheduled,
        ),
        (
            "/v1/me/deletion/opaque/init",
            "409 Conflict",
            "workspace_transfer_required",
            false,
            DeletionError::TransferRequired,
        ),
        (
            "/v1/me/deletion/opaque/init",
            "429 Too Many Requests",
            "rate_limited",
            false,
            DeletionError::RateLimited,
        ),
        (
            "/v1/me/deletion/opaque/confirm",
            "502 Bad Gateway",
            "internal_error",
            false,
            DeletionError::Network,
        ),
    ] {
        let f = fixture(move |seen, _, _| (seen.path == path).then(|| error(status, code))).await;
        signed_in(&f).await;
        let password = Zeroizing::new(PASSWORD.to_owned());
        let proof = with_code.then(|| Proof::backup("AAAA-BBBB"));
        assert_eq!(
            request(&f.core, ACCOUNT, &password, proof).await,
            Err(expected),
            "{path} {status} {code}"
        );
    }
}

#[tokio::test]
async fn a_deletion_needs_an_opaque_account() {
    let f = fixture(|_, _, _| None).await;
    let password = Zeroizing::new(PASSWORD.to_owned());
    assert_eq!(
        request(&f.core, ACCOUNT, &password, None).await,
        Err(DeletionError::Upgrade)
    );
    assert!(f.stub.requests().is_empty());
}
