pub mod ast;
mod dates;
mod filters;
mod lexer;
mod parser;

pub use ast::*;
pub use filters::FILTERS;

use crate::text::utf16_len;

pub fn parse_query(input: &str, snapshot: &QuerySnapshot) -> ParseResult {
    let frozen = QuerySnapshot {
        now: snapshot.now,
        time_zone: dates::valid_time_zone(&snapshot.time_zone),
    };
    let tokens = lexer::tokenize(input)?;
    let root = parser::Parser::new(tokens, utf16_len(input), &frozen).parse()?;
    if let Some(root) = &root {
        check_limits(root)?;
    }
    Ok(ParsedQuery {
        universe: universe_of(root.as_ref()),
        eligibility: eligibility_of(root.as_ref()),
        root,
        snapshot: frozen,
    })
}

fn check_limits(root: &Node) -> Result<(), QueryError> {
    fn visit(node: &Node, depth: usize, count: &mut usize) -> Result<(), QueryError> {
        *count += 1;
        if *count > Limits::NODES {
            return Err(QueryError::new(QueryErrorCode::TooManyNodes, node.range));
        }
        if depth > Limits::DEPTH {
            return Err(QueryError::new(QueryErrorCode::TooDeep, node.range));
        }
        for child in node.children() {
            visit(child, depth + 1, count)?;
        }
        Ok(())
    }
    visit(root, 1, &mut 0)
}

pub fn universe_of(root: Option<&Node>) -> Vec<WidenedScope> {
    fn visit(node: &Node, positive: bool, spam: &mut bool, trash: &mut bool) {
        if let NodeKind::Scope { scope } = node.kind
            && positive
        {
            *spam |= matches!(scope, SystemScope::Spam | SystemScope::Anywhere);
            *trash |= matches!(scope, SystemScope::Trash | SystemScope::Anywhere);
        }
        let polarity = if matches!(node.kind, NodeKind::Not(_)) {
            !positive
        } else {
            positive
        };
        for child in node.children() {
            visit(child, polarity, spam, trash);
        }
    }
    let (mut spam, mut trash) = (false, false);
    if let Some(root) = root {
        visit(root, true, &mut spam, &mut trash);
    }
    let mut out = Vec::new();
    if spam {
        out.push(WidenedScope::Spam);
    }
    if trash {
        out.push(WidenedScope::Trash);
    }
    out
}

fn is_atom(node: &Node) -> bool {
    node.children().is_empty() && !matches!(node.kind, NodeKind::Prefix { .. })
}

fn scoped_text_allowed(node: &Node) -> bool {
    match &node.kind {
        NodeKind::Phrase { .. } | NodeKind::Literal { .. } => true,
        NodeKind::And(children) => children.iter().all(scoped_text_allowed),
        _ => false,
    }
}

pub fn eligibility_of(root: Option<&Node>) -> Eligibility {
    let Some(root) = root else {
        return Eligibility::Words;
    };
    let mut ordinary = 0;
    for part in root.conjuncts() {
        match &part.kind {
            NodeKind::Term { lane, .. } => {
                if *lane != TextLane::Word {
                    return Eligibility::Words;
                }
                ordinary += 1;
            }
            NodeKind::Not(child) if !is_atom(child) => return Eligibility::Words,
            NodeKind::Field { child, .. } if !scoped_text_allowed(child) => {
                return Eligibility::Words;
            }
            NodeKind::Participant {
                value: ParticipantValue::Name { prefix: true, .. },
                ..
            } => {
                return Eligibility::Words;
            }
            NodeKind::Or(_) | NodeKind::Around { .. } | NodeKind::Prefix { .. } => {
                return Eligibility::Words;
            }
            _ => {}
        }
    }
    match ordinary {
        0 => Eligibility::Words,
        1 => Eligibility::Meaning,
        _ => Eligibility::Related,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MeaningSplit {
    pub text: String,
    pub rest: Option<Node>,
    pub lexical: Node,
}

pub fn meaning_split(root: Option<&Node>) -> Option<MeaningSplit> {
    let root = root?;
    if eligibility_of(Some(root)) == Eligibility::Words {
        return None;
    }
    let mut words: Vec<Node> = Vec::new();
    let mut rest = Vec::new();
    for part in root.conjuncts() {
        match &part.kind {
            NodeKind::Term {
                lane: TextLane::Word,
                ..
            } => words.push(part.clone()),
            _ => rest.push(part.clone()),
        }
    }
    let text = words
        .iter()
        .filter_map(|w| match &w.kind {
            NodeKind::Term { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    let any = if words.len() == 1 {
        words.pop().expect("one word")
    } else {
        Node::new(NodeKind::Or(words), root.range)
    };
    let lexical = if rest.is_empty() {
        any
    } else {
        let mut all = rest.clone();
        all.push(any);
        Node::new(NodeKind::And(all), root.range)
    };
    let rest = match rest.len() {
        0 => None,
        1 => rest.pop(),
        _ => Some(Node::new(NodeKind::And(rest), root.range)),
    };
    Some(MeaningSplit {
        text,
        rest,
        lexical,
    })
}
