use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use thelemail_trust::Family;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::{Keystore, blocking, trust};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecoveryKitError {
    #[error("locked")]
    Locked,
    #[error("refused ({code}): {reason}")]
    Refused { code: String, reason: String },
    #[error("failed: {0}")]
    Failed(String),
}

impl RecoveryKitError {
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Refused { code, .. } => Some(code),
            Self::Locked | Self::Failed(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryKitKey {
    pub purpose: String,
    pub key_epoch: i64,
    pub held: bool,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryKitContents {
    pub kit_id: String,
    pub account_id: String,
    pub snapshot_revision: i64,
    pub captured_at: String,
    pub evidence: String,
    pub sha256: String,
    pub keys: Vec<RecoveryKitKey>,
}

impl RecoveryKitContents {
    pub fn private_keys(&self) -> usize {
        self.keys.iter().filter(|key| key.held).count()
    }
}

#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
struct Created {
    package: String,
    phrase: String,
}

#[derive(Deserialize)]
struct Refreshed {
    package: String,
}

#[derive(Deserialize)]
struct Exported {
    keys: Vec<ExportedKey>,
}

#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
struct ExportedKey {
    armored: String,
}

fn failed(err: impl std::fmt::Display) -> RecoveryKitError {
    RecoveryKitError::Failed(err.to_string())
}

fn answer<T: DeserializeOwned>(request: &Value) -> Result<T, RecoveryKitError> {
    let answer: Value = trust(Family::Session, request).map_err(failed)?;
    if let Some(code) = answer.get("refusedCode").and_then(Value::as_str) {
        return Err(RecoveryKitError::Refused {
            code: code.to_owned(),
            reason: answer
                .get("refused")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        });
    }
    serde_json::from_value(answer).map_err(failed)
}

fn package(encoded: &str) -> Result<Vec<u8>, RecoveryKitError> {
    STANDARD.decode(encoded).map_err(failed)
}

async fn run<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, RecoveryKitError> + Send + 'static,
) -> Result<T, RecoveryKitError> {
    blocking(work)
        .await
        .unwrap_or_else(|| Err(failed("recovery kit task stopped")))
}

pub async fn open_recovery_kit(
    bytes: Vec<u8>,
    phrase: Zeroizing<String>,
) -> Result<RecoveryKitContents, RecoveryKitError> {
    run(move || {
        answer(&json!({
            "op": "openRecoveryKit",
            "package": STANDARD.encode(bytes),
            "phrase": phrase.as_str(),
        }))
    })
    .await
}

pub async fn export_recovery_kit(
    bytes: Vec<u8>,
    phrase: Zeroizing<String>,
    passphrase: Zeroizing<String>,
) -> Result<String, RecoveryKitError> {
    run(move || {
        let exported: Exported = answer(&json!({
            "op": "exportRecoveryKit",
            "package": STANDARD.encode(bytes),
            "phrase": phrase.as_str(),
            "passphrase": passphrase.as_str(),
        }))?;
        let mut out = String::new();
        for key in &exported.keys {
            out.push_str(key.armored.trim_end());
            out.push('\n');
        }
        Ok(out)
    })
    .await
}

impl Keystore {
    fn require_unlocked(&self, account_id: &str) -> Result<(), RecoveryKitError> {
        if self.unlocked(account_id) {
            Ok(())
        } else {
            Err(RecoveryKitError::Locked)
        }
    }

    pub async fn create_recovery_kit(
        &self,
        account_id: &str,
        origin: &str,
        sources: Value,
        phrase: Option<&Zeroizing<String>>,
    ) -> Result<(Vec<u8>, Zeroizing<String>), RecoveryKitError> {
        self.require_unlocked(account_id)?;
        let request = json!({
            "op": "createRecoveryKit",
            "accountId": account_id,
            "origin": origin,
            "sources": sources,
            "phrase": phrase.map_or("", |phrase| phrase.as_str()),
        });
        run(move || {
            let mut created: Created = answer(&request)?;
            Ok((
                package(&created.package)?,
                Zeroizing::new(std::mem::take(&mut created.phrase)),
            ))
        })
        .await
    }

    pub async fn refresh_recovery_kit(
        &self,
        account_id: &str,
        previous: &[u8],
        sources: Value,
    ) -> Result<Vec<u8>, RecoveryKitError> {
        self.require_unlocked(account_id)?;
        let request = json!({
            "op": "refreshRecoveryKit",
            "accountId": account_id,
            "package": STANDARD.encode(previous),
            "sources": sources,
        });
        run(move || package(&answer::<Refreshed>(&request)?.package)).await
    }

    pub async fn check_recovery_kit(
        &self,
        account_id: &str,
        bytes: &[u8],
    ) -> Result<RecoveryKitContents, RecoveryKitError> {
        self.require_unlocked(account_id)?;
        let request = json!({
            "op": "checkRecoveryKit",
            "accountId": account_id,
            "package": STANDARD.encode(bytes),
        });
        run(move || answer(&request)).await
    }
}
