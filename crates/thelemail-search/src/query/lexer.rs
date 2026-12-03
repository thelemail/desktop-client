use super::ast::{Limits, QueryError, QueryErrorCode, Range};
use crate::text::is_space;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    LParen,
    RParen,
    LBrace,
    RBrace,
    Minus,
    Plus,
    Or,
    And,
    Around,
    Quoted(String),
    Word(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub range: Range,
    pub spaced: bool,
}

impl Token {
    pub fn is_stop(token: Option<&Token>) -> bool {
        token.is_none_or(|t| matches!(t.kind, Kind::RParen | Kind::RBrace))
    }

    pub fn is_operator(token: Option<&Token>) -> bool {
        token.is_some_and(|t| matches!(t.kind, Kind::Or | Kind::And | Kind::Around))
    }
}

fn bracket(c: char) -> Option<Kind> {
    match c {
        '(' => Some(Kind::LParen),
        ')' => Some(Kind::RParen),
        '{' => Some(Kind::LBrace),
        '}' => Some(Kind::RBrace),
        _ => None,
    }
}

fn ends_word(c: Option<char>) -> bool {
    c.is_none_or(|c| is_space(c) || c == '"' || bracket(c).is_some())
}

fn keyword(raw: &str) -> Option<Kind> {
    if raw.eq_ignore_ascii_case("OR") {
        Some(Kind::Or)
    } else if raw.eq_ignore_ascii_case("AND") {
        Some(Kind::And)
    } else if raw.eq_ignore_ascii_case("AROUND") {
        Some(Kind::Around)
    } else {
        None
    }
}

pub fn tokenize(input: &str) -> Result<Vec<Token>, QueryError> {
    let chars: Vec<char> = input.chars().collect();
    let mut at = Vec::with_capacity(chars.len() + 1);
    let mut offset = 0;
    for c in &chars {
        at.push(offset);
        offset += c.len_utf16();
    }
    at.push(offset);
    let total = offset;

    if input.len() > Limits::BYTES {
        let mut bytes = 0;
        let mut end = 0;
        for c in &chars {
            bytes += c.len_utf8();
            if bytes > Limits::BYTES {
                break;
            }
            end += c.len_utf16();
        }
        return Err(QueryError::new(
            QueryErrorCode::TooLong,
            Range::new(end, total),
        ));
    }

    let mut tokens: Vec<Token> = Vec::new();
    let mut i = 0;
    let mut spaced = true;
    while i < chars.len() {
        let c = chars[i];
        if is_space(c) {
            spaced = true;
            i += 1;
            continue;
        }
        let atom_start = spaced
            || tokens
                .last()
                .is_some_and(|t| matches!(t.kind, Kind::LParen | Kind::LBrace));
        if let Some(kind) = bracket(c) {
            tokens.push(Token {
                kind,
                range: Range::new(at[i], at[i + 1]),
                spaced,
            });
            i += 1;
        } else if (c == '-' || c == '+') && atom_start {
            let next = chars.get(i + 1).copied();
            if next.is_none_or(|n| is_space(n) || n == ')' || n == '}') {
                return Err(QueryError::new(
                    QueryErrorCode::DanglingOperator,
                    Range::new(at[i], at[i + 1]),
                ));
            }
            let kind = if c == '-' { Kind::Minus } else { Kind::Plus };
            tokens.push(Token {
                kind,
                range: Range::new(at[i], at[i + 1]),
                spaced,
            });
            i += 1;
        } else if c == '"' {
            let start = i;
            let mut value = String::new();
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                let d = chars[i];
                if d == '\\' && matches!(chars.get(i + 1), Some('"') | Some('\\')) {
                    value.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                if d == '"' {
                    closed = true;
                    i += 1;
                    break;
                }
                value.push(d);
                i += 1;
            }
            if !closed {
                return Err(QueryError::new(
                    QueryErrorCode::UnterminatedQuote,
                    Range::new(at[start], total),
                ));
            }
            tokens.push(Token {
                kind: Kind::Quoted(value),
                range: Range::new(at[start], at[i]),
                spaced,
            });
        } else {
            let start = i;
            while !ends_word(chars.get(i).copied()) {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            let range = Range::new(at[start], at[i]);
            let kind = keyword(&raw).unwrap_or(Kind::Word(raw));
            tokens.push(Token {
                kind,
                range,
                spaced,
            });
        }
        spaced = false;
    }
    Ok(tokens)
}
