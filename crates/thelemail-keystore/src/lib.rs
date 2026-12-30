#![forbid(unsafe_code)]

pub mod attframe;
mod protocol;
mod search;
mod store;

pub use protocol::*;
pub use search::{
    ArtifactContext, ArtifactKind, OpenedSearchRoot, SearchError, SearchRefusal, SearchSession,
    SourceKind,
};
pub use store::{
    CredentialCheck, CredentialError, CredentialProof, CredentialTarget, HeadInputs, HistoryKey,
    Keystore, KeystoreError, PersistedSession, SavedKeys, StagedCredential, StagedTarget,
    WrappedSecret,
};
