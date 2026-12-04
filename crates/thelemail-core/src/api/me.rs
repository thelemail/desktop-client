use serde::{Deserialize, Serialize};

use super::wire::wire_enum;
use super::{Api, ApiError, Call};

wire_enum!(AccountStatus {
    Active => "active",
    Disabled => "disabled",
    Suspended => "suspended",
});

wire_enum!(LifecycleStage {
    Active => "active",
    Grace => "grace",
    Suspended => "suspended",
    PendingDeletion => "pending_deletion",
});

wire_enum!(KeyRotationBlocker {
    SignInUpgradeRequired => "sign_in_upgrade_required",
    RecoveryUpgradeRequired => "recovery_upgrade_required",
});

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletionStatus {
    pub requested_at: String,
    pub purge_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WelcomeBack {
    #[serde(default)]
    pub messages_during_grace: Option<u64>,
    #[serde(default)]
    pub bounce_from: Option<String>,
    #[serde(default)]
    pub bounce_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleInfo {
    pub stage: LifecycleStage,
    pub day0: String,
    pub suspend_at: String,
    pub deletion_date: String,
    pub expiry_screen_shown: bool,
    #[serde(default)]
    pub welcome_back: Option<WelcomeBack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    pub account_id: String,
    #[serde(default)]
    pub auth_origin_enrolled: bool,
    #[serde(default)]
    pub product_keys_active: bool,
    pub email: String,
    #[serde(default)]
    pub full_name: String,
    pub status: AccountStatus,
    pub created_at: String,
    #[serde(default)]
    pub recovery_enabled: Option<bool>,
    #[serde(default)]
    pub avatar_path: Option<String>,
    #[serde(default)]
    pub default_reply_address_id: Option<String>,
    #[serde(default)]
    pub deletion: Option<DeletionStatus>,
    #[serde(default)]
    pub lifecycle: Option<LifecycleInfo>,
    pub key_fingerprint: String,
    pub key_version: i64,
    #[serde(default)]
    pub key_rotation_blocker: Option<KeyRotationBlocker>,
    #[serde(default)]
    pub pq_key_fingerprint: Option<String>,
    #[serde(default)]
    pub mail_write_profile: Option<String>,
    #[serde(default)]
    pub pq_admission_blocker: Option<String>,
    #[serde(default)]
    pub pq_outdated_sessions: Vec<PqOutdatedSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PqOutdatedSession {
    pub id: String,
    pub app: String,
    #[serde(default)]
    pub version: Option<String>,
}

impl Me {
    pub fn post_quantum(&self) -> bool {
        self.mail_write_profile.as_deref() == Some("mail-pq-v1")
            || self.pq_key_fingerprint.is_some()
    }

    pub fn post_quantum_ready(&self) -> bool {
        !self.post_quantum() && self.pq_admission_blocker.is_none()
    }
}

pub async fn get(api: Api<'_>, account_id: &str) -> Result<Me, ApiError> {
    api.json(account_id, Call::get("/v1/me")).await
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateMe {
    pub full_name: Option<String>,
    pub default_reply: Option<Option<String>>,
}

impl UpdateMe {
    pub fn is_empty(&self) -> bool {
        self.full_name.is_none() && self.default_reply.is_none()
    }
}

impl Serialize for UpdateMe {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = s.serialize_map(None)?;
        if let Some(name) = &self.full_name {
            map.serialize_entry("fullName", name)?;
        }
        match &self.default_reply {
            Some(Some(id)) => map.serialize_entry("defaultReplyAddressId", id)?,
            Some(None) => {
                map.serialize_entry("clearDefaultReply", &true)?;
                map.serialize_entry("defaultReplyAddressId", &())?;
            }
            None => {}
        }
        map.end()
    }
}

pub async fn update(api: Api<'_>, account_id: &str, input: &UpdateMe) -> Result<Me, ApiError> {
    api.json(account_id, Call::patch("/v1/me").json(input))
        .await
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvatarUploadRequest {
    pub size_bytes: u64,
    pub sha256: String,
    pub content_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvatarUploadGrant {
    pub upload_path: String,
    pub object_key: String,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub max_bytes: Option<u64>,
    #[serde(default)]
    pub accepted_content_types: Vec<String>,
}

pub async fn avatar_upload_url(
    api: Api<'_>,
    account_id: &str,
    input: &AvatarUploadRequest,
) -> Result<AvatarUploadGrant, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/me/avatar/upload-url").json(input),
    )
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CommitAvatar<'a> {
    object_key: &'a str,
}

pub async fn commit_avatar(
    api: Api<'_>,
    account_id: &str,
    object_key: &str,
) -> Result<Me, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/me/avatar").json(&CommitAvatar { object_key }),
    )
    .await
}

pub async fn delete_avatar(api: Api<'_>, account_id: &str) -> Result<Me, ApiError> {
    api.json(account_id, Call::delete("/v1/me/avatar")).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minimal_profile_reads_with_defaults() {
        let me: Me = serde_json::from_value(serde_json::json!({
            "accountId": "a", "email": "ada@thelemail.test", "fullName": "Ada",
            "status": "active", "createdAt": "2026-01-01T00:00:00Z",
            "keyFingerprint": "ab", "keyVersion": 2
        }))
        .unwrap();
        assert_eq!(me.status, AccountStatus::Active);
        assert_eq!(me.recovery_enabled, None);
        assert_eq!(me.lifecycle, None);
        assert_eq!(me.key_rotation_blocker, None);
    }

    #[test]
    fn update_me_sends_only_what_changed() {
        let name = UpdateMe {
            full_name: Some("Ada".into()),
            default_reply: None,
        };
        assert_eq!(
            serde_json::to_value(&name).unwrap(),
            serde_json::json!({"fullName": "Ada"})
        );
        let set = UpdateMe {
            full_name: None,
            default_reply: Some(Some("r1".into())),
        };
        assert_eq!(
            serde_json::to_value(&set).unwrap(),
            serde_json::json!({"defaultReplyAddressId": "r1"})
        );
        let clear = UpdateMe {
            full_name: None,
            default_reply: Some(None),
        };
        assert_eq!(
            serde_json::to_value(&clear).unwrap(),
            serde_json::json!({"clearDefaultReply": true, "defaultReplyAddressId": null})
        );
    }

    #[test]
    fn new_server_values_do_not_break_the_profile() {
        let me: Me = serde_json::from_value(serde_json::json!({
            "accountId": "a", "email": "e", "fullName": "", "status": "frozen",
            "createdAt": "t", "keyFingerprint": "ab", "keyVersion": 1,
            "keyRotationBlocker": "something_new",
            "lifecycle": {"stage": "grace", "day0": "d", "suspendAt": "s",
                "deletionDate": "x", "expiryScreenShown": false,
                "welcomeBack": {"messagesDuringGrace": 3, "bounceFrom": null}}
        }))
        .unwrap();
        assert_eq!(me.status, AccountStatus::Other("frozen".into()));
        assert_eq!(
            me.key_rotation_blocker,
            Some(KeyRotationBlocker::Other("something_new".into()))
        );
        let lifecycle = me.lifecycle.unwrap();
        assert_eq!(lifecycle.stage, LifecycleStage::Grace);
        assert_eq!(
            lifecycle.welcome_back.unwrap().messages_during_grace,
            Some(3)
        );
    }
}
