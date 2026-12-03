use std::sync::LazyLock;

use regex::Regex;

use super::ast::{
    DateBound, HasValue, Node, NodeKind, ParticipantRole, ParticipantValue, QueryError,
    QueryErrorCode, QuerySnapshot, Range, SizeOp, StateValue, SystemScope, TextField,
};
use super::dates::{absolute_date, relative_date};
use crate::text::{
    ascii_lower, code_points, fold_text, is_address, is_space, normalize, strip_angles, trim,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterDef {
    Field(TextField),
    Participant(ParticipantRole),
    Filename,
    Filetype,
    Has,
    In,
    Label,
    Is,
    Date(DateBound),
    Relative(DateBound),
    Size(SizeOp),
    DeliveredTo,
    List,
    MsgId,
}

pub const FILTERS: &[(&str, FilterDef)] = &[
    ("subject", FilterDef::Field(TextField::Subject)),
    ("body", FilterDef::Field(TextField::Body)),
    ("attachment", FilterDef::Field(TextField::Attachment)),
    ("from", FilterDef::Participant(ParticipantRole::From)),
    ("to", FilterDef::Participant(ParticipantRole::To)),
    ("cc", FilterDef::Participant(ParticipantRole::Cc)),
    ("bcc", FilterDef::Participant(ParticipantRole::Bcc)),
    ("filename", FilterDef::Filename),
    ("filetype", FilterDef::Filetype),
    ("has", FilterDef::Has),
    ("in", FilterDef::In),
    ("label", FilterDef::Label),
    ("is", FilterDef::Is),
    ("after", FilterDef::Date(DateBound::After)),
    ("newer", FilterDef::Date(DateBound::After)),
    ("before", FilterDef::Date(DateBound::Before)),
    ("older", FilterDef::Date(DateBound::Before)),
    ("newer_than", FilterDef::Relative(DateBound::After)),
    ("older_than", FilterDef::Relative(DateBound::Before)),
    ("size", FilterDef::Size(SizeOp::Gt)),
    ("larger", FilterDef::Size(SizeOp::Gt)),
    ("smaller", FilterDef::Size(SizeOp::Lt)),
    ("deliveredto", FilterDef::DeliveredTo),
    ("list", FilterDef::List),
    ("rfc822msgid", FilterDef::MsgId),
];

const GMAIL_NAMES: &[(&str, Option<&str>)] = &[("category", None), ("smartlabel", None)];
const GMAIL_IS: &[(&str, Option<&str>)] = &[
    ("important", None),
    ("muted", None),
    ("chat", None),
    ("snoozed", Some("in:snoozed")),
];
const GMAIL_IN: &[(&str, Option<&str>)] = &[("chats", None), ("important", None)];
const GMAIL_HAS: &[(&str, Option<&str>)] = &[("drive", None), ("youtube", None)];

static GMAIL_MARK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:yellow|orange|red|purple|blue|green)-(?:star|bang|guillemet|check|info|question)$|^(?:red-bang|orange-guillemet|yellow-bang|green-check|blue-info|purple-question)$",
    )
    .unwrap()
});
static FILETYPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}][\p{L}\p{N}+._-]*$").unwrap());

