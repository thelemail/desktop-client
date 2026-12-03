use thelemail_core::search::Preview;
use thelemail_i18n::m;
use thelemail_search::compile::Resolution;
use thelemail_search::engine::Completions;
use thelemail_search::query::{NodeKind, ParsedQuery, QueryError, QueryErrorCode, Range};

pub const OPERATORS: [&str; 6] = [
    "from:",
    "is:unread",
    "is:starred",
    "has:attachment",
    "in:",
    "label:",
];
pub const MAX_HISTORY: usize = 5;
pub const MAX_NAMES: usize = 6;

#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    History(String),
    Collection { label: bool, path: String },
    Person { name: String, address: String },
    Word(String),
    Match(usize),
    Operator(&'static str),
    All,
}

pub struct Pools<'a> {
    pub history: &'a [String],
    pub folders: &'a [String],
    pub labels: &'a [String],
    pub completions: &'a Completions,
    pub preview: &'a Preview,
}

pub fn last_token(draft: &str) -> &str {
    draft.rsplit(char::is_whitespace).next().unwrap_or("")
}

pub fn operator_suggestions(draft: &str) -> Vec<&'static str> {
    if draft.trim().is_empty() {
        return OPERATORS.to_vec();
    }
    let token = last_token(draft).to_lowercase();
    if token.is_empty() || token.contains(':') {
        return Vec::new();
    }
    OPERATORS
        .into_iter()
        .filter(|op| op.starts_with(&token) && *op != token)
        .collect()
}

fn collection_prefix(token: &str) -> Option<(bool, String)> {
    let token = token.strip_prefix('-').unwrap_or(token);
    let (name, rest) = token.split_once(':')?;
    let label = match name.to_lowercase().as_str() {
        "label" => true,
        "in" => false,
        _ => return None,
    };
    let rest = rest.strip_prefix('"').unwrap_or(rest);
    if rest.contains('"') {
        return None;
    }
    Some((label, rest.to_lowercase()))
}

pub fn history_matches<'a>(history: &'a [String], draft: &str) -> Vec<&'a String> {
    let prefix = draft.trim().to_lowercase();
    history
        .iter()
        .filter(|h| h.to_lowercase().starts_with(&prefix) && h.as_str() != draft.trim())
        .collect()
}

pub fn choices(draft: &str, pools: &Pools) -> Vec<Choice> {
    let typed = !draft.trim().is_empty();
    let last = last_token(draft);
    let mut out = Vec::new();
    let history: Vec<&String> = if typed {
        history_matches(pools.history, draft)
    } else {
        pools.history.iter().collect()
    };
    out.extend(
        history
            .into_iter()
            .take(MAX_HISTORY)
            .map(|h| Choice::History(h.clone())),
    );
    if let Some((label, want)) = collection_prefix(last) {
        let pool = if label { pools.labels } else { pools.folders };
        out.extend(
            pool.iter()
                .filter(|path| path.to_lowercase().contains(&want))
                .take(MAX_NAMES)
                .map(|path| Choice::Collection {
                    label,
                    path: path.clone(),
                }),
        );
    }
    if typed && !last.contains(':') {
        out.extend(pools.completions.people.iter().map(|p| Choice::Person {
            name: p.name.clone(),
            address: p.address.clone(),
        }));
        out.extend(
            pools
                .completions
                .terms
                .iter()
                .map(|t| Choice::Word(t.clone())),
        );
    }
    if typed {
        out.extend((0..pools.preview.rows.len()).map(Choice::Match));
    }
    out.extend(
        operator_suggestions(draft)
            .into_iter()
            .map(Choice::Operator),
    );
    if typed {
        out.push(Choice::All);
    }
    out
}

pub fn replace_last(draft: &str, text: &str) -> String {
    let cut = draft
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    format!("{}{}", &draft[..cut], text)
}

pub fn apply_operator(draft: &str, op: &str) -> String {
    let last = last_token(draft);
    if !last.is_empty() && !last.contains(':') && op.starts_with(&last.to_lowercase()) {
        return replace_last(draft, op);
    }
    if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
        return format!("{draft} {op}");
    }
    format!("{draft}{op}")
}

pub fn quoted(value: &str) -> String {
    if value
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '"' | '(' | ')' | ':' | '{' | '}'))
    {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_owned()
    }
}

pub fn collection_token(draft: &str, label: bool, path: &str) -> String {
    let negated = if last_token(draft).starts_with('-') {
        "-"
    } else {
        ""
    };
    let op = if label { "label" } else { "in" };
    replace_last(draft, &format!("{negated}{op}:{} ", quoted(path)))
}

