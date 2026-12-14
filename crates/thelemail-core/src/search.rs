use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use thelemail_search::compile::{Folder, Grouping, Label, QueryContext, Resolution, Sort};
use thelemail_search::engine::{
    Completions, Engine, PageError, QueryOptions, ResultRow, RunError, Suggestion,
};
use thelemail_search::excerpt::{Excerpt, Span};
use thelemail_search::query::{ParsedQuery, QueryError, QuerySnapshot, parse_query};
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
    pub fields: Vec<i64>,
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

pub const SHOWN_DIMENSIONS: [i64; 4] = [
    dimension::METADATA,
    dimension::BODY,
    dimension::ATTACHMENT_METADATA,
    dimension::ATTACHMENT_TEXT,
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
    pub hits: HashMap<String, Arc<RowMatch>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    pub rows: Vec<(MailRow, Arc<RowMatch>)>,
    pub matches: i64,
    pub error: Option<QueryError>,
    pub completions: Completions,
}

type Sessions = HashMap<(String, String), (u64, usize, usize)>;

#[derive(Default)]
pub struct Search {
    engines: Mutex<HashMap<String, Engine>>,
    sessions: Mutex<Sessions>,
    pub(crate) extracting: Mutex<std::collections::HashSet<String>>,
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
    RowMatch {
        matches: row.group.matches,
        exact: row.group.exact,
        subject_spans: if row.subject.is_some() {
            row.subject_spans.clone()
        } else {
            Vec::new()
        },
        excerpt: row.excerpt.clone(),
        filename: row.filename.clone(),
        fields: row.fields.clone(),
    }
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
        let top = engine.top(conn, summary.id, PREVIEW_ROWS);
        engine.close(conn, summary.id);
        let rows = mail_rows(conn, &top.unwrap_or_default())?;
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
        state: Option<SearchState>,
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
    let inventory_done = !search.listing.lock().expect("listing").contains(account_id);
    let previous = search
        .sessions
        .lock()
        .expect("search sessions")
        .remove(&(account_id.to_owned(), key.to_owned()));
    search.with_engine(core, account_id, |engine, conn| {
        if let Some((id, _, _)) = previous {
            engine.close(conn, id);
        }
        let summary = match engine.run(conn, &parsed, &ctx, options(spec.relevance, query.sort)) {
            Ok(summary) => summary,
            Err(RunError::Query(error)) => return Ok(Outcome::Invalid(error, parsed)),
            Err(RunError::Sql(err)) => return Err(err.to_string()),
        };
        let page = if summary.pages > 0 {
            engine
                .page(conn, summary.id, 0)
                .map_err(|e| format!("{e:?}"))?
        } else {
            Vec::new()
        };
        let rows = mail_rows(conn, &page)?;
        search.sessions.lock().expect("search sessions").insert(
            (account_id.to_owned(), key.to_owned()),
            (summary.id, 1, summary.pages),
        );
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
                .map(|counts| coverage_of(&counts, inventory_done)),
            suggestions: summary.suggestions,
            resolved: summary.resolved,
            hits: HashMap::new(),
        };
        Ok(Outcome::Rows {
            rows,
            more: summary.pages > 1,
            state: Some(state),
        })
    })
}

pub(crate) fn next_page(core: &Core, account_id: &str, key: &str) -> Result<Outcome, String> {
    let search = core.search();
    let session_key = (account_id.to_owned(), key.to_owned());
    let Some((id, loaded, pages)) = search
        .sessions
        .lock()
        .expect("search sessions")
        .get(&session_key)
        .copied()
    else {
        return Ok(Outcome::Restart);
    };
    if loaded >= pages {
        return Ok(Outcome::Rows {
            rows: Vec::new(),
            more: false,
            state: None,
        });
    }
    search.with_engine(core, account_id, |engine, conn| {
        match engine.page(conn, id, loaded) {
            Ok(page) => {
                let rows = mail_rows(conn, &page)?;
                search
                    .sessions
                    .lock()
                    .expect("search sessions")
                    .insert(session_key.clone(), (id, loaded + 1, pages));
                Ok(Outcome::Rows {
                    rows,
                    more: loaded + 1 < pages,
                    state: None,
                })
            }
            Err(PageError::Invalidated | PageError::Closed) => Ok(Outcome::Restart),
        }
    })
}

pub fn history(core: &Core, account_id: &str) -> Result<Vec<String>, String> {
    let now = jiff::Timestamp::now().as_millisecond();
    crate::search_index::ensure(core, account_id).map_err(|e| format!("{e:?}"))?;
    core.mirror().with_conn(account_id, |conn| {
        thelemail_search::history::list(conn, now).map_err(|e| e.to_string())
    })
}

pub fn remember(core: &Core, account_id: &str, text: &str) -> Result<(), String> {
    let now = jiff::Timestamp::now().as_millisecond();
    crate::search_index::ensure(core, account_id).map_err(|e| format!("{e:?}"))?;
    core.mirror().with_conn(account_id, |conn| {
        thelemail_search::history::add(conn, text, now).map_err(|e| e.to_string())
    })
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
    fn coverage_is_complete_only_once_listing_is_done() {
        let counts = [(dimension::METADATA, coverage::COMPLETE, 3)];
        assert!(coverage_of(&counts, true).complete);
        assert!(!coverage_of(&counts, false).complete);
        assert_eq!(worst(&coverage_of(&counts, true)), None);
    }
}
