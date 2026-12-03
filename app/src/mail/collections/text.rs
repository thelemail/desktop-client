use thelemail_core::api::collections::CollectionKind;
use thelemail_core::collections::ops::CollectionError;
use thelemail_core::collections::rules::{
    MAX_COLLECTION_DEPTH, MAX_COLLECTION_NAME, MoveProblem, NameProblem,
};
use thelemail_core::collections::seal::OwnKeyBlock;
use thelemail_i18n::m;
use thelemail_ui::choice::Swatch;

pub const COLORS: [&str; 6] = ["pine", "brass", "info", "warning", "danger", "ink"];

pub fn color_name(key: &str) -> &'static str {
    match key {
        "pine" => m::mail_collection_color_green(),
        "brass" => m::mail_collection_color_gold(),
        "info" => m::mail_collection_color_blue(),
        "warning" => m::mail_collection_color_orange(),
        "danger" => m::mail_collection_color_red(),
        _ => m::mail_collection_color_gray(),
    }
}

pub fn allows_none(kind: &CollectionKind) -> bool {
    *kind != CollectionKind::Label
}

pub fn swatches(kind: &CollectionKind) -> Vec<Swatch> {
    let none = allows_none(kind).then(|| Swatch::new(None::<&str>, m::mail_collection_no_color()));
    none.into_iter()
        .chain(
            COLORS
                .iter()
                .map(|key| Swatch::new(Some(*key), color_name(key))),
        )
        .collect()
}

pub fn shown_color(kind: &CollectionKind, color: Option<&str>) -> Option<String> {
    match color {
        Some(key) if COLORS.contains(&key) => Some(key.to_owned()),
        _ if allows_none(kind) => None,
        _ => Some(COLORS[0].to_owned()),
    }
}

fn folder(kind: &CollectionKind) -> bool {
    *kind != CollectionKind::Label
}

pub fn name_text(kind: &CollectionKind, problem: NameProblem) -> String {
    match problem {
        NameProblem::Empty => m::mail_collection_name_empty().to_owned(),
        NameProblem::TooLong => m::mail_collection_name_too_long(MAX_COLLECTION_NAME),
        NameProblem::Slash => m::mail_collection_name_slash().to_owned(),
        NameProblem::Duplicate if folder(kind) => m::mail_collection_name_taken_folder().to_owned(),
        NameProblem::Duplicate => m::mail_collection_name_taken_label().to_owned(),
    }
}

pub fn move_text(kind: &CollectionKind, problem: MoveProblem) -> String {
    match problem {
        MoveProblem::Inside if folder(kind) => m::mail_collection_move_inside_folder().to_owned(),
        MoveProblem::Inside => m::mail_collection_move_inside_label().to_owned(),
        MoveProblem::Missing => m::mail_collection_move_missing().to_owned(),
        MoveProblem::TooDeep => m::mail_collection_move_too_deep(MAX_COLLECTION_DEPTH),
        MoveProblem::Duplicate => name_text(kind, NameProblem::Duplicate),
    }
}

pub fn error_text(err: &CollectionError, kind: &CollectionKind, fallback: &str) -> String {
    match err {
        CollectionError::Name(problem) => name_text(kind, *problem),
        CollectionError::Move(problem) => move_text(kind, *problem),
        CollectionError::HasChildren if folder(kind) => {
            m::mail_collection_delete_has_subfolders().to_owned()
        }
        CollectionError::HasChildren => m::mail_collection_delete_has_sublabels().to_owned(),
        CollectionError::Limit => m::mail_collection_limit().to_owned(),
        CollectionError::ChangedElsewhere => m::mail_collection_changed_elsewhere().to_owned(),
        CollectionError::Locked => m::mail_collection_unlock_required().to_owned(),
        CollectionError::Unconfirmed(OwnKeyBlock::Unverified) => {
            m::account_key_unverified().to_owned()
        }
        CollectionError::Unconfirmed(OwnKeyBlock::Unreachable) => {
            m::account_key_unchecked().to_owned()
        }
        CollectionError::Unavailable | CollectionError::Sealing | CollectionError::Api(_) => {
            fallback.to_owned()
        }
    }
}
