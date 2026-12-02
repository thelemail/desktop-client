pub mod dispatch;
pub mod error;
pub mod internal;
pub mod keys;
pub mod preview;
pub mod resolve;
pub mod submission;

#[cfg(test)]
mod tests;

pub use dispatch::{DispatchOptions, RecipientClass, classify_address, dispatch_send};
pub use error::{EncryptStage, Refusal, SendError};
pub use internal::{ComposeAttachment, ComposeInput, InternalSendOptions, SendingAccount};
pub use resolve::AcceptedKeys;
