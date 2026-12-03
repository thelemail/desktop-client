#![forbid(unsafe_code)]

mod config;
mod transport;
mod upload;

pub use config::{ApiConfig, ConfigError};
pub use transport::{ApiRequest, ApiResponse, Net, TransportError, user_agent};
pub use upload::{MAX_OPEN_UPLOADS, MAX_UPLOAD_BYTES, UploadBegin, UploadTarget};
