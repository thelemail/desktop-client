use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Range {
    pub start: usize,
    pub end: usize,
}

impl Range {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub fn span(a: Range, b: Range) -> Self {
        Self {
            start: a.start,
            end: b.end,
        }
    }

    pub fn to_json(self) -> Value {
        json!({ "start": self.start, "end": self.end })
    }
}

macro_rules! named {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text),+
                }
            }

            pub fn parse(value: &str) -> Option<Self> {
                match value {
                    $($text => Some($name::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

named!(TextLane { Word => "word", Identifier => "identifier" });
named!(TextField { Subject => "subject", Body => "body", Attachment => "attachment" });
named!(ParticipantRole { From => "from", To => "to", Cc => "cc", Bcc => "bcc" });
named!(SystemScope {
    Inbox => "inbox",
    Sent => "sent",
    Archive => "archive",
    Snoozed => "snoozed",
    Drafts => "drafts",
    Scheduled => "scheduled",
    Spam => "spam",
    Trash => "trash",
    Anywhere => "anywhere",
});
named!(HasValue {
    Attachment => "attachment",
    Document => "document",
    Spreadsheet => "spreadsheet",
    Presentation => "presentation",
    Image => "image",
    UserLabels => "userlabels",
    NoUserLabels => "nouserlabels",
});
named!(StateValue { Read => "read", Unread => "unread", Starred => "starred" });
named!(WidenedScope { Spam => "spam", Trash => "trash" });
named!(Eligibility { Words => "words", Meaning => "meaning", Related => "related" });
named!(DateBound { After => "after", Before => "before" });
named!(SizeOp { Gt => "gt", Lt => "lt" });
named!(QueryErrorCode {
    TooLong => "too_long",
    TooManyNodes => "too_many_nodes",
    TooDeep => "too_deep",
    UnterminatedQuote => "unterminated_quote",
    UnbalancedParen => "unbalanced_paren",
    EmptyGroup => "empty_group",
    EmptyPhrase => "empty_phrase",
    DanglingOperator => "dangling_operator",
    UnsupportedFilter => "unsupported_filter",
    GmailOnly => "gmail_only",
    MissingValue => "missing_value",
    InvalidValue => "invalid_value",
    InvalidDate => "invalid_date",
    InvalidSize => "invalid_size",
    InvalidRelative => "invalid_relative",
    InvalidWildcard => "invalid_wildcard",
    PrefixTooShort => "prefix_too_short",
    AroundDistance => "around_distance",
    AroundOperand => "around_operand",
    LiteralOperand => "literal_operand",
    NestedScope => "nested_scope",
    Unavailable => "unavailable",
    UnknownFolder => "unknown_folder",
    UnknownLabel => "unknown_label",
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParticipantValue {
    Me,
    Address(String),
    Name { text: String, prefix: bool },
}

impl ParticipantValue {
    pub fn to_json(&self) -> Value {
        match self {
            ParticipantValue::Me => json!({ "kind": "me" }),
            ParticipantValue::Address(address) => json!({ "kind": "address", "address": address }),
            ParticipantValue::Name { text, prefix } => {
                json!({ "kind": "name", "text": text, "prefix": prefix })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub kind: NodeKind,
    pub range: Range,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    And(Vec<Node>),
    Or(Vec<Node>),
    Not(Box<Node>),
    Around {
        left: Box<Node>,
        right: Box<Node>,
        distance: u32,
    },
    Term {
        text: String,
        lane: TextLane,
    },
    Phrase {
        text: String,
    },
    Literal {
        text: String,
        lane: TextLane,
    },
    Prefix {
        text: String,
    },
    Field {
        field: TextField,
        child: Box<Node>,
    },
    Participant {
        role: ParticipantRole,
        value: ParticipantValue,
    },
    Filename {
        text: String,
    },
    Filetype {
        text: String,
    },
    Has {
        value: HasValue,
    },
    Scope {
        scope: SystemScope,
    },
    Folder {
        path: String,
    },
    Label {
        name: String,
    },
    State {
        state: StateValue,
    },
    Date {
        bound: DateBound,
        at: i64,
    },
    Size {
        op: SizeOp,
        bytes: u64,
    },
    DeliveredTo {
        address: String,
    },
    List {
        value: String,
    },
    MsgId {
        id: String,
    },
}

impl Node {
    pub fn new(kind: NodeKind, range: Range) -> Self {
        Self { kind, range }
    }

    pub fn children(&self) -> Vec<&Node> {
        match &self.kind {
            NodeKind::And(children) | NodeKind::Or(children) => children.iter().collect(),
            NodeKind::Not(child) | NodeKind::Field { child, .. } => vec![child],
            NodeKind::Around { left, right, .. } => vec![left, right],
            _ => Vec::new(),
        }
    }

    pub fn is_term_or_phrase(&self) -> bool {
        matches!(self.kind, NodeKind::Term { .. } | NodeKind::Phrase { .. })
    }

    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Term { text, .. }
            | NodeKind::Phrase { text }
            | NodeKind::Literal { text, .. }
            | NodeKind::Prefix { text } => Some(text),
            _ => None,
        }
    }

    pub fn conjuncts(&self) -> Vec<&Node> {
        match &self.kind {
            NodeKind::And(children) => children.iter().flat_map(Node::conjuncts).collect(),
            _ => vec![self],
        }
    }

    pub fn to_json(&self) -> Value {
        let range = self.range.to_json();
        match &self.kind {
            NodeKind::And(children) => {
                json!({ "kind": "and", "children": children.iter().map(Node::to_json).collect::<Vec<_>>(), "range": range })
            }
            NodeKind::Or(children) => {
                json!({ "kind": "or", "children": children.iter().map(Node::to_json).collect::<Vec<_>>(), "range": range })
            }
            NodeKind::Not(child) => {
                json!({ "kind": "not", "child": child.to_json(), "range": range })
            }
            NodeKind::Around {
                left,
                right,
                distance,
            } => json!({
                "kind": "around", "left": left.to_json(), "right": right.to_json(), "distance": distance, "range": range
            }),
            NodeKind::Term { text, lane } => {
                json!({ "kind": "term", "text": text, "lane": lane.as_str(), "range": range })
            }
            NodeKind::Phrase { text } => json!({ "kind": "phrase", "text": text, "range": range }),
            NodeKind::Literal { text, lane } => {
                json!({ "kind": "literal", "text": text, "lane": lane.as_str(), "range": range })
            }
            NodeKind::Prefix { text } => json!({ "kind": "prefix", "text": text, "range": range }),
            NodeKind::Field { field, child } => {
                json!({ "kind": "field", "field": field.as_str(), "child": child.to_json(), "range": range })
            }
            NodeKind::Participant { role, value } => {
                json!({ "kind": "participant", "role": role.as_str(), "value": value.to_json(), "range": range })
            }
            NodeKind::Filename { text } => {
                json!({ "kind": "filename", "text": text, "range": range })
            }
            NodeKind::Filetype { text } => {
                json!({ "kind": "filetype", "text": text, "range": range })
            }
            NodeKind::Has { value } => {
                json!({ "kind": "has", "value": value.as_str(), "range": range })
            }
            NodeKind::Scope { scope } => {
                json!({ "kind": "scope", "scope": scope.as_str(), "range": range })
            }
            NodeKind::Folder { path } => json!({ "kind": "folder", "path": path, "range": range }),
            NodeKind::Label { name } => json!({ "kind": "label", "name": name, "range": range }),
            NodeKind::State { state } => {
                json!({ "kind": "state", "state": state.as_str(), "range": range })
            }
            NodeKind::Date { bound, at } => {
                json!({ "kind": "date", "bound": bound.as_str(), "at": at, "range": range })
            }
            NodeKind::Size { op, bytes } => {
                json!({ "kind": "size", "op": op.as_str(), "bytes": bytes, "range": range })
            }
            NodeKind::DeliveredTo { address } => {
                json!({ "kind": "deliveredto", "address": address, "range": range })
            }
            NodeKind::List { value } => json!({ "kind": "list", "value": value, "range": range }),
            NodeKind::MsgId { id } => json!({ "kind": "msgid", "id": id, "range": range }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryError {
    pub code: QueryErrorCode,
    pub range: Range,
    pub name: Option<String>,
    pub hint: Option<String>,
}

impl QueryError {
    pub fn new(code: QueryErrorCode, range: Range) -> Self {
        Self {
            code,
            range,
            name: None,
            hint: None,
        }
    }

    pub fn named(code: QueryErrorCode, range: Range, name: impl Into<String>) -> Self {
        Self {
            code,
            range,
            name: Some(name.into()),
            hint: None,
        }
    }

    pub fn hinted(mut self, hint: Option<&str>) -> Self {
        self.hint = hint.map(str::to_owned);
        self
    }

    pub fn to_json(&self) -> Value {
        let mut out = json!({ "code": self.code.as_str(), "range": self.range.to_json() });
        if let Some(name) = &self.name {
            out["name"] = json!(name);
        }
        if let Some(hint) = &self.hint {
            out["hint"] = json!(hint);
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuerySnapshot {
    pub now: i64,
    pub time_zone: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedQuery {
    pub root: Option<Node>,
    pub universe: Vec<WidenedScope>,
    pub eligibility: Eligibility,
    pub snapshot: QuerySnapshot,
}

impl ParsedQuery {
    pub fn to_json(&self) -> Value {
        json!({
            "root": self.root.as_ref().map(Node::to_json),
            "universe": self.universe.iter().map(|u| u.as_str()).collect::<Vec<_>>(),
            "eligibility": self.eligibility.as_str(),
            "snapshot": { "now": self.snapshot.now, "timeZone": self.snapshot.time_zone },
        })
    }
}

pub type ParseResult = Result<ParsedQuery, QueryError>;

pub struct Limits;

impl Limits {
    pub const BYTES: usize = 4096;
    pub const NODES: usize = 128;
    pub const DEPTH: usize = 16;
    pub const DISTANCE: u32 = 1000;
}
