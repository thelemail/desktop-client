use rusqlite::types::Value;

use crate::analysis::has_unsegmented;
use crate::excerpt::{Highlight, HighlightKind};
use crate::query::{
    DateBound, HasValue, Node, NodeKind, ParsedQuery, ParticipantRole, ParticipantValue,
    QueryError, QueryErrorCode, Range, SizeOp, StateValue, SystemScope, TextField, TextLane,
    WidenedScope,
};
use crate::text::{code_points, fold_text, has_tokens, is_space, trim};
use crate::types::{COLLECTION_LABEL, coverage, dimension, field, flag, kind, role};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sort {
    Relevance,
    Newest,
    Oldest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Grouping {
    Thread,
    Message,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folder {
    pub id: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Label {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryContext {
    pub identities: Vec<String>,
    pub folders: Vec<Folder>,
    pub labels: Vec<Label>,
    pub attachment_text: bool,
    pub exact_folders: bool,
}

pub fn weight(f: i64) -> f64 {
    match f {
        field::SUBJECT => 4.0,
        field::PARTICIPANT => 3.0,
        field::BODY => 1.0,
        field::QUOTED => 0.35,
        field::ATTACHMENT_NAME => 3.0,
        field::ATTACHMENT_TEXT => 1.0,
        field::IDENTIFIER => 3.0,
        field::SIGNATURE => 0.35,
        _ => 0.0,
    }
}

pub fn dimension_of(f: i64) -> i64 {
    match f {
        field::BODY | field::QUOTED | field::SIGNATURE => dimension::BODY,
        field::ATTACHMENT_NAME => dimension::ATTACHMENT_METADATA,
        field::ATTACHMENT_TEXT => dimension::ATTACHMENT_TEXT,
        _ => dimension::METADATA,
    }
}

fn role_of(r: ParticipantRole) -> i64 {
    match r {
        ParticipantRole::From => role::FROM,
        ParticipantRole::To => role::TO,
        ParticipantRole::Cc => role::CC,
        ParticipantRole::Bcc => role::BCC,
    }
}

fn scoped_fields(f: TextField) -> Vec<i64> {
    match f {
        TextField::Subject => vec![field::SUBJECT],
        TextField::Body => vec![field::BODY, field::QUOTED, field::SIGNATURE],
        TextField::Attachment => vec![field::ATTACHMENT_TEXT],
    }
}

pub const DOCUMENT: &[&str] = &[
    "application/pdf",
    "application/msword",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.oasis.opendocument.text",
    "application/rtf",
    "text/rtf",
    "text/plain",
    "application/vnd.apple.pages",
];
pub const SPREADSHEET: &[&str] = &[
    "application/vnd.ms-excel",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.oasis.opendocument.spreadsheet",
    "text/csv",
    "application/vnd.apple.numbers",
];
pub const PRESENTATION: &[&str] = &[
    "application/vnd.ms-powerpoint",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.oasis.opendocument.presentation",
    "application/vnd.apple.keynote",
];

pub const EXTENSION_MIMES: &[(&str, &[&str])] = &[
    ("pdf", &["application/pdf"]),
    ("doc", &["application/msword"]),
    (
        "docx",
        &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"],
    ),
    ("odt", &["application/vnd.oasis.opendocument.text"]),
    ("rtf", &["application/rtf", "text/rtf"]),
    ("txt", &["text/plain"]),
    ("xls", &["application/vnd.ms-excel"]),
    (
        "xlsx",
        &["application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"],
    ),
    ("ods", &["application/vnd.oasis.opendocument.spreadsheet"]),
    ("csv", &["text/csv"]),
    ("ppt", &["application/vnd.ms-powerpoint"]),
    (
        "pptx",
        &["application/vnd.openxmlformats-officedocument.presentationml.presentation"],
    ),
    ("odp", &["application/vnd.oasis.opendocument.presentation"]),
    ("jpg", &["image/jpeg"]),
    ("jpeg", &["image/jpeg"]),
    ("png", &["image/png"]),
    ("gif", &["image/gif"]),
    ("webp", &["image/webp"]),
    ("heic", &["image/heic"]),
    ("svg", &["image/svg+xml"]),
    ("zip", &["application/zip"]),
    ("ics", &["text/calendar"]),
    ("eml", &["message/rfc822"]),
];

const IMAGE_MIME: &str = "image/%";

fn family(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "document" => Some(DOCUMENT),
        "spreadsheet" => Some(SPREADSHEET),
        "presentation" => Some(PRESENTATION),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fragment {
    pub sql: String,
    pub params: Vec<Value>,
}

impl Fragment {
    pub fn new(sql: impl Into<String>, params: Vec<Value>) -> Self {
        Self {
            sql: sql.into(),
            params,
        }
    }

    pub fn always() -> Self {
        Self::new("1", Vec::new())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Near {
    pub left: String,
    pub right: String,
    pub distance: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FtsTable {
    Parts,
    Literals,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Fts {
        table: FtsTable,
        query: String,
        fields: Vec<i64>,
        role: Option<i64>,
        verify: Option<String>,
        near: Option<Near>,
    },
    MsgId {
        query: String,
        needle: String,
    },
    Scan {
        needle: String,
        fields: Vec<i64>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Leaf {
    pub steps: Vec<Step>,
    pub exact: bool,
    pub positive: bool,
    pub dims: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Leaf(usize),
    Meta {
        sql: String,
        params: Vec<Value>,
        known: Option<Fragment>,
    },
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Const(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestible {
    pub text: String,
    pub range: Range,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolutionKind {
    Folder,
    Label,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    pub kind: ResolutionKind,
    pub name: String,
    pub range: Range,
    pub ids: Vec<String>,
    pub descendants: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub leaves: Vec<Leaf>,
    pub expr: Expr,
    pub filters: Vec<Expr>,
    pub universe: Vec<WidenedScope>,
    pub suggestible: Vec<Suggestible>,
    pub highlights: Vec<Highlight>,
    pub resolved: Vec<Resolution>,
}

pub fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

fn unique<T: PartialEq>(values: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut out = Vec::new();
    for v in values {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

fn text(values: &[&str]) -> Vec<Value> {
    values
        .iter()
        .map(|v| Value::Text((*v).to_owned()))
        .collect()
}

pub fn bare_fields(ctx: &QueryContext) -> Vec<i64> {
    let mut fields = vec![
        field::SUBJECT,
        field::PARTICIPANT,
        field::BODY,
        field::QUOTED,
        field::SIGNATURE,
        field::ATTACHMENT_NAME,
    ];
    if ctx.attachment_text {
        fields.push(field::ATTACHMENT_TEXT);
    }
    fields
}

fn meta(sql: impl Into<String>, params: Vec<Value>) -> Expr {
    Expr::Meta {
        sql: sql.into(),
        params,
        known: None,
    }
}

const NONE: Expr = Expr::Const(false);
const ALL: Expr = Expr::Const(true);

fn flag_meta(bit: i64, set: bool) -> Expr {
    Expr::Meta {
        sql: format!(
            "(s.kind = ? AND s.known_flags & ? != 0 AND s.flags & ? {} 0)",
            if set { "!=" } else { "=" }
        ),
        params: vec![
            Value::Integer(kind::MESSAGE),
            Value::Integer(bit),
            Value::Integer(bit),
        ],
        known: Some(Fragment::new(
            "(s.kind != ? OR s.known_flags & ? != 0)",
            vec![Value::Integer(kind::MESSAGE), Value::Integer(bit)],
        )),
    }
}

fn attachment_meta(clause: &str, params: Vec<Value>) -> Expr {
    meta(
        format!("EXISTS (SELECT 1 FROM search_attachments WHERE source = s.id AND ({clause}))"),
        params,
    )
}

fn scope_meta(scope: SystemScope) -> Expr {
    match scope {
        SystemScope::Inbox => flag_meta(flag::INBOX, true),
        SystemScope::Sent => flag_meta(flag::SENT, true),
        SystemScope::Archive => flag_meta(flag::ARCHIVE, true),
        SystemScope::Snoozed => flag_meta(flag::SNOOZED, true),
        SystemScope::Spam => flag_meta(flag::SPAM, true),
        SystemScope::Trash => flag_meta(flag::TRASH, true),
        SystemScope::Drafts => meta("s.kind = ?", vec![Value::Integer(kind::DRAFT)]),
        SystemScope::Scheduled => meta("s.kind = ?", vec![Value::Integer(kind::SCHEDULED)]),
        SystemScope::Anywhere => ALL,
    }
}

fn state_meta(state: StateValue) -> Expr {
    match state {
        StateValue::Read => flag_meta(flag::READ, true),
        StateValue::Unread => flag_meta(flag::READ, false),
        StateValue::Starred => flag_meta(flag::STARRED, true),
    }
}

fn has_meta(value: HasValue) -> Expr {
    match value {
        HasValue::Attachment => attachment_meta("inline = 0", Vec::new()),
        HasValue::Image => attachment_meta("lower(mime) LIKE ?", text(&[IMAGE_MIME])),
        HasValue::Document | HasValue::Spreadsheet | HasValue::Presentation => {
            let mimes = family(value.as_str()).unwrap();
            let exts: Vec<&str> = EXTENSION_MIMES
                .iter()
                .filter(|(_, list)| list.iter().any(|m| mimes.contains(m)))
                .map(|(ext, _)| *ext)
                .collect();
            let mut params = text(mimes);
            params.extend(text(&exts));
            attachment_meta(
                &format!(
                    "lower(mime) IN ({}) OR tl_ext(filename) IN ({})",
                    placeholders(mimes.len()),
                    placeholders(exts.len())
                ),
                params,
            )
        }
        HasValue::UserLabels => meta(
            "EXISTS (SELECT 1 FROM search_collections WHERE source = s.id AND type = ?)",
            vec![Value::Integer(COLLECTION_LABEL)],
        ),
        HasValue::NoUserLabels => meta(
            "NOT EXISTS (SELECT 1 FROM search_collections WHERE source = s.id AND type = ?)",
            vec![Value::Integer(COLLECTION_LABEL)],
        ),
    }
}

fn filetype_meta(value: &str) -> Expr {
    let mut clauses = vec!["tl_ext(filename) = ?".to_owned()];
    let mut params = text(&[value]);
    let by_extension = EXTENSION_MIMES
        .iter()
        .find(|(ext, _)| *ext == value)
        .map(|(_, m)| *m)
        .unwrap_or(&[]);
    let mimes = unique(
        by_extension
            .iter()
            .chain(family(value).unwrap_or(&[]).iter())
            .copied(),
    );
    if !mimes.is_empty() {
        clauses.push(format!("lower(mime) IN ({})", placeholders(mimes.len())));
        params.extend(text(&mimes));
    }
    if value == "image" {
        clauses.push("lower(mime) LIKE ?".to_owned());
        params.extend(text(&[IMAGE_MIME]));
    }
    attachment_meta(&clauses.join(" OR "), params)
}

fn participant_meta(r: i64, addresses: &[String]) -> Expr {
    if addresses.is_empty() {
        return NONE;
    }
    let mut params = vec![Value::Integer(r)];
    params.extend(addresses.iter().map(|a| Value::Text(a.clone())));
    meta(
        format!(
            "EXISTS (SELECT 1 FROM search_participants WHERE source = s.id AND role = ? AND address IN ({}))",
            placeholders(addresses.len())
        ),
        params,
    )
}

fn collection_meta(ids: &[String]) -> Expr {
    meta(
        format!(
            "EXISTS (SELECT 1 FROM search_collections WHERE source = s.id AND collection_id IN ({}))",
            placeholders(ids.len())
        ),
        ids.iter().map(|i| Value::Text(i.clone())).collect(),
    )
}

fn dims_of(fields: &[i64]) -> Vec<i64> {
    let mut dims = unique(fields.iter().map(|f| dimension_of(*f)));
    dims.sort_unstable();
    dims
}

struct Compiler<'a> {
    ctx: &'a QueryContext,
    bare: Vec<i64>,
    leaves: Vec<Leaf>,
    suggestible: Vec<Suggestible>,
    highlights: Vec<Highlight>,
    resolved: Vec<Resolution>,
}

fn fts(query: String, fields: Vec<i64>) -> Step {
    Step::Fts {
        table: FtsTable::Parts,
        query,
        fields,
        role: None,
        verify: None,
        near: None,
    }
}

impl Compiler<'_> {
    fn highlight(&mut self, kind: HighlightKind, text: &str, fields: &[i64], positive: bool) {
        if positive
            && !self
                .highlights
                .iter()
                .any(|h| h.kind == kind && h.text == text)
        {
            self.highlights.push(Highlight {
                kind,
                text: text.to_owned(),
                fields: fields.to_vec(),
            });
        }
    }

    fn leaf(&mut self, steps: Vec<Step>, fields: &[i64], exact: bool, positive: bool) -> Expr {
        self.leaves.push(Leaf {
            steps,
            exact,
            positive,
            dims: dims_of(fields),
        });
        Expr::Leaf(self.leaves.len() - 1)
    }

    fn unsegmented(&mut self, text: &str, fields: Vec<i64>, positive: bool) -> Expr {
        self.highlight(HighlightKind::Literal, text, &fields, positive);
        let step = if code_points(text) >= 3 {
            Step::Fts {
                table: FtsTable::Literals,
                query: quote(text),
                fields: fields.clone(),
                role: None,
                verify: None,
                near: None,
            }
        } else {
            Step::Scan {
                needle: text.to_owned(),
                fields: fields.clone(),
            }
        };
        self.leaf(vec![step], &fields, false, positive)
    }

    fn text(
        &mut self,
        text: &str,
        lane: TextLane,
        fields: Option<&[i64]>,
        positive: bool,
        range: Range,
        literal: bool,
    ) -> Expr {
        let scope = fields.map_or_else(|| self.bare.clone(), <[i64]>::to_vec);
        if !has_tokens(text) {
            return NONE;
        }
        if has_unsegmented(text) {
            return self.unsegmented(text, scope, positive);
        }
        if lane == TextLane::Identifier {
            self.highlight(HighlightKind::Literal, text, &scope, positive);
            let mut steps = vec![Step::Fts {
                table: FtsTable::Parts,
                query: quote(text),
                fields: scope.clone(),
                role: None,
                verify: Some(text.to_owned()),
                near: None,
            }];
            if fields.is_none() && code_points(text) >= 3 {
                steps.push(Step::MsgId {
                    query: quote(text),
                    needle: text.to_owned(),
                });
            }
            let mut dims_fields = scope.clone();
            if fields.is_none() {
                dims_fields.push(field::IDENTIFIER);
            }
            return self.leaf(steps, &dims_fields, true, positive);
        }
        if positive && !literal {
            self.suggestible.push(Suggestible {
                text: text.to_owned(),
                range,
            });
        }
        self.highlight(HighlightKind::Words, text, &scope, positive);
        self.leaf(
            vec![fts(quote(text), scope.clone())],
            &scope,
            false,
            positive,
        )
    }

    fn participant(
        &mut self,
        r: ParticipantRole,
        value: &ParticipantValue,
        positive: bool,
    ) -> Expr {
        let code = role_of(r);
        match value {
            ParticipantValue::Me => {
                let addresses = unique(self.ctx.identities.iter().map(|a| fold_text(trim(a))));
                participant_meta(code, &addresses)
            }
            ParticipantValue::Address(address) => {
                participant_meta(code, std::slice::from_ref(address))
            }
            ParticipantValue::Name { text, prefix } => {
                if !has_tokens(text) {
                    return NONE;
                }
                let kind = if *prefix {
                    HighlightKind::Prefix
                } else {
                    HighlightKind::Words
                };
                self.highlight(kind, text, &[field::PARTICIPANT], positive);
                let query = if *prefix {
                    format!("{} *", quote(text))
                } else {
                    quote(text)
                };
                let step = Step::Fts {
                    table: FtsTable::Parts,
                    query,
                    fields: vec![field::PARTICIPANT],
                    role: Some(code),
                    verify: None,
                    near: None,
                };
                self.leaf(vec![step], &[field::PARTICIPANT], false, positive)
            }
        }
    }

    fn folder(&mut self, path: &str, range: Range) -> Result<Expr, QueryError> {
        let target = fold_text(path);
        let below_prefix = format!("{target}/");
        let exact: Vec<&crate::compile::Folder> = self
            .ctx
            .folders
            .iter()
            .filter(|f| fold_text(&f.path) == target)
            .collect();
        let below: Vec<&crate::compile::Folder> = self
            .ctx
            .folders
            .iter()
            .filter(|f| fold_text(&f.path).starts_with(&below_prefix))
            .collect();
        if exact.is_empty() && below.is_empty() {
            return Err(QueryError::named(
                QueryErrorCode::UnknownFolder,
                range,
                path,
            ));
        }
        let chosen: Vec<&&crate::compile::Folder> = if self.ctx.exact_folders {
            exact.iter().collect()
        } else {
            exact.iter().chain(below.iter()).collect()
        };
        let ids = unique(chosen.iter().map(|f| f.id.clone()));
        self.resolved.push(Resolution {
            kind: ResolutionKind::Folder,
            name: path.to_owned(),
            range,
            ids: ids.clone(),
            descendants: below.len(),
        });
        Ok(if ids.is_empty() {
            NONE
        } else {
            collection_meta(&ids)
        })
    }

    fn label(&mut self, name: &str, range: Range) -> Result<Expr, QueryError> {
        let target = fold_text(name);
        let ids = unique(
            self.ctx
                .labels
                .iter()
                .filter(|l| fold_text(&l.name) == target)
                .map(|l| l.id.clone()),
        );
        if ids.is_empty() {
            return Err(QueryError::named(QueryErrorCode::UnknownLabel, range, name));
        }
        self.resolved.push(Resolution {
            kind: ResolutionKind::Label,
            name: name.to_owned(),
            range,
            ids: ids.clone(),
            descendants: 0,
        });
        Ok(collection_meta(&ids))
    }

    fn compile(
        &mut self,
        node: &Node,
        fields: Option<&[i64]>,
        positive: bool,
    ) -> Result<Expr, QueryError> {
        Ok(match &node.kind {
            NodeKind::And(children) | NodeKind::Or(children) => {
                let is_and = matches!(node.kind, NodeKind::And(_));
                let mut out = Vec::new();
                for child in children {
                    match (self.compile(child, fields, positive)?, is_and) {
                        (Expr::And(inner), true) | (Expr::Or(inner), false) => out.extend(inner),
                        (e, _) => out.push(e),
                    }
                }
                if is_and {
                    Expr::And(out)
                } else {
                    Expr::Or(out)
                }
            }
            NodeKind::Not(child) => Expr::Not(Box::new(self.compile(child, fields, !positive)?)),
            NodeKind::Field { field: f, child } => {
                let scoped = scoped_fields(*f);
                self.compile(child, Some(&scoped), positive)?
            }
            NodeKind::Term { text, lane } => {
                self.text(text, *lane, fields, positive, node.range, false)
            }
            NodeKind::Literal { text, lane } => {
                self.text(text, *lane, fields, positive, node.range, true)
            }
            NodeKind::Phrase { text } => {
                let scope = fields.map_or_else(|| self.bare.clone(), <[i64]>::to_vec);
                if !has_tokens(text) {
                    return Ok(NONE);
                }
                self.highlight(HighlightKind::Words, text, &scope, positive);
                if has_unsegmented(text) && !text.chars().any(is_space) {
                    return Ok(self.unsegmented(text, scope, positive));
                }
                self.leaf(
                    vec![fts(quote(text), scope.clone())],
                    &scope,
                    false,
                    positive,
                )
            }
            NodeKind::Prefix { text } => {
                let scope = fields.map_or_else(|| self.bare.clone(), <[i64]>::to_vec);
                if !has_tokens(text) {
                    return Ok(NONE);
                }
                self.highlight(HighlightKind::Prefix, text, &scope, positive);
                if has_unsegmented(text) {
                    return Ok(self.unsegmented(text, scope, positive));
                }
                self.leaf(
                    vec![fts(format!("{} *", quote(text)), scope.clone())],
                    &scope,
                    false,
                    positive,
                )
            }
            NodeKind::Around {
                left,
                right,
                distance,
            } => {
                let scope = fields.map_or_else(|| self.bare.clone(), <[i64]>::to_vec);
                let (Some(l), Some(r)) = (left.text(), right.text()) else {
                    return Ok(NONE);
                };
                if !has_tokens(l) || !has_tokens(r) {
                    return Ok(NONE);
                }
                let query = format!("NEAR({} {}, {distance})", quote(l), quote(r));
                let near = Near {
                    left: l.to_owned(),
                    right: r.to_owned(),
                    distance: *distance as usize,
                };
                self.highlight(HighlightKind::Words, l, &scope, positive);
                self.highlight(HighlightKind::Words, r, &scope, positive);
                let step = Step::Fts {
                    table: FtsTable::Parts,
                    query,
                    fields: scope.clone(),
                    role: None,
                    verify: None,
                    near: Some(near),
                };
                self.leaf(vec![step], &scope, false, positive)
            }
            NodeKind::Participant { role: r, value } => self.participant(*r, value, positive),
            NodeKind::Filename { text } => {
                self.highlight(
                    HighlightKind::Literal,
                    text,
                    &[field::ATTACHMENT_NAME],
                    positive,
                );
                attachment_meta(
                    "instr(tl_fold(filename), ?) > 0",
                    vec![Value::Text(text.clone())],
                )
            }
            NodeKind::Filetype { text } => filetype_meta(text),
            NodeKind::Has { value } => has_meta(*value),
            NodeKind::Scope { scope } => scope_meta(*scope),
            NodeKind::Folder { path } => self.folder(path, node.range)?,
            NodeKind::Label { name } => self.label(name, node.range)?,
            NodeKind::State { state } => state_meta(*state),
            NodeKind::Date { bound, at } => match bound {
                DateBound::After => meta("s.date >= ?", vec![Value::Integer(*at)]),
                DateBound::Before => meta("s.date < ?", vec![Value::Integer(*at)]),
            },
            NodeKind::Size { op, bytes } => Expr::Meta {
                sql: format!(
                    "(s.size_version > 0 AND s.size {} ?)",
                    if *op == SizeOp::Gt { ">" } else { "<" }
                ),
                params: vec![Value::Integer(*bytes as i64)],
                known: Some(Fragment::new("s.size_version > 0", Vec::new())),
            },
            NodeKind::DeliveredTo { address } => {
                participant_meta(role::DELIVERED_TO, std::slice::from_ref(address))
            }
            NodeKind::List { value } => meta("s.list_id IS ?", vec![Value::Text(value.clone())]),
            NodeKind::MsgId { id } => meta(
                "(s.message_id IS ? OR s.message_id IS ?)",
                vec![Value::Text(id.clone()), Value::Text(format!("<{id}>"))],
            ),
        })
    }
}

pub fn contains_leaf(expr: &Expr) -> bool {
    match expr {
        Expr::Leaf(_) => true,
        Expr::And(children) | Expr::Or(children) => children.iter().any(contains_leaf),
        Expr::Not(child) => contains_leaf(child),
        _ => false,
    }
}

pub fn compile(query: &ParsedQuery, ctx: &QueryContext) -> Result<Plan, QueryError> {
    compile_root(query.root.as_ref(), &query.universe, ctx)
}

pub fn compile_root(
    root: Option<&Node>,
    universe: &[WidenedScope],
    ctx: &QueryContext,
) -> Result<Plan, QueryError> {
    let mut compiler = Compiler {
        ctx,
        bare: bare_fields(ctx),
        leaves: Vec::new(),
        suggestible: Vec::new(),
        highlights: Vec::new(),
        resolved: Vec::new(),
    };
    let expr = match root {
        Some(root) => compiler.compile(root, None, true)?,
        None => ALL,
    };
    let filters = match &expr {
        Expr::And(children) => children
            .iter()
            .filter(|c| !contains_leaf(c))
            .cloned()
            .collect(),
        other if !contains_leaf(other) => vec![other.clone()],
        _ => Vec::new(),
    };
    Ok(Plan {
        leaves: compiler.leaves,
        expr,
        filters,
        universe: universe.to_vec(),
        suggestible: compiler.suggestible,
        highlights: compiler.highlights,
        resolved: compiler.resolved,
    })
}

fn coverage_known(dims: &[i64]) -> Fragment {
    let mut params: Vec<Value> = dims.iter().map(|d| Value::Integer(*d)).collect();
    params.push(Value::Integer(coverage::COMPLETE));
    Fragment::new(
        format!(
            "NOT EXISTS (SELECT 1 FROM search_coverage c WHERE c.source = s.id AND c.dimension IN ({}) AND c.state != ?)",
            placeholders(dims.len())
        ),
        params,
    )
}

pub fn render(expr: &Expr, plan: &Plan, table: &dyn Fn(usize) -> String) -> Fragment {
    match expr {
        Expr::Const(value) => Fragment::new(if *value { "1" } else { "0" }, Vec::new()),
        Expr::Leaf(leaf) => Fragment::new(
            format!(
                "EXISTS (SELECT 1 FROM {} WHERE source = s.id)",
                table(*leaf)
            ),
            Vec::new(),
        ),
        Expr::Meta { sql, params, .. } => Fragment::new(sql.clone(), params.clone()),
        Expr::And(children) | Expr::Or(children) => {
            let joiner = if matches!(expr, Expr::And(_)) {
                " AND "
            } else {
                " OR "
            };
            let parts: Vec<Fragment> = children.iter().map(|c| render(c, plan, table)).collect();
            Fragment::new(
                format!(
                    "({})",
                    parts
                        .iter()
                        .map(|p| p.sql.as_str())
                        .collect::<Vec<_>>()
                        .join(joiner)
                ),
                parts.into_iter().flat_map(|p| p.params).collect(),
            )
        }
        Expr::Not(child) => {
            let inner = render(child, plan, table);
            let known = known_of(child, plan);
            let mut params = inner.params;
            params.extend(known.params);
            Fragment::new(format!("(NOT {} AND {})", inner.sql, known.sql), params)
        }
    }
}

pub fn known_of(expr: &Expr, plan: &Plan) -> Fragment {
    fn visit(e: &Expr, plan: &Plan, parts: &mut Vec<Fragment>) {
        match e {
            Expr::Leaf(leaf) => parts.push(coverage_known(&plan.leaves[*leaf].dims)),
            Expr::Meta {
                known: Some(known), ..
            } => parts.push(known.clone()),
            Expr::And(children) | Expr::Or(children) => {
                children.iter().for_each(|c| visit(c, plan, parts))
            }
            Expr::Not(child) => visit(child, plan, parts),
            _ => {}
        }
    }
    let mut parts = Vec::new();
    visit(expr, plan, &mut parts);
    if parts.is_empty() {
        return Fragment::always();
    }
    Fragment::new(
        format!(
            "({})",
            parts
                .iter()
                .map(|p| p.sql.as_str())
                .collect::<Vec<_>>()
                .join(" AND ")
        ),
        parts.into_iter().flat_map(|p| p.params).collect(),
    )
}

pub fn universe_fragment(plan: &Plan) -> Fragment {
    let mut mask = flag::SPAM | flag::TRASH;
    if plan.universe.contains(&WidenedScope::Spam) {
        mask &= !flag::SPAM;
    }
    if plan.universe.contains(&WidenedScope::Trash) {
        mask &= !flag::TRASH;
    }
    if mask == 0 {
        return Fragment::always();
    }
    Fragment::new(
        "(s.kind != ? OR s.flags & ? = 0)",
        vec![Value::Integer(kind::MESSAGE), Value::Integer(mask)],
    )
}

pub fn used_dimensions(plan: &Plan) -> Vec<i64> {
    let mut dims = unique(plan.leaves.iter().flat_map(|l| l.dims.iter().copied()));
    dims.sort_unstable();
    dims
}

pub struct CoverageFragments {
    pub incomplete: Fragment,
    pub excluded: Fragment,
}

pub fn coverage_fragments(dims: &[i64]) -> CoverageFragments {
    let list = placeholders(dims.len());
    let dim_params = || dims.iter().map(|d| Value::Integer(*d)).collect::<Vec<_>>();
    let mut incomplete = dim_params();
    incomplete.extend([
        Value::Integer(coverage::COMPLETE),
        Value::Integer(coverage::EXCLUDED_BY_USER),
    ]);
    let mut excluded = dim_params();
    excluded.push(Value::Integer(coverage::EXCLUDED_BY_USER));
    CoverageFragments {
        incomplete: Fragment::new(
            format!(
                "EXISTS (SELECT 1 FROM search_coverage c WHERE c.source = s.id AND c.dimension IN ({list}) AND c.state NOT IN (?, ?))"
            ),
            incomplete,
        ),
        excluded: Fragment::new(
            format!(
                "EXISTS (SELECT 1 FROM search_coverage c WHERE c.source = s.id AND c.dimension IN ({list}) AND c.state = ?)"
            ),
            excluded,
        ),
    }
}
