use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::actions::MoveTarget;
use super::query::ViewQuery;
use super::refresh_loaded;
use crate::Core;
use crate::api::ApiError;
use crate::api::messages::{self, BatchOutcome, Destination, MailSelector, SelectionCount};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Move(MoveTarget),
    Labels {
        add: Vec<String>,
        remove: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobEnd {
    Done,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobReport {
    pub end: JobEnd,
    pub step: usize,
    pub done: u64,
    pub total: u64,
    pub retry: Vec<String>,
    pub limited: usize,
}

pub async fn count(
    core: &Arc<Core>,
    account_id: &str,
    query: &ViewQuery,
) -> Result<Option<SelectionCount>, ApiError> {
    let Some(selector) = query.selector() else {
        return Ok(None);
    };
    messages::selection_count(core.api(), account_id, &selector)
        .await
        .map(Some)
}

pub fn frozen(query: &ViewQuery, count: &SelectionCount) -> Option<MailSelector> {
    let mut selector = query.selector()?;
    selector.as_of = Some(count.as_of.clone());
    Some(selector)
}

async fn page(
    core: &Arc<Core>,
    account_id: &str,
    selector: &MailSelector,
    step: &Step,
    cursor: Option<&str>,
) -> Result<messages::SelectionProgress, ApiError> {
    match step {
        Step::Move(target) => {
            let (destination, folder_id) = match target {
                MoveTarget::Inbox => (Destination::Inbox, None),
                MoveTarget::Archive => (Destination::Archive, None),
                MoveTarget::Folder(id) => (Destination::Folder, Some(id.as_str())),
            };
            messages::selection_move(
                core.api(),
                account_id,
                selector,
                cursor,
                destination,
                folder_id,
            )
            .await
        }
        Step::Labels { add, remove } => {
            messages::selection_labels(core.api(), account_id, selector, cursor, add, remove).await
        }
    }
}

pub async fn run(
    core: &Arc<Core>,
    account_id: &str,
    selector: &MailSelector,
    steps: &[Step],
    total: u64,
    stop: &AtomicBool,
    progress: impl Fn(usize, u64),
) -> JobReport {
    let mut failures: BTreeMap<String, BatchOutcome> = BTreeMap::new();
    let mut end = JobEnd::Done;
    let mut at = 0;
    let mut done = 0;
    for (index, step) in steps.iter().enumerate() {
        at = index;
        done = 0;
        progress(index, done);
        let mut cursor: Option<String> = None;
        loop {
            match page(core, account_id, selector, step, cursor.as_deref()).await {
                Ok(page) => {
                    for failure in page.failures {
                        failures.insert(failure.message_id, failure.outcome);
                    }
                    done = (done + page.units).min(total);
                    progress(index, done);
                    cursor = page.next_cursor;
                }
                Err(_) => {
                    end = JobEnd::Failed;
                    break;
                }
            }
            if cursor.is_none() || stop.load(Ordering::Acquire) {
                break;
            }
        }
        if end == JobEnd::Failed {
            break;
        }
        if cursor.is_some() {
            end = JobEnd::Stopped;
            break;
        }
    }
    refresh_loaded(core, account_id).await;
    crate::counts::refresh(core, account_id);
    let limited = failures
        .values()
        .filter(|o| **o == BatchOutcome::TooManyLabels)
        .count();
    let retry = failures
        .into_iter()
        .filter(|(_, o)| *o != BatchOutcome::TooManyLabels)
        .map(|(id, _)| id)
        .collect();
    JobReport {
        end,
        step: at,
        done,
        total,
        retry,
        limited,
    }
}
