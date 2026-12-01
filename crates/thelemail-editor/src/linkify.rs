use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

static TLDS: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| include_str!("tlds.txt").lines().collect());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tk {
    Word,
    UWord,
    AsciiNumerical,
    AlphaNumerical,
    Num,
    Tld,
    Utld,
    Scheme,
    SlashScheme,
    Localhost,
    Emoji,
    Ws,
    Nl,
    Sym,
    Punct(char),
}

impl Tk {
    fn domain(self) -> bool {
        matches!(
            self,
            Tk::Word
                | Tk::UWord
                | Tk::AsciiNumerical
                | Tk::AlphaNumerical
                | Tk::Num
                | Tk::Tld
                | Tk::Utld
                | Tk::Scheme
                | Tk::SlashScheme
                | Tk::Localhost
                | Tk::Emoji
        )
    }

    fn tld(self) -> bool {
        matches!(self, Tk::Tld | Tk::Utld)
    }

    fn localpart(self) -> bool {
        matches!(self, Tk::Sym)
            || matches!(
                self,
                Tk::Punct(
                    '&' | '\''
                        | '*'
                        | '\\'
                        | '`'
                        | '^'
                        | '$'
                        | '='
                        | '-'
                        | '{'
                        | '}'
                        | '%'
                        | '|'
                        | '+'
                        | '#'
                        | '?'
                        | '/'
                        | '~'
                        | '_'
                )
            )
    }

    fn qs_accepting(self) -> bool {
        self.domain()
            || matches!(self, Tk::Sym)
            || matches!(
                self,
                Tk::Punct(
                    '&' | '*'
                        | '@'
                        | '\\'
                        | '`'
                        | '^'
                        | '$'
                        | '='
                        | '-'
                        | '%'
                        | '|'
                        | '+'
                        | '#'
                        | '/'
                        | '~'
                        | '_'
                )
            )
    }

    fn qs_non_accepting(self) -> bool {
        matches!(
            self,
            Tk::Punct(
                '\'' | ':'
                    | ','
                    | '.'
                    | '!'
                    | '%'
                    | '?'
                    | '"'
                    | ';'
                    | '<'
                    | '>'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | '('
                    | ')'
                    | '（'
                    | '）'
                    | '「'
                    | '」'
                    | '『'
                    | '』'
                    | '＜'
                    | '＞'
            )
        )
    }

    fn is(self, c: char) -> bool {
        self == Tk::Punct(c)
    }
}

const PUNCT: &str = "'{}[]()<>（）「」『』＜＞&*@`^:,$.=!-%|+#?\"/;~_\\・";

const BRACKETS: [(char, char); 8] = [
    ('{', '}'),
    ('[', ']'),
    ('(', ')'),
    ('<', '>'),
    ('（', '）'),
    ('「', '」'),
    ('『', '』'),
    ('＜', '＞'),
];

struct Token {
    kind: Tk,
    range: Range<usize>,
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32,
        0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x21AA
        | 0x231A..=0x23FF | 0x24C2 | 0x25AA..=0x27BF | 0x2934..=0x2935 | 0x2B05..=0x2B55
        | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x1F000..=0x1FAFF)
}

