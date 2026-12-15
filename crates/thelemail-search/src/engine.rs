use std::collections::HashMap;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

use crate::compile::{
    Expr, Fragment, FtsTable, Grouping, Plan, QueryContext, Resolution, Sort, Step, compile, quote,
    render, universe_fragment, used_dimensions, weight,
};
use crate::excerpt::{Excerpt, ExcerptPart, Highlight, Span, highlight};
use crate::functions::{bounded, compare_code_points, edit_distance, near_within};
use crate::query::{ParsedQuery, QueryError, Range};
use crate::suggest::{MAX_SUGGESTIONS, allowed_edits};
use crate::text::{code_points, normalize, trim};
use crate::types::{COLLECTION_LABEL, SourceKey, coverage, field, kind, role};

type Proximity = (Vec<String>, Vec<String>, usize);

pub const PAGE_SIZE: usize = 50;
const INCOMPLETE: &[i64] = &[
    coverage::PENDING,
    coverage::PROCESSING,
    coverage::UNSUPPORTED,
    coverage::LOCKED,
    coverage::FAILED,
    coverage::RESOURCE_LIMITED,
    coverage::DELETED,
    coverage::PASSWORD_REQUIRED,
    coverage::PARTIAL,
    coverage::TIMEOUT,
];
pub const SELECTIVE: i64 = 2000;
const PART_CHARS: i64 = 100_000;
const RECIPIENTS: usize = 3;
const COMPLETIONS: usize = 8;
const VOCAB_SLICE: i64 = 4096;

#[derive(Debug)]
pub enum RunError {
    Query(QueryError),
    Sql(rusqlite::Error),
}

impl From<rusqlite::Error> for RunError {
    fn from(err: rusqlite::Error) -> Self {
        RunError::Sql(err)
    }
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Query(err) => write!(f, "query error {}", err.code.as_str()),
            RunError::Sql(err) => write!(f, "search database: {err}"),
        }
    }
}