fn gmail(table: &[(&str, Option<&'static str>)], key: &str) -> Option<Option<&'static str>> {
    table.iter().find(|(k, _)| *k == key).map(|(_, hint)| *hint)
}

pub fn lookup_filter(name: &str) -> Option<FilterDef> {
    let key = ascii_lower(name);
    FILTERS.iter().find(|(k, _)| *k == key).map(|(_, def)| *def)
}

fn distance(a: &str, b: &str) -> usize {
    let a: Vec<u16> = a.encode_utf16().collect();
    let b: Vec<u16> = b.encode_utf16().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let next = row[j];
            row[j] = (row[j] + 1)
                .min(row[j - 1] + 1)
                .min(prev + usize::from(a[i - 1] != b[j - 1]));
            prev = next;
        }
    }
    row[b.len()]
}

fn nearest_filter(name: &str) -> Option<String> {
    let mut best = None;
    let mut best_score = 3;
    for (candidate, _) in FILTERS {
        let score = distance(name, candidate);
        if score < best_score {
            best = Some(*candidate);
            best_score = score;
        }
    }
    best.map(|b| format!("{b}:"))
}

pub fn reject_unknown(name: &str, range: Range) -> QueryError {
    let key = ascii_lower(name);
    if let Some(hint) = gmail(GMAIL_NAMES, &key) {
        return QueryError::named(QueryErrorCode::GmailOnly, range, format!("{key}:")).hinted(hint);
    }
    QueryError::named(QueryErrorCode::UnsupportedFilter, range, format!("{name}:"))
        .hinted(nearest_filter(&key).as_deref())
}

fn pick<T: Copy>(
    name: &str,
    value: &str,
    range: Range,
    parse: impl Fn(&str) -> Option<T>,
    table: &[(&str, Option<&'static str>)],
) -> Result<T, QueryError> {
    let key = ascii_lower(value);
    if let Some(v) = parse(&key) {
        return Ok(v);
    }
    if let Some(hint) = gmail(table, &key) {
        return Err(
            QueryError::named(QueryErrorCode::GmailOnly, range, format!("{name}:{key}"))
                .hinted(hint),
        );
    }
    Err(QueryError::named(
        QueryErrorCode::InvalidValue,
        range,
        format!("{name}:"),
    ))
}

fn has_value(value: &str, range: Range) -> Result<HasValue, QueryError> {
    let key = ascii_lower(value);
    if GMAIL_MARK.is_match(&key) {
        return Err(
            QueryError::named(QueryErrorCode::GmailOnly, range, format!("has:{key}"))
                .hinted(Some("is:starred")),
        );
    }
    pick("has", value, range, HasValue::parse, GMAIL_HAS)
}

fn address(name: &str, value: &str, range: Range) -> Result<String, QueryError> {
    let folded = fold_text(trim(value));
    if !is_address(&folded) {
        return Err(QueryError::named(
            QueryErrorCode::InvalidValue,
            range,
            format!("{name}:"),
        ));
    }
    Ok(folded)
}

pub fn participant_value(
    role: ParticipantRole,
    value: &str,
    quoted: bool,
    range: Range,
) -> Result<Node, QueryError> {
    let trimmed = trim(value);
    let node = |value| Ok(Node::new(NodeKind::Participant { role, value }, range));
    if trimmed.is_empty() {
        return Err(QueryError::named(
            QueryErrorCode::MissingValue,
            range,
            format!("{}:", role.as_str()),
        ));
    }
    if !quoted && ascii_lower(trimmed) == "me" {
        return node(ParticipantValue::Me);
    }
    if trimmed.contains('@') {
        return node(ParticipantValue::Address(address(
            role.as_str(),
            trimmed,
            range,
        )?));
    }
    let prefix = !quoted && trimmed.ends_with('*');
    let text = fold_text(if prefix {
        &trimmed[..trimmed.len() - 1]
    } else {
        trimmed
    });
    if !quoted && text.contains('*') {
        return Err(QueryError::new(QueryErrorCode::InvalidWildcard, range));
    }
    if prefix && code_points(&text) < 2 {
        return Err(QueryError::new(QueryErrorCode::PrefixTooShort, range));
    }
    node(ParticipantValue::Name { text, prefix })
}

fn size(value: &str) -> Option<u64> {
    let lower = ascii_lower(value);
    let body = lower.strip_suffix('b').unwrap_or(&lower);
    let (digits, multiplier) = if let Some(d) = body.strip_suffix('k') {
        (d, 1_000)
    } else if let Some(d) = body.strip_suffix('m') {
        (d, 1_000_000)
    } else {
        (body, 1)
    };
    if digits.is_empty() || digits.len() > 15 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let bytes = digits.parse::<u64>().ok()?.checked_mul(multiplier)?;
    (bytes < (1 << 53)).then_some(bytes)
}

pub fn scalar_value(
    name: &str,
    def: FilterDef,
    value: &str,
    range: Range,
    snapshot: &QuerySnapshot,
) -> Result<Node, QueryError> {
    let trimmed = trim(value);
    let label = format!("{}:", ascii_lower(name));
    let invalid = |code| QueryError::named(code, range, label.clone());
    if trimmed.is_empty() {
        return Err(invalid(QueryErrorCode::MissingValue));
    }
    let kind = match def {
        FilterDef::Filename => NodeKind::Filename {
            text: fold_text(trimmed),
        },
        FilterDef::Filetype => {
            let folded = fold_text(trimmed);
            let text = folded.strip_prefix('.').unwrap_or(&folded).to_owned();
            if !FILETYPE.is_match(&text) {
                return Err(invalid(QueryErrorCode::InvalidValue));
            }
            NodeKind::Filetype { text }
        }
        FilterDef::Has => NodeKind::Has {
            value: has_value(trimmed, range)?,
        },
        FilterDef::In => {
            let key = ascii_lower(trimmed);
            if let Some(scope) = SystemScope::parse(&key) {
                NodeKind::Scope { scope }
            } else if let Some(hint) = gmail(GMAIL_IN, &key) {
                return Err(QueryError::named(
                    QueryErrorCode::GmailOnly,
                    range,
                    format!("in:{key}"),
                )
                .hinted(hint));
            } else {
                NodeKind::Folder {
                    path: normalize(trimmed).into_owned(),
                }
            }
        }
        FilterDef::Label => NodeKind::Label {
            name: normalize(trimmed).into_owned(),
        },
        FilterDef::Is => NodeKind::State {
            state: pick("is", trimmed, range, StateValue::parse, GMAIL_IS)?,
        },
        FilterDef::Date(bound) => {
            let at = absolute_date(trimmed, &snapshot.time_zone)
                .ok_or_else(|| invalid(QueryErrorCode::InvalidDate))?;
            NodeKind::Date { bound, at }
        }
        FilterDef::Relative(bound) => {
            let at = relative_date(trimmed, snapshot.now, &snapshot.time_zone)
                .ok_or_else(|| invalid(QueryErrorCode::InvalidRelative))?;
            NodeKind::Date { bound, at }
        }
        FilterDef::Size(op) => NodeKind::Size {
            op,
            bytes: size(trimmed).ok_or_else(|| invalid(QueryErrorCode::InvalidSize))?,
        },
        FilterDef::DeliveredTo => NodeKind::DeliveredTo {
            address: address("deliveredto", trimmed, range)?,
        },
        FilterDef::List => {
            let text = fold_text(strip_angles(trimmed));
            if text.is_empty() {
                return Err(invalid(QueryErrorCode::MissingValue));
            }
            NodeKind::List { value: text }
        }
        FilterDef::MsgId => {
            let id = normalize(strip_angles(trimmed)).into_owned();
            if id.is_empty() || id.chars().any(is_space) {
                return Err(invalid(QueryErrorCode::InvalidValue));
            }
            NodeKind::MsgId { id }
        }
        FilterDef::Field(_) | FilterDef::Participant(_) => {
            return Err(invalid(QueryErrorCode::InvalidValue));
        }
    };
    Ok(Node::new(kind, range))
}
