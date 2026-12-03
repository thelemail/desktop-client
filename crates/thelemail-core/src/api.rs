pub mod account_settings;
pub mod addresses;
pub mod aliases;
pub mod attachments;
mod auth;
pub mod billing;
pub mod blocked_senders;
mod client;
pub mod collections;
pub mod directory;
pub mod drafts;
mod error;
pub mod external_keys;
pub mod me;
pub mod messages;
pub mod recovery;
pub mod scheduled;
pub mod send;
pub mod session;
pub mod signatures;
pub mod submission;
pub(crate) mod wire;

pub use auth::{Auth, REFRESH_SKEW, ReauthHandler, Token};
pub use client::{
    ATTACHMENT_CHUNK_BYTES, Api, CLIENT, CLIENT_HEADER, Call, Method, PutError, Response,
};
pub use error::{ApiError, ErrorBody, ErrorCode};

#[cfg(test)]
mod tests;