fn scan(chars: &[char]) -> Vec<Token> {
    let lower: Vec<char> = chars.iter().map(char::to_ascii_lowercase).collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < lower.len() {
        let start = i;
        let c = lower[i];
        let kind = if PUNCT.contains(c) {
            i += 1;
            Tk::Punct(c)
        } else if c.is_ascii_digit() {
            while i < lower.len() && lower[i].is_ascii_digit() {
                i += 1;
            }
            match lower.get(i) {
                Some(n) if n.is_ascii_lowercase() => {
                    while i < lower.len() && lower[i].is_ascii_alphanumeric() {
                        i += 1;
                    }
                    Tk::AsciiNumerical
                }
                Some(n) if n.is_alphabetic() => {
                    while i < lower.len()
                        && (lower[i].is_ascii_digit()
                            || (lower[i].is_alphabetic() && !lower[i].is_ascii()))
                    {
                        i += 1;
                    }
                    Tk::AlphaNumerical
                }
                _ => Tk::Num,
            }
        } else if c.is_ascii_lowercase() {
            while i < lower.len() && lower[i].is_ascii_lowercase() {
                i += 1;
            }
            if lower.get(i).is_some_and(char::is_ascii_digit) {
                while i < lower.len() && lower[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                Tk::AsciiNumerical
            } else {
                let word: String = lower[start..i].iter().collect();
                match word.as_str() {
                    "file" | "mailto" => Tk::Scheme,
                    "http" | "https" | "ftp" | "ftps" => Tk::SlashScheme,
                    "localhost" => Tk::Localhost,
                    w if TLDS.contains(w) => Tk::Tld,
                    _ => Tk::Word,
                }
            }
        } else if c.is_alphabetic() {
            while i < lower.len() && lower[i].is_alphabetic() && !lower[i].is_ascii() {
                i += 1;
            }
            if lower.get(i).is_some_and(char::is_ascii_digit) {
                while i < lower.len()
                    && (lower[i].is_ascii_digit()
                        || (lower[i].is_alphabetic() && !lower[i].is_ascii()))
                {
                    i += 1;
                }
                Tk::AlphaNumerical
            } else {
                let word: String = lower[start..i].iter().collect();
                if TLDS.contains(word.as_str()) {
                    Tk::Utld
                } else {
                    Tk::UWord
                }
            }
        } else if c == '\n' {
            i += 1;
            Tk::Nl
        } else if c.is_whitespace() || c == '\u{FFFC}' {
            while i < lower.len()
                && lower[i] != '\n'
                && (lower[i].is_whitespace() || lower[i] == '\u{FFFC}')
            {
                i += 1;
            }
            Tk::Ws
        } else if is_emoji(c) {
            i += 1;
            while i < lower.len() {
                match lower[i] {
                    '\u{FE0F}' => i += 1,
                    '\u{200D}' if lower.get(i + 1).is_some_and(|&n| is_emoji(n)) => i += 2,
                    n if is_emoji(n) => i += 1,
                    _ => break,
                }
            }
            Tk::Emoji
        } else {
            i += 1;
            Tk::Sym
        };
        tokens.push(Token {
            kind,
            range: start..i,
        });
    }
    tokens
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum S {
    Start,
    Localpart,
    Domain,
    Scheme,
    SlashScheme,
    LocalpartAt,
    LocalpartDot,
    EmailDomain,
    EmailDomainDot,
    Email,
    EmailDomainHyphen,
    DomainHyphen,
    DomainDot,
    DomainDotTld,
    DomainDotTldColon,
    DomainDotTldColonPort,
    Url,
    UrlNonaccept,
    UrlOpen(usize),
    UrlOpenQ(usize),
    UrlOpenSyms(usize),
    SchemeColon,
    SlashSchemeColon,
    SlashSchemeColonSlash,
    UriPrefix,
    Nl,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinkKind {
    Url,
    Email,
}

impl S {
    fn accepts(self) -> Option<Option<LinkKind>> {
        match self {
            S::Email => Some(Some(LinkKind::Email)),
            S::DomainDotTld | S::DomainDotTldColonPort | S::Url | S::UrlOpenQ(_) => {
                Some(Some(LinkKind::Url))
            }
            S::Nl => Some(None),
            _ => None,
        }
    }

    fn go(self, t: Tk) -> Option<S> {
        let open = BRACKETS.iter().position(|(o, _)| t.is(*o));
        Some(match self {
            S::Start => match t {
                Tk::Punct('~') => S::Localpart,
                Tk::Scheme => S::Scheme,
                Tk::SlashScheme => S::SlashScheme,
                Tk::Localhost => S::DomainDotTld,
                Tk::Nl => S::Nl,
                t if t.domain() => S::Domain,
                _ => return None,
            },
            S::Localpart => match t {
                Tk::Punct('@') => S::LocalpartAt,
                Tk::Punct('.') => S::LocalpartDot,
                t if t.localpart() || t.domain() => S::Localpart,
                _ => return None,
            },
            S::Domain => match t {
                Tk::Punct('@') => S::LocalpartAt,
                Tk::Punct('-') => S::DomainHyphen,
                Tk::Punct('.') => S::DomainDot,
                t if t.domain() => S::Domain,
                t if t.localpart() => S::Localpart,
                _ => return None,
            },
            S::Scheme | S::SlashScheme => match t {
                Tk::Punct('@') => S::LocalpartAt,
                Tk::Punct(':') if self == S::Scheme => S::SchemeColon,
                Tk::Punct(':') => S::SlashSchemeColon,
                Tk::Punct('.') => S::DomainDot,
                Tk::Punct('-') => S::DomainHyphen,
                t if t.domain() => S::Domain,
                _ => return None,
            },
            S::LocalpartAt => match t {
                Tk::Localhost => S::Email,
                t if t.domain() => S::EmailDomain,
                _ => return None,
            },
            S::LocalpartDot => match t {
                t if t.localpart() || t.domain() => S::Localpart,
                _ => return None,
            },
            S::EmailDomain | S::Email => match t {
                Tk::Punct('.') => S::EmailDomainDot,
                Tk::Punct('-') => S::EmailDomainHyphen,
                t if t.domain() => S::EmailDomain,
                _ => return None,
            },
            S::EmailDomainDot => match t {
                t if t.tld() => S::Email,
                t if t.domain() => S::EmailDomain,
                _ => return None,
            },
            S::EmailDomainHyphen => match t {
                Tk::Punct('-') => S::EmailDomainHyphen,
                t if t.domain() => S::EmailDomain,
                _ => return None,
            },
            S::DomainHyphen => match t {
                Tk::Punct('@') => S::LocalpartAt,
                Tk::Punct('.') => S::LocalpartDot,
                Tk::Punct('-') => S::DomainHyphen,
                t if t.domain() => S::Domain,
                t if t.localpart() => S::Localpart,
                _ => return None,
            },
            S::DomainDot => match t {
                t if t.tld() => S::DomainDotTld,
                t if t.domain() => S::Domain,
                t if t.localpart() => S::Localpart,
                _ => return None,
            },
            S::DomainDotTld => match t {
                Tk::Punct('.') => S::DomainDot,
                Tk::Punct('-') => S::DomainHyphen,
                Tk::Punct('@') => S::LocalpartAt,
                Tk::Punct(':') => S::DomainDotTldColon,
                Tk::Punct('/') => S::Url,
                t if t.domain() => S::Domain,
                t if t.localpart() => S::Localpart,
                _ => return None,
            },
            S::DomainDotTldColon => match t {
                Tk::Num => S::DomainDotTldColonPort,
                _ => return None,
            },
            S::DomainDotTldColonPort => match t {
                Tk::Punct('/') => S::Url,
                _ => return None,
            },
            S::Url | S::UrlNonaccept => match (open, t) {
                (Some(pair), _) => S::UrlOpen(pair),
                (_, t) if t.qs_non_accepting() => S::UrlNonaccept,
                (_, t) if t.qs_accepting() => S::Url,
                _ => return None,
            },
            S::UrlOpen(pair) | S::UrlOpenQ(pair) | S::UrlOpenSyms(pair) => {
                if t.is(BRACKETS[pair].1) {
                    S::Url
                } else if t.qs_non_accepting() {
                    S::UrlOpenSyms(pair)
                } else if t.qs_accepting() {
                    S::UrlOpenQ(pair)
                } else {
                    return None;
                }
            }
            S::SchemeColon => match t {
                Tk::Punct('/' | '?') => S::Url,
                t if t.domain() => S::Url,
                _ => return None,
            },
            S::SlashSchemeColon => match t {
                Tk::Punct('/') => S::SlashSchemeColonSlash,
                _ => return None,
            },
            S::SlashSchemeColonSlash => match t {
                Tk::Punct('/') => S::UriPrefix,
                _ => return None,
            },
            S::UriPrefix => match t {
                Tk::Punct('/') => S::Url,
                t if t.domain() || t.qs_accepting() => S::Url,
                _ => return None,
            },
            S::Nl => return None,
        })
    }
}

struct Multi {
    link: Option<LinkKind>,
    tokens: Range<usize>,
}

fn parse(tokens: &[Token]) -> Vec<Multi> {
    let mut multis = Vec::new();
    let mut text_start: Option<usize> = None;
    let mut cursor = 0;
    let flush_text = |multis: &mut Vec<Multi>, text_start: &mut Option<usize>, end: usize| {
        if let Some(start) = text_start.take() {
            multis.push(Multi {
                link: None,
                tokens: start..end,
            });
        }
    };
    while cursor < tokens.len() {
        let mut state = S::Start;
        while cursor < tokens.len() && state.go(tokens[cursor].kind).is_none() {
            text_start.get_or_insert(cursor);
            cursor += 1;
        }
        let begin = cursor;
        let mut accepted: Option<(usize, Option<LinkKind>)> = None;
        while cursor < tokens.len() {
            let Some(next) = state.go(tokens[cursor].kind) else {
                break;
            };
            state = next;
            cursor += 1;
            if let Some(kind) = state.accepts() {
                accepted = Some((cursor, kind));
            }
        }
        match accepted {
            None => {
                cursor = begin;
                if cursor < tokens.len() {
                    text_start.get_or_insert(cursor);
                    cursor += 1;
                }
            }
            Some((end, kind)) => {
                flush_text(&mut multis, &mut text_start, begin);
                cursor = end;
                multis.push(Multi {
                    link: kind,
                    tokens: begin..end,
                });
            }
        }
    }
    flush_text(&mut multis, &mut text_start, tokens.len());
    multis
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub range: Range<usize>,
    pub value: String,
    pub href: String,
}

pub fn whole_word_links(word: &str) -> Vec<Found> {
    let chars: Vec<char> = word.chars().collect();
    let mut byte = Vec::with_capacity(chars.len() + 1);
    let mut offset = 0;
    for c in &chars {
        byte.push(offset);
        offset += c.len_utf8();
    }
    byte.push(offset);
    let tokens = scan(&chars);
    let multis = parse(&tokens);
    let span = |m: &Multi| {
        byte[tokens[m.tokens.start].range.start]..byte[tokens[m.tokens.end - 1].range.end]
    };
    let valid = match multis.as_slice() {
        [only] => only.link.is_some(),
        [open, middle, close] => {
            middle.link.is_some()
                && matches!(
                    (&word[span(open)], &word[span(close)]),
                    ("(", ")") | ("[", "]")
                )
        }
        _ => false,
    };
    if !valid {
        return Vec::new();
    }
    multis
        .iter()
        .filter_map(|m| {
            let kind = m.link?;
            let range = span(m);
            let value = word[range.clone()].to_owned();
            let href = match kind {
                LinkKind::Email => format!("mailto:{value}"),
                LinkKind::Url => {
                    let first = &tokens[m.tokens.start];
                    let has_protocol = m.tokens.len() >= 2
                        && first.kind != Tk::Localhost
                        && tokens[m.tokens.start + 1].kind == Tk::Punct(':');
                    if has_protocol {
                        value.clone()
                    } else {
                        format!("http://{value}")
                    }
                }
            };
            Some(Found { range, value, href })
        })
        .collect()
}
