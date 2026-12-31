use std::path::Path;
use std::sync::Arc;

use thelemail_keystore::{RecoveryKitContents, RecoveryKitError};
use zeroize::Zeroizing;

use super::phrase;
use crate::Core;
use crate::api::credential_migrations::MigrationKind;
use crate::api::recovery_kits::{self as api, Package, Status};
use crate::api::{ApiError, ErrorCode};
use crate::credential_migration::{self, ChangeError};
use crate::productkeys::{self, Blocked};

pub const MIN_PASSPHRASE: usize = 12;
pub const MAX_FILE_BYTES: u64 = 64 << 20;

static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OfflineError {
    #[error(transparent)]
    Head(#[from] Blocked),
    #[error("vault locked")]
    Locked,
    #[error("confirmation needed")]
    ConfirmNeeded,
    #[error("the account has no kit")]
    Missing,
    #[error("the file belongs to another kit")]
    OtherFile,
    #[error("the file is older than the stored one")]
    OlderFile,
    #[error("the file could not be read back: {0}")]
    File(String),
    #[error("the kit was refused: {0}")]
    Refused(String),
    #[error("the words were not accepted: {0}")]
    Credential(ChangeError),
    #[error("request failed: {0}")]
    Api(ApiError),
}

impl From<ChangeError> for OfflineError {
    fn from(err: ChangeError) -> Self {
        match err {
            ChangeError::Head(blocked) => Self::Head(blocked),
            ChangeError::Locked => Self::Locked,
            ChangeError::ConfirmNeeded => Self::ConfirmNeeded,
            other => Self::Credential(other),
        }
    }
}

impl From<ApiError> for OfflineError {
    fn from(err: ApiError) -> Self {
        match err.code() {
            Some(ErrorCode::ReauthenticationRequired | ErrorCode::StepUpRequired) => {
                Self::ConfirmNeeded
            }
            _ if matches!(err, ApiError::SessionLost) => Self::ConfirmNeeded,
            _ => Self::Api(err),
        }
    }
}

impl From<RecoveryKitError> for OfflineError {
    fn from(err: RecoveryKitError) -> Self {
        match err {
            RecoveryKitError::Locked => Self::Locked,
            other => Self::Refused(other.to_string()),
        }
    }
}

pub struct Prepared {
    account_id: String,
    package: Vec<u8>,
    words: Vec<Zeroizing<String>>,
    contents: RecoveryKitContents,
}

impl Prepared {
    pub fn words(&self) -> &[Zeroizing<String>] {
        &self.words
    }

    pub fn phrase(&self) -> Zeroizing<String> {
        phrase::join(&self.words)
    }
}

#[derive(Debug, Clone)]
pub struct KitFile {
    pub stored: Package,
    pub bytes: Vec<u8>,
}

impl KitFile {
    pub fn name(&self) -> String {
        format!(
            "thelemail-offline-kit-{}-{}.json",
            short(&self.stored.kit_id),
            self.stored.snapshot_revision
        )
    }
}

fn short(kit_id: &str) -> &str {
    kit_id.get(..8).unwrap_or(kit_id)
}

pub fn keys_filename(kit_id: &str) -> String {
    format!("thelemail-keys-{}.asc", short(kit_id))
}

pub async fn status(core: &Arc<Core>, account_id: &str) -> Result<Status, OfflineError> {
    let status = api::status(core.api(), account_id).await?;
    if !status.refresh_due || status.replace_due {
        return Ok(status);
    }
    match refresh_if_due(core, account_id).await {
        Ok(true) => Ok(api::status(core.api(), account_id).await?),
        Ok(false) => Ok(status),
        Err(err) => {
            tracing::warn!("offline kit: refresh for {account_id} failed: {err}");
            Ok(status)
        }
    }
}

pub async fn ready(core: &Arc<Core>, account_id: &str) -> Result<bool, OfflineError> {
    if api::status(core.api(), account_id).await?.available {
        return Ok(true);
    }
    credential_migration::resume(core, account_id).await?;
    if !credential_migration::ensure_head(core, account_id).await? {
        return Ok(false);
    }
    Ok(api::status(core.api(), account_id).await?.available)
}

pub async fn prepare(core: &Arc<Core>, account_id: &str) -> Result<Prepared, OfflineError> {
    productkeys::require_confirmed(core, account_id).await?;
    credential_migration::resume(core, account_id).await?;
    make(core, account_id, None).await
}

async fn make(
    core: &Arc<Core>,
    account_id: &str,
    words: Option<&Zeroizing<String>>,
) -> Result<Prepared, OfflineError> {
    let sources = api::sources(core.api(), account_id).await?;
    let origin = core.net().config().web_origin.clone();
    let (package, phrase) = core
        .keystore()
        .create_recovery_kit(account_id, &origin, sources, words)
        .await?;
    if !phrase::is_valid(&phrase, phrase::WORDS) {
        return Err(OfflineError::Refused("phrase".to_owned()));
    }
    let contents = core
        .keystore()
        .check_recovery_kit(account_id, &package)
        .await?;
    Ok(Prepared {
        account_id: account_id.to_owned(),
        package,
        words: phrase
            .split(' ')
            .map(|word| Zeroizing::new(word.to_owned()))
            .collect(),
        contents,
    })
}

pub async fn store(core: &Arc<Core>, kit: &Prepared) -> Result<KitFile, OfflineError> {
    match put(core, kit).await {
        Err(OfflineError::Api(err)) if err.code() == Some(&ErrorCode::CryptoStateStale) => {
            let again = make(core, &kit.account_id, Some(&kit.phrase())).await?;
            put(core, &again).await
        }
        other => other,
    }
}

pub async fn activate(
    core: &Arc<Core>,
    kit: &Prepared,
    stored: &mut Option<Package>,
) -> Result<(), OfflineError> {
    let kit_id = match stored {
        Some(package) => package.kit_id.clone(),
        None => stored.insert(store(core, kit).await?.stored).kit_id.clone(),
    };
    enroll(core, &kit.account_id, &kit_id, &kit.phrase()).await
}

pub async fn enroll(
    core: &Arc<Core>,
    account_id: &str,
    kit_id: &str,
    phrase: &Zeroizing<String>,
) -> Result<(), OfflineError> {
    if credential_migration::resume(core, account_id).await? != Some(MigrationKind::RecoveryEnroll)
    {
        credential_migration::enroll_recovery(core, account_id, kit_id, phrase).await?;
    }
    Ok(())
}

async fn put(core: &Arc<Core>, kit: &Prepared) -> Result<KitFile, OfflineError> {
    let api = core.api();
    let made = &kit.contents;
    api::reserve(api, &kit.account_id, &made.kit_id, &made.sha256).await?;
    let stored = api::put(
        core.api(),
        &kit.account_id,
        &made.kit_id,
        made.snapshot_revision,
        &kit.package,
    )
    .await?;
    Ok(KitFile {
        stored,
        bytes: kit.package.clone(),
    })
}

pub async fn latest(core: &Arc<Core>, account_id: &str) -> Result<KitFile, OfflineError> {
    refresh_if_due(core, account_id).await?;
    let stored = api::status(core.api(), account_id)
        .await?
        .latest
        .ok_or(OfflineError::Missing)?;
    let bytes = api::download(
        core.api(),
        account_id,
        &stored.kit_id,
        stored.snapshot_revision,
    )
    .await?;
    let contents = core
        .keystore()
        .check_recovery_kit(account_id, &bytes)
        .await?;
    require_stored(&contents, &stored)?;
    Ok(KitFile { stored, bytes })
}

pub async fn confirm_saved(
    core: &Arc<Core>,
    account_id: &str,
    stored: &Package,
    path: &Path,
) -> Result<(), OfflineError> {
    let saved = read_file(path).await?;
    let contents = core
        .keystore()
        .check_recovery_kit(account_id, &saved)
        .await?;
    require_stored(&contents, stored)?;
    Ok(api::mark_checked(core.api(), account_id, stored).await?)
}

pub async fn remove(core: &Arc<Core>, account_id: &str) -> Result<(), OfflineError> {
    Ok(api::remove(core.api(), account_id).await?)
}

pub async fn refresh_if_due(core: &Arc<Core>, account_id: &str) -> Result<bool, OfflineError> {
    let _turn = REFRESH.lock().await;
    let status = api::status(core.api(), account_id).await?;
    let Some(latest) = status.latest else {
        return Ok(false);
    };
    if !status.refresh_due || status.replace_due {
        return Ok(false);
    }
    productkeys::require_confirmed(core, account_id).await?;
    let previous = api::download(
        core.api(),
        account_id,
        &latest.kit_id,
        latest.snapshot_revision,
    )
    .await?;
    let sources = api::sources(core.api(), account_id).await?;
    let keystore = core.keystore();
    let refreshed = keystore
        .refresh_recovery_kit(account_id, &previous, sources)
        .await?;
    let contents = keystore.check_recovery_kit(account_id, &refreshed).await?;
    api::put(
        core.api(),
        account_id,
        &contents.kit_id,
        contents.snapshot_revision,
        &refreshed,
    )
    .await?;
    Ok(true)
}

pub(crate) fn refresh_later(core: &Arc<Core>, account_id: &str) {
    let core = core.clone();
    let account_id = account_id.to_owned();
    tokio::spawn(async move {
        if let Err(err) = refresh_if_due(&core, &account_id).await {
            tracing::warn!("offline kit: refresh for {account_id} failed: {err}");
        }
    });
}

pub async fn read_file(path: &Path) -> Result<Vec<u8>, OfflineError> {
    let failed = |err: std::io::Error| OfflineError::File(err.to_string());
    let size = tokio::fs::metadata(path).await.map_err(failed)?.len();
    if size > MAX_FILE_BYTES {
        return Err(OfflineError::File("too large".to_owned()));
    }
    tokio::fs::read(path).await.map_err(failed)
}

fn require_stored(contents: &RecoveryKitContents, stored: &Package) -> Result<(), OfflineError> {
    if contents.kit_id != stored.kit_id {
        return Err(OfflineError::OtherFile);
    }
    if contents.snapshot_revision < stored.snapshot_revision {
        return Err(OfflineError::OlderFile);
    }
    if contents.sha256 != stored.sha256 {
        return Err(OfflineError::OtherFile);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents(kit_id: &str, revision: i64, sha256: &str) -> RecoveryKitContents {
        RecoveryKitContents {
            kit_id: kit_id.into(),
            account_id: "a".into(),
            snapshot_revision: revision,
            captured_at: "2026-12-30T00:00:00Z".into(),
            evidence: "absent".into(),
            sha256: sha256.into(),
            keys: Vec::new(),
        }
    }

    #[test]
    fn only_the_stored_file_is_accepted() {
        let stored = Package {
            kit_id: "kit".into(),
            snapshot_revision: 2,
            sha256: "two".into(),
            checked_at: None,
        };
        assert_eq!(require_stored(&contents("kit", 2, "two"), &stored), Ok(()));
        assert_eq!(
            require_stored(&contents("kit", 1, "one"), &stored),
            Err(OfflineError::OlderFile)
        );
        assert_eq!(
            require_stored(&contents("kit", 2, "changed"), &stored),
            Err(OfflineError::OtherFile)
        );
        assert_eq!(
            require_stored(&contents("other", 2, "two"), &stored),
            Err(OfflineError::OtherFile)
        );
    }

    #[tokio::test]
    async fn an_oversized_file_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kit.json");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        assert_eq!(
            read_file(&path).await,
            Err(OfflineError::File("too large".to_owned()))
        );
        assert!(read_file(&dir.path().join("absent")).await.is_err());
    }
}
