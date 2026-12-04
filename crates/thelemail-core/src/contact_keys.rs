use std::sync::Arc;

use crate::Core;
use crate::api::external_keys;
use crate::api::{ApiError, ErrorCode};
use crate::trust::message::{b64_hex, sender_key_changed};

pub const MAX_KEY_BYTES: u64 = 1_000_000;
const ARMOR_HEADER: &str = "BEGIN PGP PUBLIC KEY BLOCK";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub fingerprint_hex: String,
    pub user_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub address: String,
    pub fingerprint_hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    #[error("key rejected")]
    Rejected,
    #[error("import failed")]
    Failed,
    #[error("reauthentication declined")]
    Cancelled,
}

pub fn target(address: &str) -> String {
    address.trim().to_lowercase()
}

pub fn can_review(address: &str, armored: &str) -> bool {
    target(address).contains('@') && armored.contains(ARMOR_HEADER)
}

pub fn user_id_email(user_id: &str) -> Option<String> {
    if let Some(start) = user_id.find('<') {
        let rest = &user_id[start + 1..];
        if let Some(end) = rest.find('>') {
            let inner = &rest[..end];
            if !inner.is_empty()
                && !inner.contains(['<', '>'])
                && !inner.contains(char::is_whitespace)
                && inner
                    .split_once('@')
                    .is_some_and(|(l, d)| !l.is_empty() && !d.is_empty())
            {
                return Some(inner.to_lowercase());
            }
        }
    }
    let bare = user_id.trim();
    let shaped = !bare.contains(char::is_whitespace)
        && bare.matches('@').count() == 1
        && bare
            .split_once('@')
            .is_some_and(|(l, d)| !l.is_empty() && !d.is_empty());
    shaped.then(|| bare.to_lowercase())
}

pub fn user_ids_match(user_ids: &[String], address: &str) -> bool {
    let want = target(address);
    user_ids
        .iter()
        .any(|u| user_id_email(u).as_deref() == Some(want.as_str()))
}

pub fn inspect(armored: &str) -> Option<Review> {
    let info = thelemail_trust::verify::inspect(armored).ok()?;
    if info.private {
        return None;
    }
    Some(Review {
        fingerprint_hex: info.fingerprint.to_lowercase(),
        user_ids: info.user_ids,
    })
}

pub async fn import(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    armored: &str,
) -> Result<Imported, ImportError> {
    let address = target(address);
    let trust = external_keys::import(core.api(), account_id, &address, armored.trim())
        .await
        .map_err(|err| match err {
            e if e.code() == Some(&ErrorCode::ReauthenticationRequired) => ImportError::Cancelled,
            ApiError::Validation { status: 400, .. } => ImportError::Rejected,
            _ => ImportError::Failed,
        })?;
    if let Err(err) = sender_key_changed(core, account_id, &address).await {
        tracing::warn!("contact keys: re-checking earlier mail failed: {err}");
    }
    Ok(Imported {
        fingerprint_hex: b64_hex(&trust.fingerprint).unwrap_or(trust.fingerprint),
        address: if trust.address.is_empty() {
            address
        } else {
            trust.address
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_ids_match_bracketed_and_bare_addresses() {
        let ids = vec![
            "Ada Lovelace <Ada@Example.org>".to_owned(),
            "not an address".to_owned(),
        ];
        assert!(user_ids_match(&ids, " ada@example.org "));
        assert!(!user_ids_match(&ids, "eve@example.org"));
        assert!(user_ids_match(
            &["bob@example.org".to_owned()],
            "BOB@example.org"
        ));
        assert_eq!(user_id_email("Ada <a b@c>"), None);
        assert_eq!(user_id_email("two@at@signs"), None);
    }

    #[test]
    fn review_needs_an_address_and_a_public_key_block() {
        assert!(can_review(
            "a@b.org",
            "-----BEGIN PGP PUBLIC KEY BLOCK-----"
        ));
        assert!(!can_review(
            "ab.org",
            "-----BEGIN PGP PUBLIC KEY BLOCK-----"
        ));
        assert!(!can_review(
            "a@b.org",
            "-----BEGIN PGP PRIVATE KEY BLOCK-----"
        ));
    }

    #[tokio::test]
    async fn an_import_posts_the_key_and_maps_refusals() {
        use crate::directory::tests::rig;
        use crate::stub::{error, json};

        let (stub, core, account) = rig(|seen, _| match seen.path.as_str() {
            "/v1/external-keys" if seen.body.contains("bad@") => {
                error("400 Bad Request", "invalid_request")
            }
            "/v1/external-keys" => json(
                "200 OK",
                r#"{"address":"ada@example.org","fingerprint":"pwV4+KcFePinBXj4pwV4+KcFePg=","status":"pinned"}"#,
            ),
            _ => error("404 Not Found", "not_found"),
        })
        .await;
        let imported = import(&core, &account, " Ada@Example.org ", " KEY ")
            .await
            .expect("imported");
        assert_eq!(imported.address, "ada@example.org");
        assert_eq!(
            imported.fingerprint_hex,
            "a70578f8a70578f8a70578f8a70578f8a70578f8"
        );
        let body: serde_json::Value = serde_json::from_str(
            &stub
                .requests()
                .iter()
                .find(|s| s.path == "/v1/external-keys")
                .expect("posted")
                .body,
        )
        .unwrap();
        assert_eq!(body["address"], "ada@example.org");
        assert_eq!(body["armoredKey"], "KEY");
        assert_eq!(
            import(&core, &account, "bad@example.org", "KEY").await,
            Err(ImportError::Rejected)
        );
    }

    #[test]
    fn garbage_does_not_inspect() {
        assert_eq!(inspect("not a key"), None);
    }
}