impl std::error::Error for RunError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Strategy {
    #[default]
    Auto,
    Scan,
    Candidates,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryOptions {
    pub sort: Sort,
    pub group: Grouping,
    pub strategy: Strategy,
}

impl QueryOptions {
    pub fn new(sort: Sort, group: Grouping) -> Self {
        Self {
            sort,
            group,
            strategy: Strategy::Auto,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub range: Range,
    pub original: String,
    pub replacement: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub id: u64,
    pub matches: i64,
    pub groups: i64,
    pub pages: usize,
    pub incomplete: i64,
    pub excluded: i64,
    pub suggestions: Vec<Suggestion>,
    pub dims: Vec<i64>,
    pub resolved: Vec<Resolution>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResultGroup {
    pub key: String,
    pub thread_id: Option<String>,
    pub matches: i64,
    pub exact: bool,
    pub score: f64,
    pub date: i64,
    pub best: SourceKey,
    pub sources: Vec<SourceKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResultRow {
    pub group: ResultGroup,
    pub subject: Option<String>,
    pub subject_spans: Vec<Span>,
    pub from: Option<Person>,
    pub to: Vec<Person>,
    pub flags: i64,
    pub known_flags: i64,
    pub attachments: i64,
    pub folders: Vec<String>,
    pub labels: Vec<String>,
    pub excerpt: Option<Excerpt>,
    pub filename: Option<String>,
    pub ocr_low: bool,
    pub fields: Vec<i64>,
    pub passage: Option<MatchedPassage>,
    pub channel: Option<Channel>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchedPassage {
    pub field: i64,
    pub attachment_id: Option<String>,
    pub place: Option<String>,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Words,
    Meaning,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PassageAt {
    pub epoch: i64,
    pub source: i64,
    pub ordinal: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageError {
    Invalidated,
    Closed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Completions {
    pub terms: Vec<String>,
    pub people: Vec<Person>,
}

pub(crate) struct Session {
    pub prefix: String,
    pub sort: Sort,
    pub group: Grouping,
    pub tables: Vec<String>,
    pub invalid: bool,
    pub done: bool,
    pub highlights: Vec<Highlight>,
    pub passages: HashMap<String, PassageAt>,
    pub channels: HashMap<String, Channel>,
}

impl Session {
    pub(crate) fn new(id: u64, sort: Sort, group: Grouping, highlights: Vec<Highlight>) -> Self {
        Self {
            prefix: format!("temp.q{id}"),
            sort,
            group,
            tables: Vec::new(),
            invalid: false,
            done: false,
            highlights,
            passages: HashMap::new(),
            channels: HashMap::new(),
        }
    }
}

#[derive(Default)]
pub struct Engine {
    pub(crate) next: u64,
    pub(crate) sessions: HashMap<u64, Session>,
    pub(crate) matrix: Option<crate::meaning::Matrix>,
}

const ORDER: [(Sort, &[(&str, bool)]); 3] = [
    (
        Sort::Relevance,
        &[
            ("tier", true),
            ("score", true),
            ("date", true),
            ("kind", false),
            ("sid", false),
        ],
    ),
    (
        Sort::Newest,
        &[("date", true), ("kind", false), ("sid", false)],
    ),
    (
        Sort::Oldest,
        &[("date", false), ("kind", false), ("sid", false)],
    ),
];

fn columns(sort: Sort) -> &'static [(&'static str, bool)] {
    ORDER
        .iter()
        .find(|(s, _)| *s == sort)
        .map(|(_, c)| *c)
        .unwrap()
}

pub(crate) fn order_by(sort: Sort) -> String {
    columns(sort)
        .iter()
        .map(|(c, desc)| {
            if *desc {
                format!("{c} DESC")
            } else {
                (*c).to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn better(sort: Sort) -> String {
    let side = |prefix: &str| {
        columns(sort)
            .iter()
            .map(|(c, desc)| format!("{}{prefix}{c}", if *desc { "-" } else { "" }))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!("({}) < ({})", side("excluded."), side(""))
}

pub(crate) fn group_key(group: Grouping) -> String {
    match group {
        Grouping::Thread => format!(
            "CASE WHEN s.kind = {} AND s.thread_id IS NOT NULL THEN 't' || s.thread_id ELSE s.kind || ':' || s.source_id END",
            kind::MESSAGE
        ),
        Grouping::Message => "s.kind || ':' || s.source_id".to_owned(),
    }
}

fn driver(expr: &Expr, tables: &[String], sizes: &[i64]) -> Option<(String, i64)> {
    match expr {
        Expr::Leaf(k) => Some((format!("SELECT source FROM {}", tables[*k]), sizes[*k])),
        Expr::And(children) => children
            .iter()
            .filter_map(|c| driver(c, tables, sizes))
            .min_by_key(|(_, n)| *n),
        Expr::Or(children) => {
            let sets = children
                .iter()
                .map(|c| driver(c, tables, sizes))
                .collect::<Option<Vec<_>>>()?;
            let total = sets.iter().map(|(_, n)| n).sum();
            Some((
                sets.into_iter()
                    .map(|(sql, _)| sql)
                    .collect::<Vec<_>>()
                    .join(" UNION "),
                total,
            ))
        }
        _ => None,
    }
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

fn and(parts: Vec<Fragment>) -> Fragment {
    if parts.is_empty() {
        return Fragment::always();
    }
    Fragment::new(
        parts
            .iter()
            .map(|p| format!("({})", p.sql))
            .collect::<Vec<_>>()
            .join(" AND "),
        parts.into_iter().flat_map(|p| p.params).collect(),
    )
}

pub(crate) fn range_of(conn: &Connection, table: &str) -> rusqlite::Result<(i64, i64)> {
    let (lo, hi): (Option<i64>, Option<i64>) = conn.query_row(
        &format!("SELECT min(rowid), max(rowid) FROM {table}"),
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(match (lo, hi) {
        (Some(lo), Some(hi)) => (lo, hi),
        _ => (1, 0),
    })
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn run(
        &mut self,
        conn: &Connection,
        query: &ParsedQuery,
        ctx: &QueryContext,
        options: QueryOptions,
    ) -> Result<Summary, RunError> {
        let plan = compile(query, ctx).map_err(RunError::Query)?;
        self.next += 1;
        let id = self.next;
        let session = Session::new(id, options.sort, options.group, plan.highlights.clone());
        self.sessions.insert(id, session);
        match self.execute(conn, id, &plan, options) {
            Ok(summary) => {
                if let Some(s) = self.sessions.get_mut(&id) {
                    s.done = true;
                }
                Ok(summary)
            }
            Err(err) => {
                self.close(conn, id);
                Err(RunError::Sql(err))
            }
        }
    }

    pub(crate) fn table(
        &mut self,
        conn: &Connection,
        id: u64,
        name: &str,
        columns: &str,
        indexes: &[String],
    ) -> rusqlite::Result<String> {
        let session = self.sessions.get_mut(&id).unwrap();
        let table = format!("{}_{name}", session.prefix);
        conn.execute_batch(&format!("CREATE TABLE {table} ({columns})"))?;
        session.tables.push(table.clone());
        let bare = &table["temp.".len()..];
        for (i, cols) in indexes.iter().enumerate() {
            conn.execute_batch(&format!("CREATE INDEX {table}_i{i} ON {bare} ({cols})"))?;
        }
        Ok(table)
    }

    pub(crate) fn execute(
        &mut self,
        conn: &Connection,
        id: u64,
        plan: &Plan,
        options: QueryOptions,
    ) -> rusqlite::Result<Summary> {
        let universe = universe_fragment(plan);
        let mut filter_parts = vec![universe.clone()];
        filter_parts.extend(
            plan.filters
                .iter()
                .map(|f| render(f, plan, &|_| String::new())),
        );
        let filters = and(filter_parts);
        let sources = range_of(conn, "search_sources")?;

        let mut candidates: Option<String> = None;
        if !plan.filters.is_empty() && options.strategy != Strategy::Scan {
            let table = self.table(conn, id, "c", "source INTEGER PRIMARY KEY", &[])?;
            let mut values = vec![Value::Integer(sources.0), Value::Integer(sources.1)];
            values.extend(filters.params.iter().cloned());
            let count = conn.execute(
                &format!(
                    "INSERT INTO {table} (source) SELECT s.id FROM search_sources s WHERE s.id BETWEEN ? AND ? AND {}",
                    filters.sql
                ),
                params_from_iter(values),
            )? as i64;
            if count < SELECTIVE || options.strategy == Strategy::Candidates {
                candidates = Some(table);
            }
        }
        let scope = match &candidates {
            Some(table) => range_of(conn, table)?,
            None => sources,
        };

        let mut leaf_tables = Vec::new();
        for (k, leaf) in plan.leaves.iter().enumerate() {
            let table = self.table(
                conn,
                id,
                &format!("l{k}"),
                "source INTEGER PRIMARY KEY, score REAL NOT NULL",
                &[],
            )?;
            for step in &leaf.steps {
                self.step(conn, step, &table, candidates.as_deref())?;
            }
            leaf_tables.push(table);
        }

        let table_of = |leaf: usize| leaf_tables[leaf].clone();
        let expr = render(&plan.expr, plan, &table_of);
        let positive: Vec<usize> = (0..plan.leaves.len())
            .filter(|k| plan.leaves[*k].positive)
            .collect();
        let exact: Vec<usize> = positive
            .iter()
            .copied()
            .filter(|k| plan.leaves[*k].exact)
            .collect();
        let score = if positive.is_empty() {
            "0".to_owned()
        } else {
            positive
                .iter()
                .map(|k| {
                    format!(
                        "coalesce((SELECT score FROM {} WHERE source = s.id), 0)",
                        table_of(*k)
                    )
                })
                .collect::<Vec<_>>()
                .join(" + ")
        };
        let tier = if exact.is_empty() {
            "0".to_owned()
        } else {
            format!(
                "({})",
                exact
                    .iter()
                    .map(|k| format!(
                        "EXISTS (SELECT 1 FROM {} WHERE source = s.id)",
                        table_of(*k)
                    ))
                    .collect::<Vec<_>>()
                    .join(" OR ")
            )
        };
        let sort = options.sort;
        let order = order_by(sort);
        let matches = self.table(
            conn,
            id,
            "m",
            "source INTEGER PRIMARY KEY, grp TEXT NOT NULL, thread TEXT, tier INTEGER NOT NULL, score REAL NOT NULL, date INTEGER NOT NULL, kind INTEGER NOT NULL, sid TEXT NOT NULL",
            &[format!("grp, {order}")],
        )?;
        let groups = self.table(
            conn,
            id,
            "g",
            "grp TEXT PRIMARY KEY, thread TEXT, n INTEGER NOT NULL, tier INTEGER NOT NULL, score REAL NOT NULL, date INTEGER NOT NULL, kind INTEGER NOT NULL, sid TEXT NOT NULL",
            std::slice::from_ref(&order),
        )?;
        let from = match &candidates {
            Some(c) => format!(
                "{c} c JOIN search_sources s ON s.id = c.source WHERE c.source BETWEEN ? AND ?"
            ),
            None => "search_sources s WHERE s.id BETWEEN ? AND ?".to_owned(),
        };
        let mut sizes = Vec::with_capacity(leaf_tables.len());
        for table in &leaf_tables {
            sizes.push(
                conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
                    r.get::<_, i64>(0)
                })?,
            );
        }
        let driven = match driver(&plan.expr, &leaf_tables, &sizes) {
            Some((set, _)) => {
                format!(
                    "({set}) d CROSS JOIN search_sources s ON s.id = d.source WHERE d.source BETWEEN ? AND ?"
                )
            }
            None => from.clone(),
        };
        let insert_matches = format!(
            "INSERT INTO {matches} (source, grp, thread, tier, score, date, kind, sid)
             SELECT s.id, {}, CASE WHEN s.kind = {} THEN s.thread_id END, {tier}, tl_sig({score}), s.date, s.kind, s.source_id
             FROM {driven} AND {} AND {}",
            group_key(options.group),
            kind::MESSAGE,
            universe.sql,
            expr.sql
        );
        let pick = |col: &str| {
            format!(
                "{col} = CASE WHEN {} THEN excluded.{col} ELSE {col} END",
                better(sort)
            )
        };
        let upsert_groups = format!(
            "INSERT INTO {groups} (grp, thread, n, tier, score, date, kind, sid)
             SELECT grp, thread, 1, tier, score, date, kind, sid FROM {matches} WHERE source BETWEEN ? AND ?
             ON CONFLICT (grp) DO UPDATE SET n = n + 1, {}",
            ["tier", "score", "date", "kind", "sid"].iter().map(|c| pick(c)).collect::<Vec<_>>().join(", ")
        );

        let mut values = vec![Value::Integer(scope.0), Value::Integer(scope.1)];
        values.extend(universe.params.iter().cloned());
        values.extend(expr.params.iter().cloned());
        let total = conn.execute(&insert_matches, params_from_iter(values))? as i64;
        if total > 0 {
            conn.execute(&upsert_groups, params![scope.0, scope.1])?;
        }

        let dims = used_dimensions(plan);
        let (mut incomplete, mut excluded) = (0, 0);
        if !dims.is_empty() {
            let dim_list = placeholders(dims.len());
            let count = |states: &[i64]| -> rusqlite::Result<i64> {
                let sql = format!(
                    "SELECT count(*) FROM {from} AND s.id IN (SELECT c.source FROM search_coverage c WHERE c.dimension IN ({dim_list}) AND c.state IN ({})) AND {}",
                    placeholders(states.len()),
                    filters.sql
                );
                let mut values = vec![Value::Integer(scope.0), Value::Integer(scope.1)];
                values.extend(dims.iter().map(|d| Value::Integer(*d)));
                values.extend(states.iter().map(|v| Value::Integer(*v)));
                values.extend(filters.params.iter().cloned());
                conn.query_row(&sql, params_from_iter(values), |r| r.get(0))
            };
            incomplete = count(INCOMPLETE)?;
            excluded = count(&[coverage::EXCLUDED_BY_USER])?;
        }

        let group_count: i64 =
            conn.query_row(&format!("SELECT count(*) FROM {groups}"), [], |r| r.get(0))?;
        let suggestions = if total == 0 && !plan.suggestible.is_empty() {
            self.suggest(conn, plan)?
        } else {
            Vec::new()
        };
        Ok(Summary {
            id,
            matches: total,
            groups: group_count,
            pages: (group_count as usize).div_ceil(PAGE_SIZE),
            incomplete,
            excluded,
            suggestions,
            dims,
            resolved: plan.resolved.clone(),
        })
    }

    pub(crate) fn step(
        &mut self,
        conn: &Connection,
        step: &Step,
        table: &str,
        candidates: Option<&str>,
    ) -> rusqlite::Result<()> {
        match step {
            Step::Fts {
                table: fts,
                query,
                fields,
                role: wanted,
                verify,
                near,
            } => {
                let near = match near {
                    Some(n) => self.overlap(conn, &n.left, &n.right, n.distance)?,
                    None => None,
                };
                let restrict = candidates
                    .map(|c| format!(" AND x.source IN (SELECT source FROM {c})"))
                    .unwrap_or_default();
                let in_fields = fields
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let by_role = wanted
                    .map(|r| format!(" AND x.locator = {r}"))
                    .unwrap_or_default();
                let text = if verify.is_some() || near.is_some() {
                    "x.text"
                } else {
                    "NULL"
                };
                let sql = match fts {
                    FtsTable::Parts => format!(
                        "SELECT x.source, x.field, -bm25(search_parts_fts), {text}
                         FROM search_parts_fts JOIN search_parts x ON x.id = search_parts_fts.rowid
                         WHERE search_parts_fts MATCH ? AND x.field IN ({in_fields}){by_role}{restrict}"
                    ),
                    FtsTable::Literals => format!(
                        "SELECT x.source, x.field, -bm25(search_literals_fts), NULL
                         FROM search_literals_fts JOIN search_literals x ON x.id = search_literals_fts.rowid
                         WHERE search_literals_fts MATCH ? AND x.field IN ({in_fields}){restrict}"
                    ),
                };
                if verify.is_none() && near.is_none() {
                    let (rank, from) = match fts {
                        FtsTable::Parts => (
                            "bm25(search_parts_fts)",
                            "search_parts_fts JOIN search_parts x ON x.id = search_parts_fts.rowid",
                        ),
                        FtsTable::Literals => (
                            "bm25(search_literals_fts)",
                            "search_literals_fts JOIN search_literals x ON x.id = search_literals_fts.rowid",
                        ),
                    };
                    let fts_table = from.split(' ').next().unwrap_or_default();
                    let weights = fields
                        .iter()
                        .map(|f| format!("WHEN {f} THEN {:?}", weight(*f)))
                        .collect::<Vec<_>>()
                        .join(" ");
                    conn.execute(
                        &format!(
                            "WITH hits AS MATERIALIZED (
                               SELECT x.source AS source, -{rank} * CASE x.field {weights} ELSE 0.0 END AS score FROM {from}
                               WHERE {fts_table} MATCH ? AND x.field IN ({in_fields}){by_role}{restrict})
                             INSERT INTO {table} (source, score)
                             SELECT source, sum(score) FROM hits WHERE true GROUP BY source
                             ON CONFLICT (source) DO UPDATE SET score = score + excluded.score"
                        ),
                        [query],
                    )?;
                    return Ok(());
                }
                let mut scores: Vec<(i64, f64)> = Vec::new();
                let mut index: HashMap<i64, usize> = HashMap::new();
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query([query])?;
                while let Some(row) = rows.next()? {
                    let f: i64 = row.get(1)?;
                    if verify.is_some() || near.is_some() {
                        let text: Option<String> = row.get(3)?;
                        if let Some(needle) = verify
                            && !bounded(text.as_deref(), needle)
                        {
                            continue;
                        }
                        if let Some((left, right, distance)) = &near {
                            let tokens = self.tokens(conn, text.as_deref().unwrap_or(""))?;
                            if !near_within(&tokens, left, right, *distance) {
                                continue;
                            }
                        }
                    }
                    let source: i64 = row.get(0)?;
                    let value: f64 = row.get(2)?;
                    let add = value * weight(f);
                    match index.get(&source) {
                        Some(&i) => scores[i].1 += add,
                        None => {
                            index.insert(source, scores.len());
                            scores.push((source, add));
                        }
                    }
                }
                let mut insert = conn.prepare(&format!(
                    "INSERT INTO {table} (source, score) VALUES (?, ?) ON CONFLICT (source) DO UPDATE SET score = score + excluded.score"
                ))?;
                for (source, score) in scores {
                    insert.execute(params![source, score])?;
                }
            }
            Step::MsgId { query, needle } => {
                let restrict = candidates
                    .map(|c| format!(" AND s.id IN (SELECT source FROM {c})"))
                    .unwrap_or_default();
                conn.execute(
                    &format!(
                        "INSERT INTO {table} (source, score)
                         SELECT DISTINCT s.id, 0 FROM search_literals_fts
                         JOIN search_literals l ON l.id = search_literals_fts.rowid
                         JOIN search_sources s ON s.id = l.source
                         WHERE search_literals_fts MATCH ? AND l.field = ? AND tl_bounded(s.message_id, ?){restrict}
                         ON CONFLICT (source) DO NOTHING"
                    ),
                    params![query, field::IDENTIFIER, needle],
                )?;
            }
            Step::Scan { needle, fields } => {
                let restrict = candidates
                    .map(|c| format!(" AND p.source IN (SELECT source FROM {c})"))
                    .unwrap_or_default();
                let mut values: Vec<Value> = fields.iter().map(|f| Value::Integer(*f)).collect();
                values.push(Value::Text(needle.clone()));
                conn.execute(
                    &format!(
                        "INSERT INTO {table} (source, score)
                         SELECT DISTINCT p.source, 0 FROM search_parts p
                         WHERE p.field IN ({}) AND instr(tl_fold(p.text), ?) > 0{restrict}
                         ON CONFLICT (source) DO NOTHING",
                        placeholders(fields.len())
                    ),
                    params_from_iter(values),
                )?;
            }
        }
        Ok(())
    }

    fn ensure_tokenizer(&mut self, conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS temp.tl_tokens USING fts5 (t, tokenize = 'unicode61 remove_diacritics 2');
             CREATE VIRTUAL TABLE IF NOT EXISTS temp.tl_tokens_v USING fts5vocab (temp, tl_tokens, instance);",
        )
    }

    pub fn tokens(&mut self, conn: &Connection, text: &str) -> rusqlite::Result<Vec<String>> {
        self.ensure_tokenizer(conn)?;
        conn.prepare_cached("DELETE FROM temp.tl_tokens")?
            .execute([])?;
        conn.prepare_cached("INSERT INTO temp.tl_tokens (rowid, t) VALUES (1, ?)")?
            .execute([normalize(text).as_ref()])?;
        let mut stmt =
            conn.prepare_cached("SELECT term, offset FROM temp.tl_tokens_v ORDER BY offset")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect()
    }

    fn overlap(
        &mut self,
        conn: &Connection,
        left: &str,
        right: &str,
        distance: usize,
    ) -> rusqlite::Result<Option<Proximity>> {
        let left = self.tokens(conn, left)?;
        let right = self.tokens(conn, right)?;
        if !left.iter().any(|t| right.contains(t)) {
            return Ok(None);
        }
        Ok(Some((left, right, distance)))
    }

    fn vocab(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(&format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS temp.tl_vocab USING fts5vocab ({}, search_parts_fts, row)",
            crate::schema::home(conn)?
        ))
    }

    fn suggest(&mut self, conn: &Connection, plan: &Plan) -> rusqlite::Result<Vec<Suggestion>> {
        Self::vocab(conn)?;
        struct Target<'a> {
            text: &'a str,
            range: Range,
            chars: Vec<char>,
            max: usize,
        }
        let mut targets = Vec::new();
        for term in &plan.suggestible {
            let tokens = self.tokens(conn, &term.text)?;
            if tokens.len() != 1 {
                continue;
            }
            let chars: Vec<char> = tokens[0].chars().collect();
            let max = allowed_edits(chars.len());
            if max == 0 {
                continue;
            }
            let known: Option<i64> = conn
                .prepare_cached("SELECT doc FROM temp.tl_vocab WHERE term = ?")?
                .query_row([&tokens[0]], |r| r.get(0))
                .optional()?;
            if known.is_some_and(|d| d != 0) {
                continue;
            }
            targets.push(Target {
                text: &term.text,
                range: term.range,
                chars,
                max,
            });
        }
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        struct Candidate {
            target: usize,
            replacement: String,
            distance: usize,
            documents: i64,
        }
        let mut found = Vec::new();
        let mut after = String::new();
        loop {
            let rows: Vec<(String, i64)> = conn
                .prepare_cached(
                    "SELECT term, doc FROM temp.tl_vocab WHERE term > ? ORDER BY term LIMIT ?",
                )?
                .query_map(params![after, VOCAB_SLICE], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let Some((last, _)) = rows.last() else {
                break;
            };
            after = last.clone();
            for (term, doc) in &rows {
                let chars: Vec<char> = term.chars().collect();
                for (t, target) in targets.iter().enumerate() {
                    if chars.len().abs_diff(target.chars.len()) > target.max {
                        continue;
                    }
                    let distance = edit_distance(&target.chars, &chars, target.max);
                    if distance > 0 && distance <= target.max {
                        found.push(Candidate {
                            target: t,
                            replacement: term.clone(),
                            distance,
                            documents: *doc,
                        });
                    }
                }
            }
            if (rows.len() as i64) < VOCAB_SLICE {
                break;
            }
        }
        found.sort_by(|a, b| {
            a.distance
                .cmp(&b.distance)
                .then(b.documents.cmp(&a.documents))
                .then(compare_code_points(&a.replacement, &b.replacement))
                .then(
                    targets[a.target]
                        .range
                        .start
                        .cmp(&targets[b.target].range.start),
                )
        });
        Ok(found
            .into_iter()
            .take(MAX_SUGGESTIONS)
            .map(|c| Suggestion {
                range: targets[c.target].range,
                original: targets[c.target].text.to_owned(),
                replacement: c.replacement,
            })
            .collect())
    }

    pub fn page(
        &mut self,
        conn: &Connection,
        id: u64,
        index: usize,
    ) -> Result<Vec<ResultRow>, PageError> {
        let Some(session) = self.sessions.get(&id) else {
            return Err(PageError::Closed);
        };
        if session.invalid {
            return Err(PageError::Invalidated);
        }
        rows(conn, session, index, PAGE_SIZE).map_err(|_| PageError::Closed)
    }

    pub fn top(
        &mut self,
        conn: &Connection,
        id: u64,
        limit: usize,
    ) -> Result<Vec<ResultRow>, PageError> {
        let Some(session) = self.sessions.get(&id) else {
            return Err(PageError::Closed);
        };
        if session.invalid {
            return Err(PageError::Invalidated);
        }
        rows(conn, session, 0, limit).map_err(|_| PageError::Closed)
    }

    pub fn groups(
        &mut self,
        conn: &Connection,
        id: u64,
        index: usize,
    ) -> Result<Vec<ResultGroup>, PageError> {
        let Some(session) = self.sessions.get(&id) else {
            return Err(PageError::Closed);
        };
        if session.invalid {
            return Err(PageError::Invalidated);
        }
        groups(conn, session, index).map_err(|_| PageError::Closed)
    }

    pub fn complete(&mut self, conn: &Connection, prefix: &str) -> rusqlite::Result<Completions> {
        let tokens = self.tokens(conn, prefix)?;
        let last = tokens.last().cloned();
        let mut terms = Vec::new();
        if let Some(last) = last.as_ref().filter(|l| code_points(l) >= 2) {
            Self::vocab(conn)?;
            let mut rows: Vec<(String, i64)> = conn
                .prepare_cached(
                    "SELECT term, doc FROM temp.tl_vocab WHERE term >= ? AND term < ? LIMIT 200",
                )?
                .query_map(params![last, format!("{last}\u{10FFFF}")], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            for (term, _) in rows {
                if &term != last && terms.len() < COMPLETIONS {
                    terms.push(term);
                }
            }
        }
        let needle = trim(prefix).to_lowercase();
        let mut people: Vec<Person> = Vec::new();
        if code_points(&needle) >= 2 {
            let mut add = |rows: Vec<(String, String)>| {
                for (name, address) in rows {
                    if people.len() >= COMPLETIONS || people.iter().any(|p| p.address == address) {
                        continue;
                    }
                    people.push(Person { name, address });
                }
            };
            add(conn
                .prepare_cached(
                    "SELECT name, address FROM search_participants WHERE address >= ? AND address < ? AND role != ?
                     GROUP BY address ORDER BY count(*) DESC LIMIT ?",
                )?
                .query_map(params![needle, format!("{needle}\u{10FFFF}"), role::DELIVERED_TO, COMPLETIONS as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<rusqlite::Result<_>>()?);
            if let Some(last) = &last {
                let rows = conn
                    .prepare_cached(
                        "SELECT p.name, p.address FROM search_participants p WHERE p.role != ? AND p.source IN (
                            SELECT x.source FROM search_parts_fts JOIN search_parts x ON x.id = search_parts_fts.rowid
                            WHERE search_parts_fts MATCH ? AND x.field = ? LIMIT 200)
                         AND instr(tl_fold(p.name), tl_fold(?)) > 0 GROUP BY p.address ORDER BY count(*) DESC LIMIT ?",
                    )?
                    .query_map(
                        params![role::DELIVERED_TO, format!("{} *", quote(last)), field::PARTICIPANT, last, COMPLETIONS as i64],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?
                    .collect::<rusqlite::Result<_>>()?;
                add(rows);
            }
        }
        Ok(Completions { terms, people })
    }

    pub fn close(&mut self, conn: &Connection, id: u64) {
        if let Some(mut session) = self.sessions.remove(&id) {
            drop_tables(conn, &mut session);
        }
    }

    pub fn close_all(&mut self, conn: &Connection) {
        for (_, mut session) in self.sessions.drain() {
            drop_tables(conn, &mut session);
        }
    }

    pub fn invalidate(&mut self, conn: &Connection, source: i64) {
        for session in self.sessions.values_mut() {
            if session.invalid {
                continue;
            }
            let table = format!("{}_m", session.prefix);
            if !session.tables.contains(&table) {
                continue;
            }
            let hit: Option<i64> = conn
                .query_row(
                    &format!("SELECT 1 FROM {table} WHERE source = ?"),
                    [source],
                    |r| r.get(0),
                )
                .optional()
                .unwrap_or(None);
            if hit.is_some() {
                session.invalid = true;
            }
        }
    }

    pub fn invalidate_all(&mut self) {
        for session in self.sessions.values_mut() {
            session.invalid = true;
        }
    }

    pub fn is_open(&self, id: u64) -> bool {
        self.sessions.get(&id).is_some_and(|s| !s.invalid)
    }
}

pub(crate) fn drop_tables(conn: &Connection, session: &mut Session) {
    for table in session.tables.drain(..).rev() {
        let _ = conn.execute_batch(&format!("DROP TABLE IF EXISTS {table}"));
    }
}

fn groups(
    conn: &Connection,
    session: &Session,
    index: usize,
) -> rusqlite::Result<Vec<ResultGroup>> {
    let p = &session.prefix;
    let order = order_by(session.sort);
    let mut stmt = conn.prepare(&format!(
        "SELECT grp, thread, n, tier, score, date, kind, sid FROM {p}_g ORDER BY {order} LIMIT ? OFFSET ?"
    ))?;
    let mut out: Vec<ResultGroup> = stmt
        .query_map(params![PAGE_SIZE as i64, (index * PAGE_SIZE) as i64], |r| {
            Ok(ResultGroup {
                key: r.get(0)?,
                thread_id: r.get(1)?,
                matches: r.get(2)?,
                exact: r.get::<_, i64>(3)? == 1,
                score: r.get(4)?,
                date: r.get(5)?,
                best: SourceKey {
                    kind: r.get(6)?,
                    source_id: r.get(7)?,
                },
                sources: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    if out.is_empty() {
        return Ok(out);
    }
    let keys: Vec<Value> = out.iter().map(|g| Value::Text(g.key.clone())).collect();
    let mut members: HashMap<String, Vec<SourceKey>> = HashMap::new();
    let mut stmt = conn.prepare(&format!(
        "SELECT grp, kind, sid FROM {p}_m WHERE grp IN ({}) ORDER BY grp, {order}",
        placeholders(keys.len())
    ))?;
    let mut rows = stmt.query(params_from_iter(keys))?;
    while let Some(row) = rows.next()? {
        members.entry(row.get(0)?).or_default().push(SourceKey {
            kind: row.get(1)?,
            source_id: row.get(2)?,
        });
    }
    for g in &mut out {
        g.sources = members.remove(&g.key).unwrap_or_default();
    }
    Ok(out)
}

fn rows(
    conn: &Connection,
    session: &Session,
    index: usize,
    limit: usize,
) -> rusqlite::Result<Vec<ResultRow>> {
    groups(conn, session, index)?
        .into_iter()
        .take(limit)
        .map(|g| {
            let at = session.passages.get(&g.key).copied();
            let channel = session.channels.get(&g.key).copied();
            let mut row = hydrate(conn, g, &session.highlights)?;
            row.passage = match at {
                Some(at) => crate::meaning::passage(conn, at)?,
                None => None,
            };
            row.channel = channel;
            Ok(row)
        })
        .collect()
}

pub fn hydrate(
    conn: &Connection,
    group: ResultGroup,
    highlights: &[Highlight],
) -> rusqlite::Result<ResultRow> {
    let head: Option<(i64, i64, i64)> = conn
        .prepare_cached(
            "SELECT id, flags, known_flags FROM search_sources WHERE kind = ? AND source_id = ?",
        )?
        .query_row(params![group.best.kind, group.best.source_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let Some((id, flags, known_flags)) = head else {
        return Ok(ResultRow {
            group,
            subject: None,
            subject_spans: Vec::new(),
            from: None,
            to: Vec::new(),
            flags: 0,
            known_flags: 0,
            attachments: 0,
            folders: Vec::new(),
            labels: Vec::new(),
            excerpt: None,
            filename: None,
            ocr_low: false,
            fields: Vec::new(),
            passage: None,
            channel: None,
        });
    };
    let mut subject: Option<String> = None;
    let mut parts = Vec::new();
    {
        let mut stmt = conn.prepare_cached(
            "SELECT field, substr(text, 1, ?), attachment_id, locator, place FROM search_parts WHERE source = ? AND field != ? ORDER BY id",
        )?;
        let mut rows = stmt.query(params![PART_CHARS, id, field::PARTICIPANT])?;
        while let Some(row) = rows.next()? {
            let f: i64 = row.get(0)?;
            let text: String = row.get(1)?;
            if f == field::SUBJECT {
                subject.get_or_insert(text);
            } else {
                parts.push(ExcerptPart {
                    field: f,
                    text,
                    attachment_id: row.get(2)?,
                    locator: row.get(3)?,
                    place: row.get(4)?,
                });
            }
        }
    }
    let people: Vec<(i64, String, String)> = conn
        .prepare_cached(
            "SELECT role, name, address FROM search_participants WHERE source = ? AND role IN (?, ?) ORDER BY rowid",
        )?
        .query_map(params![id, role::FROM, role::TO], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let from = people
        .iter()
        .find(|p| p.0 == role::FROM)
        .map(|(_, name, address)| Person {
            name: name.clone(),
            address: address.clone(),
        });
    let to = people
        .iter()
        .filter(|p| p.0 == role::TO)
        .take(RECIPIENTS)
        .map(|(_, name, address)| Person {
            name: name.clone(),
            address: address.clone(),
        })
        .collect();
    let attachments: i64 = conn
        .prepare_cached("SELECT count(*) FROM search_attachments WHERE source = ? AND inline = 0")?
        .query_row([id], |r| r.get(0))?;
    let mut folders = Vec::new();
    let mut labels = Vec::new();
    {
        let mut stmt = conn.prepare_cached(
            "SELECT collection_id, type FROM search_collections WHERE source = ?",
        )?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            let collection: String = row.get(0)?;
            if row.get::<_, i64>(1)? == COLLECTION_LABEL {
                labels.push(collection);
            } else {
                folders.push(collection);
            }
        }
    }
    let lit = highlight(subject.as_deref(), &parts, highlights);
    let filename = match lit.excerpt.as_ref().and_then(|e| e.attachment_id.clone()) {
        Some(attachment) => conn
            .prepare_cached(
                "SELECT filename FROM search_attachments WHERE source = ? AND attachment_id = ?",
            )?
            .query_row(params![id, attachment], |r| r.get(0))
            .optional()?,
        None => None,
    };
    let ocr_low = match lit.excerpt.as_ref() {
        Some(e) if e.place.as_deref().is_some_and(|p| p.starts_with("ocr:")) => conn
            .prepare_cached(
                "SELECT q.ocr_low FROM search_attachment_queue q
                 JOIN search_sources s ON s.source_id = q.source_id AND s.content_rev = q.content_rev
                 WHERE s.id = ? AND q.attachment_id = ?",
            )?
            .query_row(params![id, e.attachment_id], |r| r.get::<_, i64>(0))
            .optional()?
            .is_some_and(|low| low == 1),
        _ => false,
    };
    Ok(ResultRow {
        group,
        subject,
        subject_spans: lit.subject,
        from,
        to,
        flags,
        known_flags,
        attachments,
        folders,
        labels,
        excerpt: lit.excerpt,
        filename,
        ocr_low,
        fields: lit.fields,
        passage: None,
        channel: None,
    })
}

pub fn internal_id(conn: &Connection, key: &SourceKey) -> rusqlite::Result<Option<i64>> {
    conn.prepare_cached("SELECT id FROM search_sources WHERE kind = ? AND source_id = ?")?
        .query_row(params![key.kind, key.source_id], |r| r.get(0))
        .optional()
}
