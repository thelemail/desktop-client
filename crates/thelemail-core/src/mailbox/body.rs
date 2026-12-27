use std::sync::Arc;
use std::time::Duration;

use thelemail_render::{
    BodySource, InlineParts, QuoteSplit, RenderOptions, RenderedBody, render_body_with,
    split_quoted_text,
};

use thelemail_mime::ical::Invite;

use super::invite::parse_invites;
use crate::Core;
use crate::api::ApiError;
use crate::mirror::{ReaderFault, reader_body};

const RETRY_DELAYS: [Duration; 2] = [Duration::from_millis(800), Duration::from_millis(1600)];

#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub rendered: Arc<RenderedBody>,
    pub text: Arc<QuoteSplit>,
    pub invites: Arc<Vec<Invite>>,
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

async fn render(
    mime: Vec<u8>,
    options: RenderOptions,
    extra: Arc<InlineParts>,
    cached: bool,
) -> Result<Body, BodyError> {
    tokio::task::spawn_blocking(move || {
        let rendered = render_body_with(BodySource::Mime(&mime), options, &extra);
        let text =
            thelemail_mime::extract(&mime, thelemail_mime::DEFAULT_MAX_TEXT_BYTES).plain_text;
        Body {
            invites: Arc::new(parse_invites(&rendered.calendar)),
            rendered: Arc::new(rendered),
            text: Arc::new(split_quoted_text(&text)),
            cached,
        }
    })
    .await
    .map_err(|e| BodyError::Failed(e.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Fetching,
    Retrying,
    Decrypting,
}

pub async fn load(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    options: RenderOptions,
    extra: Arc<InlineParts>,
) -> Result<Body, BodyError> {
    load_watched(core, account_id, message_id, options, extra, |_| {}).await
}

pub async fn load_watched(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    options: RenderOptions,
    extra: Arc<InlineParts>,
    watch: impl Fn(Step) + Send + Sync,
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
        return render(mime.into_bytes(), options, extra, true).await;
    }
    let mut delays = RETRY_DELAYS.iter();
    loop {
        match reader_body(core, account_id, message_id, in_mirror, || {
            watch(Step::Decrypting)
        })
        .await
        {
            Ok(mime) => return render(mime, options, extra, false).await,
            Err(fault) => {
                let err = BodyError::from_fault(fault);
                match delays.next() {
                    Some(delay) if err.retryable() => {
                        watch(Step::Retrying);
                        tokio::time::sleep(*delay).await;
                    }
                    _ => return Err(err),
                }
            }
        }
    }
}
