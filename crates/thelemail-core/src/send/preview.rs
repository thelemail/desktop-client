use serde::Serialize;
use thelemail_mime::Party;
use thelemail_render::snippet_source;

const SNIPPET_UNITS: usize = 280;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreviewParty {
    pub display: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreviewRecipient {
    pub display: String,
    pub address: String,
    pub kind: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PreviewFlags {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calendar: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bimi_domain: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessagePreview {
    pub v: u8,
    pub subject: String,
    pub sender: PreviewParty,
    pub recipients: Vec<PreviewRecipient>,
    pub snippet: String,
    pub display_date: String,
    pub flags: PreviewFlags,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivered_to: Option<String>,
}

pub struct PreviewInput<'a> {
    pub from_name: &'a str,
    pub from_address: &'a str,
    pub to: &'a [Party],
    pub cc: &'a [Party],
    pub bcc: &'a [Party],
    pub subject: &'a str,
    pub body: &'a str,
    pub calendar_method: Option<&'a str>,
}

pub(crate) fn js_prefix(s: &str, max_units: usize) -> String {
    let mut units = 0;
    let mut out = String::new();
    for c in s.chars() {
        units += c.len_utf16();
        if units > max_units {
            break;
        }
        out.push(c);
    }
    out
}

pub fn iso_millis(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.strftime("%Y-%m-%dT%H:%M:%S.%3fZ").to_string())
        .unwrap_or_default()
}

pub fn build_preview(input: &PreviewInput<'_>, include_bcc: bool, now_ms: i64) -> MessagePreview {
    let party = |kind: &'static str| {
        move |p: &Party| PreviewRecipient {
            display: p.display.clone(),
            address: p.address.clone(),
            kind,
        }
    };
    let mut recipients: Vec<PreviewRecipient> = input.to.iter().map(party("to")).collect();
    recipients.extend(input.cc.iter().map(party("cc")));
    if include_bcc {
        recipients.extend(input.bcc.iter().map(party("bcc")));
    }
    MessagePreview {
        v: 1,
        subject: input.subject.to_owned(),
        sender: PreviewParty {
            display: input.from_name.to_owned(),
            address: input.from_address.to_owned(),
        },
        recipients,
        snippet: js_prefix(&snippet_source(input.body), SNIPPET_UNITS),
        display_date: iso_millis(now_ms),
        flags: PreviewFlags {
            calendar: input.calendar_method.map(str::to_owned),
            ..PreviewFlags::default()
        },
        delivered_to: None,
    }
}

pub fn encode(preview: &MessagePreview) -> Vec<u8> {
    serde_json::to_vec(preview).expect("preview json")
}
