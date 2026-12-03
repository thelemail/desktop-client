pub mod block;
pub mod dispatch;
pub mod error;
pub mod external;
pub mod guards;
pub mod internal;
pub mod keys;
pub mod preview;
pub mod resolve;
pub mod session;
pub mod submission;
pub mod view;

#[cfg(test)]
pub(crate) mod tests;

pub use dispatch::{
    Delivered, DispatchOptions, RecipientClass, Sent, classify_address, dispatch_send,
};
pub use error::{EncryptStage, Refusal, SendError};
pub use external::{
    ExternalKeys, ExternalSendOptions, encryption_groups, resolve_external_keys, send_external,
};
pub use internal::{ComposeAttachment, ComposeInput, InternalSendOptions, SendingAccount};
pub use resolve::AcceptedKeys;
