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
    Keystore, KeystoreError, OpaqueSecret, PasskeyCheck, PasskeyIdentity, PasskeyUnlockArgs,
    PersistedSession, RecoveryKitContents, RecoveryKitError, RecoveryKitKey, SavedKeys,
    StagedCredential, StagedPasskey, StagedPasskeyTarget, StagedTarget, WrappedSecret,
    export_recovery_kit, open_recovery_kit,
};
