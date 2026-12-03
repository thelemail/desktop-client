use std::sync::Arc;

use crate::Core;
use crate::api::ApiError;
use crate::api::messages::{self, ReportKind, ReportRequest};
use crate::collections::rules::js_trim;

use super::headers::original_headers;
use super::{SystemFolder, Undo, Verb, act};

const MAX_HEADER_BYTES: usize = 65536;
const MAX_ADDRESS_UNITS: usize = 320;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportOutcome {
    pub headers_requested: bool,
    pub headers_included: bool,
    pub duplicate: bool,
}

pub(crate) fn utf16_prefix(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..at];
        }
    }
    text
}

pub fn cap_header_bytes(block: &str, max: usize) -> String {
    let bytes = block.as_bytes();
    if bytes.len() <= max {
        return block.to_owned();
    }
    let mut cut = &bytes[..max];
    if let Some(newline) = cut.iter().rposition(|&b| b == b'\n')
        && newline > 0
    {
        cut = &cut[..newline];
    }
    let text = String::from_utf8_lossy(cut);
    let text = text.trim_end_matches('\u{FFFD}');
    text.strip_suffix('\r').unwrap_or(text).to_owned()
}

pub fn build_report_request(
    kind: ReportKind,
    consent: bool,
    headers: Option<&str>,
    sender_address: Option<&str>,
) -> ReportRequest {
    let mut request = ReportRequest {
        kind,
        headers: None,
        sender_address: None,
    };
    if !consent {
        return request;
    }
    let block = js_trim(headers.unwrap_or_default());
    if !block.is_empty() {
        request.headers = Some(cap_header_bytes(block, MAX_HEADER_BYTES));
    }
    let address = js_trim(sender_address.unwrap_or_default());
    if !address.is_empty() {
        request.sender_address = Some(utf16_prefix(address, MAX_ADDRESS_UNITS).to_owned());
    }
    request
}

pub async fn submit_report(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    kind: ReportKind,
    include_headers: bool,
    sender_address: Option<&str>,
) -> Result<ReportOutcome, ApiError> {
    let headers = if include_headers {
        original_headers(core, account_id, message_id).await.ok()
    } else {
        None
    };
    let request = build_report_request(kind, include_headers, headers.as_deref(), sender_address);
    let mut outcome = ReportOutcome {
        headers_requested: include_headers,
        headers_included: request.headers.is_some(),
        duplicate: false,
    };
    match messages::report(core.api(), account_id, message_id, &request).await {
        Ok(()) => Ok(outcome),
        Err(ApiError::Conflict(_)) => {
            outcome.duplicate = true;
            Ok(outcome)
        }
        Err(err) => Err(err),
    }
}

pub async fn header_consent(core: &Arc<Core>, account_id: &str) -> Result<Option<bool>, ApiError> {
    if core.account().settings(account_id).data().is_none() {
        crate::account::load_settings(core, account_id).await;
    }
    core.account()
        .settings(account_id)
        .data()
        .map(|s| s.privacy.share_spam_headers)
        .ok_or(ApiError::Network)
}

pub async fn save_header_consent(
    core: &Arc<Core>,
    account_id: &str,
    share: bool,
) -> Result<(), ApiError> {
    let Some(settings) = core.account().settings(account_id).data().cloned() else {
        return Err(ApiError::Request);
    };
    let mut privacy = settings.privacy;
    privacy.share_spam_headers = Some(share);
    crate::account::persist_privacy(core, account_id, privacy).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    pub outcome: ReportOutcome,
    pub moved: bool,
    pub undo: Option<Undo>,
}

pub async fn report_and_spam(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    kind: ReportKind,
    include_headers: bool,
) -> Result<Reported, ApiError> {
    let row = core.mailbox().find_any(account_id, message_id);
    let sender = include_headers
        .then(|| row.as_ref().map(|r| r.from_addr.clone()))
        .flatten();
    let outcome = submit_report(
        core,
        account_id,
        message_id,
        kind,
        include_headers,
        sender.as_deref(),
    )
    .await?;
    let already = row
        .as_ref()
        .is_some_and(|r| r.folder.is(SystemFolder::Spam));
    let (moved, undo) = match act(core, account_id, message_id, Verb::Spam).await {
        Ok(undo) => (true, undo.filter(|_| !already)),
        Err(_) => (false, None),
    };
    Ok(Reported {
        outcome,
        moved,
        undo,
    })
}

const REPORT_PARALLEL: usize = 8;

pub async fn report_and_spam_many(
    core: &Arc<Core>,
    account_id: &str,
    ids: &[String],
    kind: ReportKind,
    include_headers: bool,
) -> (usize, usize) {
    use futures_util::{StreamExt, stream};
    let jobs: Vec<_> = ids
        .iter()
        .cloned()
        .map(|id| async move {
            report_and_spam(core, account_id, &id, kind, include_headers)
                .await
                .is_ok()
        })
        .collect();
    let results: Vec<bool> = stream::iter(jobs).buffered(REPORT_PARALLEL).collect().await;
    let ok = results.iter().filter(|done| **done).count();
    (ok, results.len() - ok)
}
