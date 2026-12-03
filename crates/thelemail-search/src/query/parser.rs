use super::ast::{
    Limits, Node, NodeKind, ParticipantRole, QueryError, QueryErrorCode, QuerySnapshot, Range,
    TextLane,
};
use super::filters::{FilterDef, lookup_filter, participant_value, reject_unknown, scalar_value};
use super::lexer::{Kind, Token};
use crate::text::{ascii_lower, code_points, collapse_spaces, fold_text, is_identifier, trim};

#[derive(Clone, Copy)]
enum Scope {
    Field,
    Participant(ParticipantRole),
}

type Parsed = Result<Node, QueryError>;

fn lane_of(text: &str) -> TextLane {
    if is_identifier(text) {
        TextLane::Identifier
    } else {
        TextLane::Word
    }
}

fn filter_name(raw: &str) -> Option<&str> {
    let at = raw.find(':')?;
    if at == 0 {
        return None;
    }
    let name = &raw[..at];
    let mut bytes = name.bytes();
    let first = bytes.next()?;
    if !first.is_ascii_alphabetic() || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    if raw[at + 1..].starts_with("//") {
        return None;
    }
    Some(name)
}

pub struct Parser<'a> {
    tokens: Vec<Token>,
    input_len: usize,
    snapshot: &'a QuerySnapshot,
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    pub fn new(tokens: Vec<Token>, input_len: usize, snapshot: &'a QuerySnapshot) -> Self {
        Self {
            tokens,
            input_len,
            snapshot,
            pos: 0,
            depth: 0,
        }
    }

    pub fn parse(mut self) -> Result<Option<Node>, QueryError> {
        if self.tokens.is_empty() {
            return Ok(None);
        }
        let node = self.or(None)?;
        if let Some(rest) = self.peek() {
            let code = if Token::is_stop(Some(rest)) {
                QueryErrorCode::UnbalancedParen
            } else {
                QueryErrorCode::DanglingOperator
            };
            return Err(QueryError::new(code, rest.range));
        }
        Ok(Some(node))
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn end(&self) -> Range {
        Range::new(self.input_len, self.input_len)
    }

    fn enter(&mut self, range: Range) -> Result<(), QueryError> {
        self.depth += 1;
        if self.depth > Limits::DEPTH {
            return Err(QueryError::new(QueryErrorCode::TooDeep, range));
        }
        Ok(())
    }

    fn operand(&self, operator: &Token) -> Result<(), QueryError> {
        let next = self.peek();
        if Token::is_stop(next) || Token::is_operator(next) {
            return Err(QueryError::new(
                QueryErrorCode::DanglingOperator,
                operator.range,
            ));
        }
        Ok(())
    }

    fn or(&mut self, scope: Option<Scope>) -> Parsed {
        if let Some(first) = self.peek()
            && Token::is_operator(Some(first))
        {
            return Err(QueryError::new(
                QueryErrorCode::DanglingOperator,
                first.range,
            ));
        }
        let mut children = vec![self.and(scope)?];
        while self.peek().is_some_and(|t| t.kind == Kind::Or) {
            let operator = self.next().unwrap();
            self.operand(&operator)?;
            children.push(self.and(scope)?);
        }
        Ok(collect(children, NodeKind::Or))
    }

    fn and(&mut self, scope: Option<Scope>) -> Parsed {
        let mut children = vec![self.around(scope)?];
        loop {
            let token = self.peek();
            if Token::is_stop(token) || token.is_some_and(|t| t.kind == Kind::Or) {
                break;
            }
            let token = token.unwrap().clone();
            match token.kind {
                Kind::And => {
                    self.next();
                    self.operand(&token)?;
                    continue;
                }
                Kind::Around => {
                    return Err(QueryError::new(
                        QueryErrorCode::DanglingOperator,
                        token.range,
                    ));
                }
                _ => children.push(self.around(scope)?),
            }
        }
        Ok(collect(children, NodeKind::And))
    }

    fn around(&mut self, scope: Option<Scope>) -> Parsed {
        let mut left = self.unary(scope)?;
        while self.peek().is_some_and(|t| t.kind == Kind::Around) {
            let keyword = self.next().unwrap();
            let count = self.next();
            let distance = match &count {
                Some(Token {
                    kind: Kind::Word(raw),
                    ..
                }) if (1..=7).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_digit()) => {
                    raw.parse::<u32>().unwrap()
                }
                Some(c) => {
                    return Err(QueryError::new(
                        QueryErrorCode::AroundDistance,
                        Range::span(keyword.range, c.range),
                    ));
                }
                None => {
                    return Err(QueryError::new(
                        QueryErrorCode::AroundDistance,
                        keyword.range,
                    ));
                }
            };
            let count = count.unwrap();
            if distance > Limits::DISTANCE {
                return Err(QueryError::new(QueryErrorCode::AroundDistance, count.range));
            }
            if Token::is_stop(self.peek()) || Token::is_operator(self.peek()) {
                return Err(QueryError::new(
                    QueryErrorCode::DanglingOperator,
                    keyword.range,
                ));
            }
            let right = self.unary(scope)?;
            for node in [&left, &right] {
                if !node.is_term_or_phrase() {
                    return Err(QueryError::new(QueryErrorCode::AroundOperand, node.range));
                }
            }
            let range = Range::span(left.range, right.range);
            left = Node::new(
                NodeKind::Around {
                    left: Box::new(left),
                    right: Box::new(right),
                    distance,
                },
                range,
            );
        }
        Ok(left)
    }

    fn unary(&mut self, scope: Option<Scope>) -> Parsed {
        match self.peek() {
            Some(t) if t.kind == Kind::Minus => {
                let token = self.next().unwrap();
                let child = self.unary(scope)?;
                let range = Range::span(token.range, child.range);
                Ok(Node::new(NodeKind::Not(Box::new(child)), range))
            }
            _ => self.primary(scope),
        }
    }

    fn primary(&mut self, scope: Option<Scope>) -> Parsed {
        let Some(token) = self.next() else {
            return Err(QueryError::new(
                QueryErrorCode::DanglingOperator,
                self.end(),
            ));
        };
        match &token.kind {
            Kind::LParen => Ok(self.paren(&token, scope)?.0),
            Kind::LBrace => Ok(self.brace(&token, scope)?.0),
            Kind::RParen | Kind::RBrace => Err(QueryError::new(
                QueryErrorCode::UnbalancedParen,
                token.range,
            )),
            Kind::Or | Kind::And | Kind::Around | Kind::Minus => Err(QueryError::new(
                QueryErrorCode::DanglingOperator,
                token.range,
            )),
            Kind::Plus => self.literal(&token, scope),
            Kind::Quoted(value) => self.phrase(value, token.range, scope),
            Kind::Word(raw) => self.word(raw, token.range, scope),
        }
    }

    fn paren(&mut self, open: &Token, scope: Option<Scope>) -> Result<(Node, Token), QueryError> {
        self.enter(open.range)?;
        match self.peek() {
            Some(next) if next.kind == Kind::RParen => {
                return Err(QueryError::new(
                    QueryErrorCode::EmptyGroup,
                    Range::span(open.range, next.range),
                ));
            }
            None => return Err(QueryError::new(QueryErrorCode::UnbalancedParen, open.range)),
            _ => {}
        }
        let node = self.or(scope)?;
        let close = self.next();
        match close {
            Some(close) if close.kind == Kind::RParen => {
                self.depth -= 1;
                Ok((node, close))
            }
            Some(close) if close.kind == Kind::RBrace => Err(QueryError::new(
                QueryErrorCode::UnbalancedParen,
                close.range,
            )),
            _ => Err(QueryError::new(QueryErrorCode::UnbalancedParen, open.range)),
        }
    }

    fn brace(&mut self, open: &Token, scope: Option<Scope>) -> Result<(Node, Token), QueryError> {
        self.enter(open.range)?;
        let mut children = Vec::new();
        loop {
            let Some(token) = self.peek().cloned() else {
                return Err(QueryError::new(QueryErrorCode::UnbalancedParen, open.range));
            };
            match token.kind {
                Kind::RBrace => break,
                Kind::RParen => {
                    return Err(QueryError::new(
                        QueryErrorCode::UnbalancedParen,
                        token.range,
                    ));
                }
                Kind::Or => {
                    self.next();
                    if children.is_empty() {
                        return Err(QueryError::new(
                            QueryErrorCode::DanglingOperator,
                            token.range,
                        ));
                    }
                    self.operand(&token)?;
                }
                Kind::And => {
                    return Err(QueryError::new(
                        QueryErrorCode::DanglingOperator,
                        token.range,
                    ));
                }
                _ => children.push(self.around(scope)?),
            }
        }
        let close = self.next().unwrap();
        if children.is_empty() {
            return Err(QueryError::new(
                QueryErrorCode::EmptyGroup,
                Range::span(open.range, close.range),
            ));
        }
        self.depth -= 1;
        Ok((collect(children, NodeKind::Or), close))
    }

    fn literal(&mut self, plus: &Token, scope: Option<Scope>) -> Parsed {
        let token = self.next();
        let Some(token) = token.filter(|_| !matches!(scope, Some(Scope::Participant(_)))) else {
            return Err(QueryError::new(QueryErrorCode::LiteralOperand, plus.range));
        };
        let range = Range::span(plus.range, token.range);
        match &token.kind {
            Kind::Quoted(value) => self.phrase(value, range, scope),
            Kind::Word(raw) if filter_name(raw).is_none() && !raw.contains('*') => {
                let text = fold_text(raw);
                let lane = lane_of(&text);
                Ok(Node::new(NodeKind::Literal { text, lane }, range))
            }
            _ => Err(QueryError::new(QueryErrorCode::LiteralOperand, range)),
        }
    }

    fn phrase(&mut self, value: &str, range: Range, scope: Option<Scope>) -> Parsed {
        if let Some(Scope::Participant(role)) = scope {
            return participant_value(role, value, true, range);
        }
        let text = trim(&collapse_spaces(&fold_text(value))).to_owned();
        if text.is_empty() {
            return Err(QueryError::new(QueryErrorCode::EmptyPhrase, range));
        }
        Ok(Node::new(NodeKind::Phrase { text }, range))
    }

    fn word(&mut self, raw: &str, range: Range, scope: Option<Scope>) -> Parsed {
        if let Some(name) = filter_name(raw) {
            return self.filter(raw, name, range, scope);
        }
        if let Some(Scope::Participant(role)) = scope {
            return participant_value(role, raw, false, range);
        }
        text(raw, range)
    }

    fn filter(
        &mut self,
        raw: &str,
        name: &str,
        token_range: Range,
        scope: Option<Scope>,
    ) -> Parsed {
        let name_range = Range::new(token_range.start, token_range.start + name.len() + 1);
        if scope.is_some() {
            return Err(QueryError::new(QueryErrorCode::NestedScope, token_range));
        }
        let def = lookup_filter(name).ok_or_else(|| reject_unknown(name, name_range))?;
        let label = format!("{}:", ascii_lower(name));
        let mut value = raw[name.len() + 1..].to_owned();
        let mut quoted = false;
        let mut range = token_range;
        if value.is_empty() {
            let next = self.peek().cloned();
            let Some(next) = next.filter(|n| {
                !n.spaced && matches!(n.kind, Kind::Quoted(_) | Kind::LParen | Kind::LBrace)
            }) else {
                return Err(QueryError::named(
                    QueryErrorCode::MissingValue,
                    token_range,
                    label,
                ));
            };
            if !matches!(next.kind, Kind::Quoted(_)) {
                let inner = match def {
                    FilterDef::Field(_) => Scope::Field,
                    FilterDef::Participant(role) => Scope::Participant(role),
                    _ => {
                        return Err(QueryError::named(
                            QueryErrorCode::InvalidValue,
                            next.range,
                            label,
                        ));
                    }
                };
                self.next();
                let (node, close) = if next.kind == Kind::LParen {
                    self.paren(&next, Some(inner))?
                } else {
                    self.brace(&next, Some(inner))?
                };
                let whole = Range::span(token_range, close.range);
                return Ok(match def {
                    FilterDef::Field(field) => Node::new(
                        NodeKind::Field {
                            field,
                            child: Box::new(node),
                        },
                        whole,
                    ),
                    _ => node,
                });
            }
            self.next();
            if let Kind::Quoted(v) = next.kind {
                value = v;
            }
            quoted = true;
            range = Range::span(token_range, next.range);
        }
        match def {
            FilterDef::Field(field) => {
                let child = if quoted {
                    self.phrase(&value, range, None)?
                } else {
                    text(&value, range)?
                };
                Ok(Node::new(
                    NodeKind::Field {
                        field,
                        child: Box::new(child),
                    },
                    range,
                ))
            }
            FilterDef::Participant(role) => participant_value(role, &value, quoted, range),
            _ => scalar_value(name, def, &value, range, self.snapshot),
        }
    }
}

fn text(raw: &str, range: Range) -> Parsed {
    if let Some(star) = raw.find('*') {
        if star != raw.len() - 1 {
            return Err(QueryError::new(QueryErrorCode::InvalidWildcard, range));
        }
        let text = fold_text(&raw[..star]);
        if code_points(&text) < 2 {
            return Err(QueryError::new(QueryErrorCode::PrefixTooShort, range));
        }
        return Ok(Node::new(NodeKind::Prefix { text }, range));
    }
    let text = fold_text(raw);
    let lane = lane_of(&text);
    Ok(Node::new(NodeKind::Term { text, lane }, range))
}

fn collect(mut children: Vec<Node>, wrap: fn(Vec<Node>) -> NodeKind) -> Node {
    if children.len() == 1 {
        return children.pop().unwrap();
    }
    let range = Range::span(children[0].range, children[children.len() - 1].range);
    Node::new(wrap(children), range)
}