pub fn byte_at(text: &str, unit: usize) -> usize {
    let mut seen = 0;
    for (i, c) in text.char_indices() {
        if seen >= unit {
            return i;
        }
        seen += c.len_utf16();
    }
    text.len()
}

pub fn bytes(text: &str, range: Range) -> std::ops::Range<usize> {
    let start = byte_at(text, range.start);
    start..byte_at(text, range.end).max(start)
}

pub fn replace_range(text: &str, range: Range, replacement: &str) -> String {
    let at = bytes(text, range);
    format!("{}{}{}", &text[..at.start], replacement, &text[at.end..])
}

pub fn without(text: &str, range: Range) -> String {
    replace_range(text, range, "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipKind {
    Scope,
    Folder,
    Label,
    Filter,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chip {
    pub text: String,
    pub kind: ChipKind,
    pub negated: bool,
    pub range: Range,
    pub matches: usize,
    pub descendants: usize,
}

pub fn chips(query: &ParsedQuery, text: &str, resolved: &[Resolution]) -> Vec<Chip> {
    let Some(root) = &query.root else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for top in root.conjuncts() {
        let (node, negated) = match &top.kind {
            NodeKind::Not(child) => (child.as_ref(), true),
            _ => (top, false),
        };
        let kind = match &node.kind {
            NodeKind::Term { .. }
            | NodeKind::Phrase { .. }
            | NodeKind::Literal { .. }
            | NodeKind::Prefix { .. }
            | NodeKind::And(_)
            | NodeKind::Or(_)
            | NodeKind::Around { .. }
            | NodeKind::Not(_) => continue,
            NodeKind::Scope { .. } => ChipKind::Scope,
            NodeKind::Folder { .. } => ChipKind::Folder,
            NodeKind::Label { .. } => ChipKind::Label,
            _ => ChipKind::Filter,
        };
        let r = resolved.iter().find(|r| r.range == node.range);
        out.push(Chip {
            text: text[bytes(text, top.range)].to_owned(),
            kind,
            negated,
            range: top.range,
            matches: r.map_or(0, |r| r.ids.len()),
            descendants: r.map_or(0, |r| r.descendants),
        });
    }
    out
}

pub fn error_message(error: &QueryError) -> String {
    let name = error.name.clone().unwrap_or_default();
    let hint = error.hint.clone();
    match error.code {
        QueryErrorCode::TooLong => m::search_query_error_too_long().into(),
        QueryErrorCode::TooManyNodes => m::search_query_error_too_many_nodes().into(),
        QueryErrorCode::TooDeep => m::search_query_error_too_deep().into(),
        QueryErrorCode::UnterminatedQuote => m::search_query_error_unterminated_quote().into(),
        QueryErrorCode::UnbalancedParen => m::search_query_error_unbalanced_paren().into(),
        QueryErrorCode::EmptyGroup => m::search_query_error_empty_group().into(),
        QueryErrorCode::EmptyPhrase => m::search_query_error_empty_phrase().into(),
        QueryErrorCode::DanglingOperator => m::search_query_error_dangling_operator().into(),
        QueryErrorCode::UnsupportedFilter => match hint {
            Some(hint) => m::search_query_error_unsupported_filter_hint(name, hint),
            None => m::search_query_error_unsupported_filter(name),
        },
        QueryErrorCode::GmailOnly => match hint {
            Some(hint) => m::search_query_error_gmail_only_hint(name, hint),
            None => m::search_query_error_gmail_only(name),
        },
        QueryErrorCode::MissingValue => m::search_query_error_missing_value(name),
        QueryErrorCode::InvalidValue => m::search_query_error_invalid_value(name),
        QueryErrorCode::InvalidDate => m::search_query_error_invalid_date(name),
        QueryErrorCode::InvalidRelative => m::search_query_error_invalid_relative(name),
        QueryErrorCode::InvalidSize => m::search_query_error_invalid_size(name),
        QueryErrorCode::InvalidWildcard => m::search_query_error_invalid_wildcard().into(),
        QueryErrorCode::PrefixTooShort => m::search_query_error_prefix_too_short().into(),
        QueryErrorCode::AroundDistance => m::search_query_error_around_distance().into(),
        QueryErrorCode::AroundOperand => m::search_query_error_around_operand().into(),
        QueryErrorCode::LiteralOperand => m::search_query_error_literal_operand().into(),
        QueryErrorCode::NestedScope => m::search_query_error_nested_scope().into(),
        QueryErrorCode::Unavailable => m::search_query_error_unavailable().into(),
        QueryErrorCode::UnknownFolder => m::search_query_error_unknown_folder(name),
        QueryErrorCode::UnknownLabel => m::search_query_error_unknown_label(name),
    }
}

#[cfg(test)]
mod tests {
    use thelemail_search::engine::Person;

    use super::*;

    fn pools<'a>(
        history: &'a [String],
        folders: &'a [String],
        labels: &'a [String],
        completions: &'a Completions,
        preview: &'a Preview,
    ) -> Pools<'a> {
        Pools {
            history,
            folders,
            labels,
            completions,
            preview,
        }
    }

    #[test]
    fn an_empty_field_offers_history_then_every_operator() {
        let history = vec!["invoice".to_owned()];
        let none = Completions::default();
        let preview = Preview::default();
        let got = choices("", &pools(&history, &[], &[], &none, &preview));
        assert_eq!(got[0], Choice::History("invoice".into()));
        assert_eq!(got.len(), 1 + OPERATORS.len());
        assert!(!got.contains(&Choice::All));
    }

    #[test]
    fn typing_offers_people_words_operators_and_show_all_last() {
        let completions = Completions {
            terms: vec!["invoice".into()],
            people: vec![Person {
                name: "Ada".into(),
                address: "ada@calloway.test".into(),
            }],
        };
        let preview = Preview::default();
        let got = choices("i", &pools(&[], &[], &[], &completions, &preview));
        assert_eq!(
            got,
            vec![
                Choice::Person {
                    name: "Ada".into(),
                    address: "ada@calloway.test".into()
                },
                Choice::Word("invoice".into()),
                Choice::Operator("is:unread"),
                Choice::Operator("is:starred"),
                Choice::Operator("in:"),
                Choice::All,
            ]
        );
    }

    #[test]
    fn a_collection_operator_lists_matching_unsealed_paths() {
        let labels = vec![
            "Travel".to_owned(),
            "Work/Travel".to_owned(),
            "Home".to_owned(),
        ];
        let none = Completions::default();
        let preview = Preview::default();
        let got = choices(
            "hotel -label:tra",
            &pools(&[], &[], &labels, &none, &preview),
        );
        assert_eq!(
            &got[..2],
            &[
                Choice::Collection {
                    label: true,
                    path: "Travel".into()
                },
                Choice::Collection {
                    label: true,
                    path: "Work/Travel".into()
                },
            ]
        );
        assert_eq!(
            collection_token("hotel -label:tra", true, "Work/Travel"),
            "hotel -label:Work/Travel "
        );
        assert_eq!(
            collection_token("in:pro", false, "My Projects"),
            "in:\"My Projects\" "
        );
    }

    #[test]
    fn operators_complete_the_last_word_or_append() {
        assert_eq!(apply_operator("budget fr", "from:"), "budget from:");
        assert_eq!(apply_operator("budget", "is:unread"), "budget is:unread");
        assert_eq!(apply_operator("budget ", "in:"), "budget in:");
        assert_eq!(apply_operator("", "label:"), "label:");
        assert_eq!(replace_last("from:ada pl", "plumber "), "from:ada plumber ");
    }

    #[test]
    fn history_skips_the_exact_draft() {
        let history = vec!["plumber".to_owned(), "plumber quote".to_owned()];
        assert_eq!(history_matches(&history, "plumber"), vec![&history[1]]);
        assert_eq!(history_matches(&history, "plumb").len(), 2);
    }

    #[test]
    fn utf16_ranges_map_to_byte_ranges() {
        let text = "café 📎 from:ada";
        let start = "café 📎 ".encode_utf16().count();
        let end = text.encode_utf16().count();
        assert_eq!(&text[bytes(text, Range::new(start, end))], "from:ada");
        assert_eq!(without(text, Range::new(start, end)), "café 📎");
    }

    #[test]
    fn chips_name_filters_and_skip_free_text() {
        let text = "plumber from:ada -label:Travel in:inbox";
        let parsed = thelemail_core::search::parse(text).expect("parse");
        let got: Vec<_> = chips(&parsed, text, &[])
            .into_iter()
            .map(|c| (c.text, c.kind, c.negated))
            .collect();
        assert_eq!(
            got,
            vec![
                ("from:ada".to_owned(), ChipKind::Filter, false),
                ("-label:Travel".to_owned(), ChipKind::Label, true),
                ("in:inbox".to_owned(), ChipKind::Scope, false),
            ]
        );
    }
}
