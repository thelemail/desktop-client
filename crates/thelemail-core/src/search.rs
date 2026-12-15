use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use thelemail_embed::{DIMENSIONS, Failure};
use thelemail_search::compile::{Folder, Grouping, Label, QueryContext, Resolution, Sort};
use thelemail_search::engine::{
    Channel, Completions, Engine, PageError, QueryOptions, ResultRow, RunError, Suggestion,
};
use thelemail_search::excerpt::{Excerpt, Span};
use thelemail_search::meaning::{MATRIX_CAPACITY, MeaningError, MeaningOptions};
use thelemail_search::query::{
    Eligibility, ParsedQuery, QueryError, QuerySnapshot, meaning_split, parse_query,
};
use thelemail_search::types::{coverage, dimension};

use crate::Core;
use crate::api::collections::CollectionKind;
use crate::mailbox::{MailRow, ViewQuery};

pub const PREVIEW_ROWS: usize = 6;

#[derive(Debug, Clone, PartialEq)]
pub struct RowMatch {
    pub matches: i64,
    pub exact: bool,
    pub subject_spans: Vec<Span>,
    pub excerpt: Option<Excerpt>,
    pub filename: Option<String>,
    pub ocr_low: bool,
    pub fields: Vec<i64>,
    pub channel: Option<Channel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimilarStatus {
    Ready,
    TooLong,
    Preparing,
    Unavailable(Failure),
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Similar {
    pub status: SimilarStatus,
    pub main: bool,
    pub groups: i64,
    pub incomplete: i64,
    pub capped: i64,
    pub rebuilding: bool,
}

impl Similar {
    fn status(status: SimilarStatus, main: bool) -> Self {
        Self {
            status,
            main,
            groups: 0,
            incomplete: 0,
            capped: 0,
            rebuilding: false,
        }
    }
}

pub fn related_allowed(eligibility: Eligibility, exact: i64) -> bool {
    match eligibility {
        Eligibility::Related => true,
        Eligibility::Meaning => exact == 0,
        Eligibility::Words => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Gap {
    Waiting,
    Locked,
    Failed,
    TooLarge,
    Unsupported,
    Password,
    Partial,
    Timeout,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DimensionCoverage {
    pub dimension: i64,
    pub total: i64,
    pub done: i64,
    pub excluded: i64,
    pub gaps: Vec<(Gap, i64)>,
}

impl DimensionCoverage {
    pub fn missing(&self) -> i64 {
        self.total - self.done - self.excluded
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoverageView {
    pub dimensions: Vec<DimensionCoverage>,
    pub inventory_done: bool,
    pub complete: bool,
}

pub const SHOWN_DIMENSIONS: [i64; 6] = [
    dimension::METADATA,
    dimension::BODY,
    dimension::ATTACHMENT_METADATA,
    dimension::ATTACHMENT_TEXT,
    dimension::OCR,
    dimension::SEMANTIC,
];

fn gap_of(state: i64) -> Gap {
    match state {
        coverage::LOCKED => Gap::Locked,
        coverage::FAILED => Gap::Failed,
        coverage::RESOURCE_LIMITED => Gap::TooLarge,
        coverage::UNSUPPORTED => Gap::Unsupported,
        coverage::PASSWORD_REQUIRED => Gap::Password,
        coverage::PARTIAL => Gap::Partial,
        coverage::TIMEOUT => Gap::Timeout,
        _ => Gap::Waiting,
    }
}

pub fn coverage_of(counts: &[(i64, i64, i64)], inventory_done: bool) -> CoverageView {
    let mut dimensions: Vec<DimensionCoverage> = Vec::new();
    for &(dim, state, count) in counts {
        if state == coverage::DELETED {
            continue;
        }
        let at = match dimensions.iter().position(|d| d.dimension == dim) {
            Some(at) => at,
            None => {
                dimensions.push(DimensionCoverage {
                    dimension: dim,
                    ..Default::default()
                });
                dimensions.len() - 1
            }
        };
        let d = &mut dimensions[at];
        d.total += count;
        match state {
            coverage::COMPLETE => d.done += count,
            coverage::EXCLUDED_BY_USER => d.excluded += count,
            _ => {
                let gap = gap_of(state);
                match d.gaps.iter_mut().find(|(g, _)| *g == gap) {
                    Some((_, n)) => *n += count,
                    None => d.gaps.push((gap, count)),
                }
            }
        }
    }
    dimensions.sort_by_key(|d| d.dimension);
    for d in &mut dimensions {
        d.gaps.sort();
    }
    let complete = inventory_done
        && dimensions
            .iter()
            .filter(|d| SHOWN_DIMENSIONS.contains(&d.dimension))
            .all(|d| d.missing() == 0);
    CoverageView {
        dimensions,
        inventory_done,
        complete,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressState {
    Previews,
    Reading,
    Attention,
    Model,
    Preparing,
    Meaning,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub state: ProgressState,
    pub done: u64,
    pub total: u64,
    pub fraction: f32,
}

impl Progress {
    fn of(state: ProgressState, done: u64, total: u64) -> Self {
        let fraction = if total == 0 {
            0.0
        } else {
            (done as f64 / total as f64).min(1.0) as f32
        };
        Self {
            state,
            done,
            total,
            fraction,
        }
    }
}

fn waiting(d: &DimensionCoverage) -> bool {
    d.gaps.iter().any(|(g, n)| *g == Gap::Waiting && *n > 0)
}

pub fn progress_of(view: &CoverageView, model: crate::semantic::ModelStatus) -> Option<Progress> {
    use crate::semantic::ModelStatus;
    let find = |dim| view.dimensions.iter().find(|d| d.dimension == dim);
    if !view.inventory_done {
        let d = find(dimension::METADATA)?;
        return Some(Progress::of(
            ProgressState::Previews,
            (d.done + d.excluded) as u64,
            d.total as u64,
        ));
    }
    if let Some(d) = find(dimension::BODY).filter(|d| d.total > 0 && waiting(d)) {
        let stuck = d
            .gaps
            .iter()
            .any(|(g, n)| matches!(g, Gap::Locked | Gap::Failed) && *n > 0);
        let state = if stuck {
            ProgressState::Attention
        } else {
            ProgressState::Reading
        };
        return Some(Progress::of(
            state,
            (d.done + d.excluded) as u64,
            d.total as u64,
        ));
    }
    match model {
        ModelStatus::Fetching { loaded, total } => {
            Some(Progress::of(ProgressState::Model, loaded, total))
        }
        ModelStatus::Missing => Some(Progress {
            state: ProgressState::Preparing,
            done: 0,
            total: 0,
            fraction: 1.0,
        }),
        ModelStatus::Ready => {
            let d = find(dimension::SEMANTIC).filter(|d| d.total > 0 && waiting(d))?;
            Some(Progress::of(
                ProgressState::Meaning,
                (d.done + d.excluded) as u64,
                d.total as u64,
            ))
        }
        _ => None,
    }
}

pub fn progress(core: &Core, account_id: &str) -> Result<Option<Progress>, String> {
    crate::search_index::ensure(core, account_id).map_err(|e| format!("{e:?}"))?;
    let inventory_done = !core
        .search()
        .listing
        .lock()
        .expect("listing")
        .contains(account_id);
    let scans = crate::ocr_text::enabled(core);
    let counts: Vec<_> = core
        .mirror()
        .with_conn(account_id, |conn| {
            thelemail_search::attachments::coverage_counts(conn).map_err(|e| e.to_string())
        })?
        .into_iter()
        .filter(|(d, _, _)| scans || *d != dimension::OCR)
        .collect();
    let model = if crate::semantic::enabled(core) {
        core.search().semantic().status()
    } else {
        crate::semantic::ModelStatus::Off
    };
    Ok(progress_of(&coverage_of(&counts, inventory_done), model))
}

pub fn worst(view: &CoverageView) -> Option<&DimensionCoverage> {
    let mut pick: Option<&DimensionCoverage> = None;
    for d in view
        .dimensions
        .iter()
        .filter(|d| SHOWN_DIMENSIONS.contains(&d.dimension))
    {
        if d.missing() > 0 && pick.is_none_or(|p| d.missing() > p.missing()) {
            pick = Some(d);
        }
    }
    pick
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchState {
    pub parsed: Option<ParsedQuery>,
    pub error: Option<QueryError>,
    pub failed: bool,
    pub matches: i64,
    pub groups: i64,
    pub incomplete: i64,
    pub excluded: i64,
    pub coverage: Option<CoverageView>,
    pub suggestions: Vec<Suggestion>,
    pub resolved: Vec<Resolution>,
    pub similar: Option<Similar>,
    pub hits: HashMap<String, Arc<RowMatch>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    pub rows: Vec<(MailRow, Arc<RowMatch>)>,
    pub matches: i64,
    pub error: Option<QueryError>,
    pub completions: Completions,
}

#[derive(Debug, Clone, Copy)]
struct Paging {
    id: u64,
    loaded: usize,
    pages: usize,
}

impl Paging {
    fn more(&self) -> bool {
        self.loaded < self.pages
    }
}

#[derive(Debug, Clone, Copy)]
struct Pages {
    exact: Paging,
    similar: Option<Paging>,
}

impl Pages {
    fn more(&self) -> bool {
        self.exact.more() || self.similar.is_some_and(|s| s.more())
    }
}

type Sessions = HashMap<(String, String), Pages>;

#[derive(Default)]
pub struct Search {
    engines: Mutex<HashMap<String, Engine>>,
    sessions: Mutex<Sessions>,
    pub(crate) extracting: Mutex<std::collections::HashSet<String>>,
    pub(crate) reading: Mutex<std::collections::HashSet<String>>,
    pub(crate) heavy: tokio::sync::Mutex<()>,
    pub(crate) orphaned: Mutex<std::collections::HashSet<(String, String)>>,
    pub(crate) listing: Mutex<std::collections::HashSet<String>>,
    shares: crate::search_share::Shares,
    semantic: crate::semantic::Semantic,
}

impl Search {
    pub fn semantic(&self) -> &crate::semantic::Semantic {
        &self.semantic
    }

    pub(crate) fn shares(&self) -> &crate::search_share::Shares {
        &self.shares
    }

    pub fn forget(&self, account_id: &str) {
        self.engines
            .lock()
            .expect("search engines")
            .remove(account_id);
        self.sessions
            .lock()
            .expect("search sessions")
            .retain(|(account, _), _| account != account_id);
    }

    pub(crate) fn listing(&self, account_id: &str, on: bool) {
        let mut listing = self.listing.lock().expect("listing");
        if on {
            listing.insert(account_id.to_owned());
        } else {
            listing.remove(account_id);
        }
    }

    pub fn forget_all(&self) {
        self.engines.lock().expect("search engines").clear();
        self.sessions.lock().expect("search sessions").clear();
    }

    fn with_engine<T>(
        &self,
        core: &Core,
        account_id: &str,
        f: impl FnOnce(&mut Engine, &rusqlite::Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        crate::search_index::ensure(core, account_id).map_err(|e| format!("{e:?}"))?;
        let mut engines = self.engines.lock().expect("search engines");
        let engine = engines.entry(account_id.to_owned()).or_default();
        core.mirror().with_conn(account_id, |conn| f(engine, conn))
    }
}

pub fn snapshot() -> QuerySnapshot {
    let zone = jiff::tz::TimeZone::system();
    QuerySnapshot {
        now: jiff::Timestamp::now().as_millisecond(),
        time_zone: zone.iana_name().unwrap_or("UTC").to_owned(),
    }
}

pub fn parse(text: &str) -> Result<ParsedQuery, QueryError> {
    parse_query(text, &snapshot())
}

pub fn context(core: &Core, account_id: &str) -> QueryContext {
    let identities = core
        .addresses()
        .get(account_id)
        .data()
        .map(|list| list.iter().map(|a| a.email.clone()).collect())
        .unwrap_or_default();
    let mut folders = Vec::new();
    for entry in core
        .collections()
        .entries(account_id, CollectionKind::Folder)
        .unwrap_or_default()
    {
        if entry.node.sealed {
            continue;
        }
        folders.push(Folder {
            id: entry.node.id.clone(),
            path: entry.path.clone(),
        });
        if entry.path != entry.node.name {
            folders.push(Folder {
                id: entry.node.id.clone(),
                path: entry.node.name.clone(),
            });
        }
    }
    let mut labels = Vec::new();
    for entry in core
        .collections()
        .entries(account_id, CollectionKind::Label)
        .unwrap_or_default()
    {
        if entry.node.sealed {
            continue;
        }
        labels.push(Label {
            id: entry.node.id.clone(),
            name: entry.path.clone(),
        });
        if entry.path != entry.node.name {
            labels.push(Label {
                id: entry.node.id.clone(),
                name: entry.node.name.clone(),
            });
        }
    }
    QueryContext {
        identities,
        folders,
        labels,
        attachment_text: true,
        exact_folders: false,
    }
}

fn row_match(row: &ResultRow) -> RowMatch {
    let subject_spans = if row.subject.is_some() {
        row.subject_spans.clone()
    } else {
        Vec::new()
    };
    let passage = row
        .passage
        .as_ref()
        .filter(|_| matches!(row.channel, Some(Channel::Meaning | Channel::Both)));
    if let Some(p) = passage {
        let filename = row
            .excerpt
            .as_ref()
            .filter(|e| p.attachment_id.is_some() && e.attachment_id == p.attachment_id)
            .and(row.filename.clone());
        return RowMatch {
            matches: row.group.matches,
            exact: row.group.exact,
            subject_spans,
            excerpt: Some(Excerpt {
                text: p.text.clone(),
                spans: Vec::new(),
                field: Some(p.field),
                attachment_id: p.attachment_id.clone(),
                locator: None,
                place: p.place.clone(),
                clipped_start: false,
                clipped_end: false,
            }),
            filename,
            ocr_low: row.ocr_low,
            fields: vec![p.field],
            channel: row.channel,
        };
    }
    RowMatch {
        matches: row.group.matches,
        exact: row.group.exact,
        subject_spans,
        excerpt: row.excerpt.clone(),
        filename: row.filename.clone(),
        ocr_low: row.ocr_low,
        fields: row.fields.clone(),
        channel: row.channel,
    }
}

fn query_vector(core: &Core, parsed: &ParsedQuery) -> Option<Result<[f32; DIMENSIONS], Failure>> {
    if parsed.eligibility == Eligibility::Words || !crate::semantic::enabled(core) {
        return None;
    }
    let text = meaning_split(parsed.root.as_ref())?.text;
    Some(core.search().semantic().query(&text))
}

fn similar_status(failure: Failure) -> SimilarStatus {
    match failure {
        Failure::Assets => SimilarStatus::Preparing,
        Failure::TooLong => SimilarStatus::TooLong,
        Failure::Memory | Failure::Runtime => SimilarStatus::Unavailable(failure),
        Failure::TooMany | Failure::Invalid => SimilarStatus::Failed,
    }
}

fn similar_run(
    engine: &mut Engine,
    conn: &rusqlite::Connection,
    parsed: &ParsedQuery,
    ctx: &QueryContext,
    exact: (u64, i64),
    vector: Option<Result<[f32; DIMENSIONS], Failure>>,
) -> Option<(Similar, Option<Paging>)> {
    let vector = vector?;
    if !related_allowed(parsed.eligibility, exact.1) {
        return None;
    }
    let main = exact.1 == 0;
    let vector = match vector {
        Ok(v) => v,
        Err(failure) => return Some((Similar::status(similar_status(failure), main), None)),
    };
    let epoch = match thelemail_search::passages::scan_epoch(conn, crate::semantic::model_id()) {
        Ok(Some(epoch)) => epoch,
        Ok(None) => return Some((Similar::status(SimilarStatus::Preparing, main), None)),
        Err(_) => return Some((Similar::status(SimilarStatus::Failed, main), None)),
    };
    let options = MeaningOptions {
        group: Grouping::Thread,
        exclude: Some(exact.0),
        vector: &vector,
        epoch,
        capacity: MATRIX_CAPACITY,
    };
    match engine.meaning(conn, parsed, ctx, options) {
        Ok(summary) => Some((
            Similar {
                status: SimilarStatus::Ready,
                main,
                groups: summary.groups,
                incomplete: summary.incomplete,
                capped: summary.capped,
                rebuilding: summary.rebuilding,
            },
            Some(Paging {
                id: summary.id,
                loaded: 0,
                pages: summary.pages,
            }),
        )),
        Err(MeaningError::Words | MeaningError::Query(_)) => None,
        Err(MeaningError::Stale | MeaningError::Sql(_)) => {
            Some((Similar::status(SimilarStatus::Failed, main), None))
        }
    }
}

fn next_rows(
    engine: &mut Engine,
    conn: &rusqlite::Connection,
    pages: &mut Pages,
) -> Result<Vec<ResultRow>, PageError> {
    let mut rows = Vec::new();
    if pages.exact.more() {
        rows = engine.page(conn, pages.exact.id, pages.exact.loaded)?;
        pages.exact.loaded += 1;
        if pages.exact.more() {
            return Ok(rows);
        }
    }
    if let Some(similar) = pages.similar.as_mut()
        && similar.more()
    {
        rows.extend(engine.page(conn, similar.id, similar.loaded)?);
        similar.loaded += 1;
    }
    Ok(rows)
}

fn mail_rows(
    conn: &rusqlite::Connection,
    results: &[ResultRow],
) -> Result<Vec<(MailRow, Arc<RowMatch>)>, String> {
    let ids: Vec<String> = results
        .iter()
        .map(|r| r.group.best.source_id.clone())
        .collect();
    let found = thelemail_store::view::rows_by_ids(conn, &ids).map_err(|e| e.to_string())?;
    let mut by_id: HashMap<String, MailRow> = found
        .into_iter()
        .map(MailRow::from_mirror)
        .map(|r| (r.id.clone(), r))
        .collect();
    Ok(results
        .iter()
        .filter_map(|r| {
            by_id
                .remove(&r.group.best.source_id)
                .map(|row| (row, Arc::new(row_match(r))))
        })
        .collect())
}

fn options(spec_relevance: bool, sort: crate::api::messages::Sort) -> QueryOptions {
    let sort = if spec_relevance {
        Sort::Relevance
    } else if sort == crate::api::messages::Sort::Oldest {
        Sort::Oldest
    } else {
        Sort::Newest
    };
    QueryOptions::new(sort, Grouping::Thread)
}

pub fn preview(core: &Core, account_id: &str, text: &str) -> Result<Preview, String> {
    let ctx = context(core, account_id);
    let last = text.split_whitespace().last().unwrap_or("");
    let parsed = parse(text);
    let vector = parsed
        .as_ref()
        .ok()
        .and_then(|query| query_vector(core, query));
    core.search().with_engine(core, account_id, |engine, conn| {
        let completions = if !last.is_empty() && !last.contains(':') {
            engine.complete(conn, last).unwrap_or_default()
        } else {
            Completions::default()
        };
        let query = match parsed {
            Ok(query) => query,
            Err(error) => {
                return Ok(Preview {
                    completions,
                    error: Some(error),
                    ..Preview::default()
                });
            }
        };
        let summary = match engine.run(
            conn,
            &query,
            &ctx,
            QueryOptions::new(Sort::Relevance, Grouping::Thread),
        ) {
            Ok(summary) => summary,
            Err(RunError::Query(error)) => {
                return Ok(Preview {
                    completions,
                    error: Some(error),
                    ..Preview::default()
                });
            }
            Err(RunError::Sql(err)) => return Err(err.to_string()),
        };
        let mut top = engine
            .top(conn, summary.id, PREVIEW_ROWS)
            .unwrap_or_default();
        if top.len() < PREVIEW_ROWS
            && let Some((_, Some(similar))) = similar_run(
                engine,
                conn,
                &query,
                &ctx,
                (summary.id, summary.matches),
                vector,
            )
        {
            top.extend(
                engine
                    .top(conn, similar.id, PREVIEW_ROWS - top.len())
                    .unwrap_or_default(),
            );
            engine.close(conn, similar.id);
        }
        engine.close(conn, summary.id);
        let rows = mail_rows(conn, &top)?;
        Ok(Preview {
            rows,
            matches: summary.matches,
            error: None,
            completions,
        })
    })
}

pub(crate) enum Outcome {
    Rows {
        rows: Vec<(MailRow, Arc<RowMatch>)>,
        more: bool,
        state: Option<Box<SearchState>>,
    },
    Invalid(QueryError, ParsedQuery),
    Rejected(QueryError),
    Restart,
}

pub(crate) fn first_page(
    core: &Core,
    account_id: &str,
    key: &str,
    query: &ViewQuery,
) -> Result<Outcome, String> {
    let Some(spec) = &query.search else {
        return Ok(Outcome::Rows {
            rows: Vec::new(),
            more: false,
            state: None,
        });
    };
    let parsed = match parse(&spec.text) {
        Ok(parsed) => parsed,
        Err(error) => return Ok(Outcome::Rejected(error)),
    };
    let ctx = context(core, account_id);
    let search = core.search();
    let meaning = crate::semantic::enabled(core);
    let scans = crate::ocr_text::enabled(core);
    let vector = query_vector(core, &parsed);
    let inventory_done = !search.listing.lock().expect("listing").contains(account_id);
    let previous = search
        .sessions
        .lock()
        .expect("search sessions")
        .remove(&(account_id.to_owned(), key.to_owned()));
    search.with_engine(core, account_id, |engine, conn| {
        if let Some(previous) = previous {
            engine.close(conn, previous.exact.id);
            if let Some(similar) = previous.similar {
                engine.close(conn, similar.id);
            }
        }
        let summary = match engine.run(conn, &parsed, &ctx, options(spec.relevance, query.sort)) {
            Ok(summary) => summary,
            Err(RunError::Query(error)) => return Ok(Outcome::Invalid(error, parsed)),
            Err(RunError::Sql(err)) => return Err(err.to_string()),
        };
        let similar = similar_run(
            engine,
            conn,
            &parsed,
            &ctx,
            (summary.id, summary.matches),
            vector,
        );
        let mut pages = Pages {
            exact: Paging {
                id: summary.id,
                loaded: 0,
                pages: summary.pages,
            },
            similar: similar.as_ref().and_then(|(_, p)| *p),
        };
        let page = next_rows(engine, conn, &mut pages).map_err(|e| format!("{e:?}"))?;
        let rows = mail_rows(conn, &page)?;
        search
            .sessions
            .lock()
            .expect("search sessions")
            .insert((account_id.to_owned(), key.to_owned()), pages);
        let state = SearchState {
            parsed: Some(parsed),
            error: None,
            failed: false,
            matches: summary.matches,
            groups: summary.groups,
            incomplete: summary.incomplete,
            excluded: summary.excluded,
            coverage: thelemail_search::attachments::coverage_counts(conn)
                .ok()
                .map(|counts| {
                    let counts: Vec<_> = counts
                        .into_iter()
                        .filter(|(d, _, _)| meaning || *d != dimension::SEMANTIC)
                        .filter(|(d, _, _)| scans || *d != dimension::OCR)
                        .collect();
                    coverage_of(&counts, inventory_done)
                }),
            suggestions: summary.suggestions,
            resolved: summary.resolved,
            similar: similar.map(|(s, _)| s),
            hits: HashMap::new(),
        };
        Ok(Outcome::Rows {
            rows,
            more: pages.more(),
            state: Some(Box::new(state)),
        })
    })
}

pub(crate) fn next_page(core: &Core, account_id: &str, key: &str) -> Result<Outcome, String> {
    let search = core.search();
    let session_key = (account_id.to_owned(), key.to_owned());
    let Some(mut pages) = search
        .sessions
        .lock()
        .expect("search sessions")
        .get(&session_key)
        .copied()
    else {
        return Ok(Outcome::Restart);
    };
    if !pages.more() {
        return Ok(Outcome::Rows {
            rows: Vec::new(),
            more: false,
            state: None,
        });
    }
    search.with_engine(core, account_id, |engine, conn| {
        match next_rows(engine, conn, &mut pages) {
            Ok(page) => {
                let rows = mail_rows(conn, &page)?;
                search
                    .sessions
                    .lock()
                    .expect("search sessions")
                    .insert(session_key.clone(), pages);
                Ok(Outcome::Rows {
                    rows,
                    more: pages.more(),
                    state: None,
                })
            }
            Err(PageError::Invalidated | PageError::Closed) => Ok(Outcome::Restart),
        }
    })
}

pub fn history(core: &Core, account_id: &str) -> Result<Vec<String>, String> {
    if !core.settings().current().recent_searches {
        return Ok(Vec::new());
    }
    let now = jiff::Timestamp::now().as_millisecond();
    crate::search_index::ensure(core, account_id).map_err(|e| format!("{e:?}"))?;
    core.mirror().with_conn(account_id, |conn| {
        thelemail_search::history::list(conn, now).map_err(|e| e.to_string())
    })
}

pub fn remember(core: &Core, account_id: &str, text: &str) -> Result<(), String> {
    if !core.settings().current().recent_searches {
        return Ok(());
    }
    let now = jiff::Timestamp::now().as_millisecond();
    crate::search_index::ensure(core, account_id).map_err(|e| format!("{e:?}"))?;
    core.mirror().with_conn(account_id, |conn| {
        thelemail_search::history::add(conn, text, now).map_err(|e| e.to_string())
    })
}

pub fn set_recent_searches(core: &Core, on: bool) {
    if core.settings().edit(|s| s.recent_searches = on)
        && let Err(err) = core.settings().save()
    {
        tracing::warn!("settings: saving failed: {err}");
    }
    if on {
        return;
    }
    for account in core.accounts().list() {
        if !crate::search_index::attached(core, &account.account_id) {
            continue;
        }
        let cleared = core.mirror().with_conn(&account.account_id, |conn| {
            thelemail_search::history::clear(conn).map_err(|e| e.to_string())
        });
        if let Err(err) = cleared {
            tracing::warn!("search: clearing recent searches failed: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_counts_roll_up_into_dimensions_and_gaps() {
        let view = coverage_of(
            &[
                (dimension::METADATA, coverage::COMPLETE, 10),
                (dimension::BODY, coverage::COMPLETE, 7),
                (dimension::BODY, coverage::PENDING, 2),
                (dimension::BODY, coverage::PROCESSING, 1),
                (dimension::ATTACHMENT_TEXT, coverage::PASSWORD_REQUIRED, 1),
                (dimension::ATTACHMENT_TEXT, coverage::DELETED, 4),
                (dimension::ATTACHMENT_TEXT, coverage::EXCLUDED_BY_USER, 2),
            ],
            true,
        );
        assert!(!view.complete);
        let body = &view.dimensions[1];
        assert_eq!((body.total, body.done), (10, 7));
        assert_eq!(body.gaps, [(Gap::Waiting, 3)]);
        let text = &view.dimensions[2];
        assert_eq!((text.total, text.excluded, text.missing()), (3, 2, 1));
        assert_eq!(text.gaps, [(Gap::Password, 1)]);
        assert_eq!(worst(&view).map(|d| d.dimension), Some(dimension::BODY));
    }

    #[test]
    fn progress_follows_listing_then_bodies_then_meaning() {
        use crate::semantic::ModelStatus;
        let listing = coverage_of(&[(dimension::METADATA, coverage::COMPLETE, 40)], false);
        let p = progress_of(&listing, ModelStatus::Ready).unwrap();
        assert_eq!(
            (p.state, p.done, p.total),
            (ProgressState::Previews, 40, 40)
        );

        let bodies = coverage_of(
            &[
                (dimension::METADATA, coverage::COMPLETE, 10),
                (dimension::BODY, coverage::COMPLETE, 4),
                (dimension::BODY, coverage::PENDING, 6),
                (dimension::SEMANTIC, coverage::PENDING, 10),
            ],
            true,
        );
        let p = progress_of(&bodies, ModelStatus::Ready).unwrap();
        assert_eq!((p.state, p.done, p.total), (ProgressState::Reading, 4, 10));
        assert!((p.fraction - 0.4).abs() < 1e-6);

        let meaning = coverage_of(
            &[
                (dimension::BODY, coverage::COMPLETE, 10),
                (dimension::SEMANTIC, coverage::COMPLETE, 3),
                (dimension::SEMANTIC, coverage::PENDING, 7),
            ],
            true,
        );
        let p = progress_of(&meaning, ModelStatus::Ready).unwrap();
        assert_eq!((p.state, p.done, p.total), (ProgressState::Meaning, 3, 10));
        let p = progress_of(
            &meaning,
            ModelStatus::Fetching {
                loaded: 30,
                total: 120,
            },
        )
        .unwrap();
        assert_eq!((p.state, p.done, p.total), (ProgressState::Model, 30, 120));
        assert_eq!(
            progress_of(&meaning, ModelStatus::Missing).map(|p| p.state),
            Some(ProgressState::Preparing)
        );
        assert_eq!(progress_of(&meaning, ModelStatus::Off), None);
    }

    #[test]
    fn progress_flags_stuck_bodies_and_ends_when_done() {
        use crate::semantic::ModelStatus;
        let stuck = coverage_of(
            &[
                (dimension::BODY, coverage::PENDING, 2),
                (dimension::BODY, coverage::LOCKED, 1),
            ],
            true,
        );
        assert_eq!(
            progress_of(&stuck, ModelStatus::Ready).map(|p| p.state),
            Some(ProgressState::Attention)
        );
        let done = coverage_of(
            &[
                (dimension::BODY, coverage::COMPLETE, 5),
                (dimension::SEMANTIC, coverage::COMPLETE, 4),
                (dimension::SEMANTIC, coverage::FAILED, 1),
            ],
            true,
        );
        assert_eq!(progress_of(&done, ModelStatus::Ready), None);
    }

    #[test]
    fn coverage_is_complete_only_once_listing_is_done() {
        let counts = [(dimension::METADATA, coverage::COMPLETE, 3)];
        assert!(coverage_of(&counts, true).complete);
        assert!(!coverage_of(&counts, false).complete);
        assert_eq!(worst(&coverage_of(&counts, true)), None);
    }

    #[test]
    fn one_word_gets_similar_mail_only_without_exact_matches() {
        assert!(related_allowed(Eligibility::Meaning, 0));
        assert!(!related_allowed(Eligibility::Meaning, 2));
        assert!(related_allowed(Eligibility::Related, 2));
        assert!(!related_allowed(Eligibility::Words, 0));
    }

    #[test]
    fn similar_pages_follow_the_last_exact_page() {
        let mut pages = Pages {
            exact: Paging {
                id: 1,
                loaded: 0,
                pages: 2,
            },
            similar: Some(Paging {
                id: 2,
                loaded: 0,
                pages: 1,
            }),
        };
        assert!(pages.more());
        pages.exact.loaded = 2;
        assert!(pages.more());
        pages.similar = pages.similar.map(|s| Paging { loaded: 1, ..s });
        assert!(!pages.more());
    }
}
