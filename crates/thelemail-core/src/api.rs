pub mod account_settings;
pub mod addresses;
pub mod aliases;
pub mod attachments;
mod auth;
pub mod billing;
pub mod blocked_senders;
mod client;
pub mod collections;
pub mod credential_migrations;
pub mod delegations;
pub mod deletion;
pub mod directory;
pub mod domains;
pub mod drafts;
mod error;
pub mod external_keys;
pub mod import;
pub mod keys;
pub mod lifecycle;
pub mod me;
pub mod messages;
pub mod passkeys;
pub mod read_delegations;
pub mod recovery;
pub mod recovery_kits;
pub mod register;
pub mod scheduled;
pub mod search_sync;
pub mod security_events;
pub mod send;
pub mod session;
pub mod sessions;
pub mod signatures;
pub mod submission;
pub mod twofactor;
pub(crate) mod wire;
pub mod workspaces;

pub use auth::{Auth, REFRESH_SKEW, ReauthHandler, Token, TokenType};
pub use client::{
    ATTACHMENT_CHUNK_BYTES, Api, CLIENT, CLIENT_HEADER, Call, Method, PutError, Response,
};
pub use error::{ApiError, ErrorBody, ErrorCode};

#[cfg(test)]
mod tests;
