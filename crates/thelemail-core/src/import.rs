mod build;
mod queue;

use std::collections::HashMap;
use std::sync::Mutex;

use tokio::sync::watch;

use crate::api::ApiError;
use crate::send::SendError;

pub use build::{MAX_ATTACHMENTS, MAX_EML_BYTES, import_eml};
pub use queue::{add_files, clear_finished, run, watch};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImportError {
    #[error("file too large")]
    TooLarge { size: u64 },
    #[error("too many attachments")]
    TooManyAttachments { count: usize },
    #[error("parse failed")]
    Parse,
    #[error("vault locked")]
    Locked,
    #[error("account key unverified")]
    KeyUnverified,
    #[error("account key unchecked")]
    KeyUnchecked,
    #[error("encrypt failed")]
    Encrypt,
    #[error("request failed")]
    Api(ApiError),
}

impl From<SendError> for ImportError {
    fn from(err: SendError) -> Self {
        match err {
            SendError::Locked { .. } | SendError::NotSignedIn => Self::Locked,
            SendError::AccountKeyUnverified | SendError::AccountKeyStale => Self::KeyUnverified,
            SendError::AccountKeyUnchecked => Self::KeyUnchecked,
            _ => Self::Encrypt,
        }
    }
}

impl From<ApiError> for ImportError {
    fn from(err: ApiError) -> Self {
        match err {
            ApiError::SessionLost => Self::Locked,
            err => Self::Api(err),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Queued,
    Importing,
    Imported,
    Duplicate,
    Failed,
}

impl FileStatus {
    pub fn finished(self) -> bool {
        matches!(self, Self::Imported | Self::Duplicate | Self::Failed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    TooLarge,
    TooManyAttachments(usize),
    Parse,
    QuotaExceeded,
    SubscriptionRequired,
    FileUnavailable,
    KeyUnverified,
    KeyUnchecked,
    Other,
}

impl Failure {
    pub(crate) fn of(err: &ImportError) -> Self {
        match err {
            ImportError::TooLarge { .. } => Self::TooLarge,
            ImportError::TooManyAttachments { count } => Self::TooManyAttachments(*count),
            ImportError::Parse => Self::Parse,
            ImportError::KeyUnverified => Self::KeyUnverified,
            ImportError::KeyUnchecked => Self::KeyUnchecked,
            ImportError::Api(err) => match err.status() {
                Some(402) => Self::SubscriptionRequired,
                Some(413 | 507) => Self::QuotaExceeded,
                _ => Self::Other,
            },
            ImportError::Locked | ImportError::Encrypt => Self::Other,
        }
    }

    pub(crate) fn code(&self) -> String {
        match self {
            Self::TooLarge => "too_large".to_owned(),
            Self::TooManyAttachments(count) => format!("too_many_attachments:{count}"),
            Self::Parse => "parse_failed".to_owned(),
            Self::QuotaExceeded => "quota_exceeded".to_owned(),
            Self::SubscriptionRequired => "subscription_required".to_owned(),
            Self::FileUnavailable => "file_unavailable".to_owned(),
            Self::KeyUnverified => "account_key_unverified".to_owned(),
            Self::KeyUnchecked => "account_key_unchecked".to_owned(),
            Self::Other => "failed".to_owned(),
        }
    }

    pub(crate) fn from_code(code: &str) -> Self {
        match code.split_once(':') {
            Some(("too_many_attachments", count)) => {
                Self::TooManyAttachments(count.parse().unwrap_or(MAX_ATTACHMENTS + 1))
            }
            _ => match code {
                "too_large" => Self::TooLarge,
                "parse_failed" => Self::Parse,
                "quota_exceeded" => Self::QuotaExceeded,
                "subscription_required" => Self::SubscriptionRequired,
                "file_unavailable" => Self::FileUnavailable,
                "account_key_unverified" => Self::KeyUnverified,
                "account_key_unchecked" => Self::KeyUnchecked,
                _ => Self::Other,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportItem {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub status: FileStatus,
    pub failure: Option<Failure>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportSnapshot {
    pub loaded: bool,
    pub running: bool,
    pub locked: bool,
    pub items: Vec<ImportItem>,
}

impl ImportSnapshot {
    fn count(&self, f: impl Fn(FileStatus) -> bool) -> usize {
        self.items.iter().filter(|i| f(i.status)).count()
    }

    pub fn imported(&self) -> usize {
        self.count(|s| s == FileStatus::Imported)
    }

    pub fn duplicates(&self) -> usize {
        self.count(|s| s == FileStatus::Duplicate)
    }

    pub fn failed(&self) -> usize {
        self.count(|s| s == FileStatus::Failed)
    }

    pub fn pending(&self) -> usize {
        self.count(|s| matches!(s, FileStatus::Queued | FileStatus::Importing))
    }

    pub fn finished(&self) -> usize {
        self.count(FileStatus::finished)
    }
}

#[derive(Default)]
pub struct Imports {
    batches: Mutex<HashMap<String, watch::Sender<ImportSnapshot>>>,
    bimi: Mutex<HashMap<String, String>>,
}

impl Imports {
    pub(crate) fn batch(&self, account_id: &str) -> watch::Sender<ImportSnapshot> {
        self.batches
            .lock()
            .expect("import batches")
            .entry(account_id.to_owned())
            .or_insert_with(|| watch::channel(ImportSnapshot::default()).0)
            .clone()
    }

    pub fn forget(&self, account_id: &str) {
        self.batches
            .lock()
            .expect("import batches")
            .remove(account_id);
    }

    pub fn forget_all(&self) {
        self.batches.lock().expect("import batches").clear();
    }

    pub(crate) fn bimi(&self, domain: &str) -> Option<String> {
        self.bimi.lock().expect("bimi cache").get(domain).cloned()
    }

    pub(crate) fn remember_bimi(&self, domain: &str, eligible: &str) {
        self.bimi
            .lock()
            .expect("bimi cache")
            .insert(domain.to_owned(), eligible.to_owned());
    }
}

#[cfg(test)]
mod tests;
