use std::sync::Arc;

use crate::Core;
use crate::api::ApiError;
use crate::api::messages::{self, ReportKind, ReportRequest};
use crate::collections::rules::js_trim;

use super::headers::original_headers;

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
