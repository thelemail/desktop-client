use std::sync::Arc;
use std::time::Duration;

use thelemail_render::{BodySource, RenderOptions, RenderedBody, render_body};

use crate::Core;
use crate::api::ApiError;
use crate::mirror::{ReaderFault, reader_body};

const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(800), Duration::from_millis(1600)];

#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub rendered: Arc<RenderedBody>,
    pub cached: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BodyError {
    NotSavedOffline,
    Missing,
    SessionLost,
    Decrypt(String),
    Failed(String),
}

impl BodyError {
    fn retryable(&self) -> bool {
        matches!(self, Self::Decrypt(_) | Self::Failed(_))
    }

    fn from_fault(fault: ReaderFault) -> Self {
        match fault {
            ReaderFault::Api(ApiError::Network) => Self::NotSavedOffline,
            ReaderFault::Api(ApiError::NotFound(_)) => Self::Missing,
            ReaderFault::Api(ApiError::SessionLost) => Self::SessionLost,
            ReaderFault::Api(err) => Self::Failed(err.to_string()),
            ReaderFault::Decrypt(code) => Self::Decrypt(code),
        }
    }
}

async fn render(mime: Vec<u8>, options: RenderOptions) -> Result<RenderedBody, BodyError> {
    tokio::task::spawn_blocking(move || render_body(BodySource::Mime(&mime), options))
        .await
        .map_err(|e| BodyError::Failed(e.to_string()))
}

pub async fn load(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    options: RenderOptions,
) -> Result<Body, BodyError> {
    let mirrored = {
        let core = core.clone();
        let (account, id) = (account_id.to_owned(), message_id.to_owned());
        tokio::task::spawn_blocking(move || core.mirror().message(&account, &id))
            .await
            .map_err(|e| BodyError::Failed(e.to_string()))?
            .ok()
            .flatten()
    };
    let in_mirror = mirrored.is_some();
    if let Some(mime) = mirrored.and_then(|m| m.mime) {
        let rendered = render(mime.into_bytes(), options).await?;
        return Ok(Body {
            rendered: Arc::new(rendered),
            cached: true,
        });
    }
    let mut delays = RETRY_DELAYS.iter();
    loop {
        match reader_body(core, account_id, message_id, in_mirror).await {
            Ok(mime) => {
                let rendered = render(mime, options).await?;
                return Ok(Body {
                    rendered: Arc::new(rendered),
                    cached: false,
                });
            }
            Err(fault) => {
                let err = BodyError::from_fault(fault);
                match delays.next() {
                    Some(delay) if err.retryable() => tokio::time::sleep(*delay).await,
                    _ => return Err(err),
                }
            }
        }
    }
}
