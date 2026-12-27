use std::sync::Arc;

use crate::Core;
use crate::api::ApiError;
use crate::mirror::{ReaderFault, reader_body};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HeadersError {
    #[error("locked")]
    Locked,
    #[error("decrypt failed")]
    DecryptFailed,
    #[error("load failed")]
    LoadFailed(ApiError),
}

fn starts_with_field(mime: &[u8]) -> bool {
    let name = mime
        .iter()
        .take_while(|&&b| matches!(b, b'!'..=b'9' | b';'..=b'~'))
        .count();
    name > 0 && mime.get(name) == Some(&b':')
}

fn blank_line(mime: &[u8]) -> Option<usize> {
    let newline = |at: usize| match (mime.get(at), mime.get(at + 1)) {
        (Some(b'\r'), Some(b'\n')) => Some(at + 2),
        (Some(b'\n'), _) => Some(at + 1),
        _ => None,
    };
    (0..mime.len()).find(|&at| newline(at).and_then(newline).is_some())
}

pub fn split_mime_headers(mime: &str) -> String {
    let bytes = mime.as_bytes();
    if !starts_with_field(bytes) {
        return String::new();
    }
    let block = blank_line(bytes).map_or(mime, |at| &mime[..at]);
    block.trim_end_matches(['\r', '\n']).to_owned()
}

pub async fn original_headers(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
) -> Result<String, HeadersError> {
    let mirrored = {
        let core = core.clone();
        let (account, id) = (account_id.to_owned(), message_id.to_owned());
        tokio::task::spawn_blocking(move || core.mirror().message(&account, &id))
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
    };
    let in_mirror = mirrored.is_some();
    let mime = match mirrored.and_then(|m| m.mime) {
        Some(mime) => mime,
        None => {
            let bytes = reader_body(core, account_id, message_id, in_mirror, || {})
                .await
                .map_err(|fault| match fault {
                    ReaderFault::Decrypt(code) if code == "locked" => HeadersError::Locked,
                    ReaderFault::Decrypt(_) => HeadersError::DecryptFailed,
                    ReaderFault::Api(err) => HeadersError::LoadFailed(err),
                })?;
            String::from_utf8_lossy(&bytes).into_owned()
        }
    };
    Ok(split_mime_headers(&mime))
}
