use thelemail_store::view::{MirrorView, ViewScope};

use super::row::{Direction, MailRow};
use crate::api::messages::{Destination, ListParams, MailSelector, Sort};

pub const PAGE_SIZE: usize = 50;
pub const MAX_LABEL_FILTERS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemFolder {
    Inbox,
    Starred,
    Sent,
    Drafts,
    Scheduled,
    Snoozed,
    Archive,
    Spam,
    Trash,
}

impl SystemFolder {
    pub const ALL: [Self; 9] = [
        Self::Inbox,
        Self::Starred,
        Self::Sent,
        Self::Drafts,
        Self::Scheduled,
        Self::Snoozed,
        Self::Archive,
        Self::Spam,
        Self::Trash,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Starred => "starred",
            Self::Sent => "sent",
            Self::Drafts => "drafts",
            Self::Scheduled => "scheduled",
            Self::Snoozed => "snoozed",
            Self::Archive => "archive",
            Self::Spam => "spam",
            Self::Trash => "trash",
        }
    }

    pub fn parse(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.slug() == slug)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MailFolder {
    System(SystemFolder),
    Folder(String),
    Label(String),
}

impl MailFolder {
    pub const INBOX: Self = Self::System(SystemFolder::Inbox);

    pub fn segment(&self) -> String {
        match self {
            Self::System(f) => f.slug().to_owned(),
            Self::Folder(id) => format!("f-{id}"),
            Self::Label(id) => format!("l-{id}"),
        }
    }

    pub fn parse(segment: &str) -> Option<Self> {
        if let Some(f) = SystemFolder::parse(segment) {
            return Some(Self::System(f));
        }
        if let Some(id) = segment.strip_prefix("f-").and_then(collection_id) {
            return Some(Self::Folder(id));
        }
        segment
            .strip_prefix("l-")
            .and_then(collection_id)
            .map(Self::Label)
    }

    pub fn from_server(mailbox_state: &str, direction: Direction, folder_id: Option<&str>) -> Self {
        match (mailbox_state, folder_id) {
            ("folder", Some(id)) if !id.is_empty() => Self::Folder(id.to_owned()),
            ("archive", _) => Self::System(SystemFolder::Archive),
            ("trash", _) => Self::System(SystemFolder::Trash),
            ("spam", _) => Self::System(SystemFolder::Spam),
            ("snoozed", _) => Self::System(SystemFolder::Snoozed),
            _ if direction == Direction::Sent => Self::System(SystemFolder::Sent),
            _ => Self::INBOX,
        }
    }

    pub fn is(&self, folder: SystemFolder) -> bool {
        *self == Self::System(folder)
    }
}

pub fn collection_id(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    crate::ids::account_id(&lower).ok().map(str::to_owned)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SearchSpec {
    pub text: String,
    pub relevance: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ViewQuery {
    pub folder: MailFolder,
    pub labels: Vec<String>,
    pub unread: bool,
    pub starred: bool,
    pub attach: bool,
    pub sort: Sort,
    pub direct: bool,
    pub search: Option<SearchSpec>,
}

impl Default for ViewQuery {
    fn default() -> Self {
        Self::of(MailFolder::INBOX)
    }
}

enum Fetch {
    Threads,
    Messages,
}

impl ViewQuery {
    pub fn of(folder: MailFolder) -> Self {
        Self {
            folder,
            labels: Vec::new(),
            unread: false,
            starred: false,
            attach: false,
            sort: Sort::Newest,
            direct: false,
            search: None,
        }
    }

    pub fn key(&self) -> String {
        let mut labels = self.labels.clone();
        labels.sort();
        [
            self.folder.segment(),
            self.sort.as_str().to_owned(),
            if self.unread { "1" } else { "0" }.to_owned(),
            if self.starred { "*" } else { "-" }.to_owned(),
            if self.attach { "1" } else { "0" }.to_owned(),
            if self.direct { "D" } else { "S" }.to_owned(),
            format!("L:{}", labels.join(",")),
        ]
        .join("|")
            + &self
                .search
                .as_ref()
                .map(|s| format!("|Q:{}:{}", if s.relevance { "r" } else { "d" }, s.text))
                .unwrap_or_default()
    }

    fn fetch(&self) -> Option<Fetch> {
        if self.search.is_some() {
            return Some(Fetch::Threads);
        }
        match self.folder {
            MailFolder::System(SystemFolder::Drafts | SystemFolder::Scheduled) => None,
            MailFolder::System(SystemFolder::Sent) => Some(Fetch::Messages),
            _ => Some(Fetch::Threads),
        }
    }

    pub fn is_served(&self) -> bool {
        self.fetch().is_some()
    }

    pub fn threaded(&self) -> bool {
        matches!(self.fetch(), Some(Fetch::Threads))
    }

    pub fn row_key<'a>(&self, row: &'a MailRow) -> &'a str {
        row.key(self.threaded())
    }

    pub fn is_search(&self) -> bool {
        self.search.is_some()
    }

    pub fn params(&self) -> Option<ListParams> {
        if self.search.is_some() {
            return None;
        }
        let mut params = ListParams {
            sort: self.sort,
            limit: PAGE_SIZE,
            ..ListParams::default()
        };
        match &self.folder {
            MailFolder::System(SystemFolder::Drafts | SystemFolder::Scheduled) => return None,
            MailFolder::System(SystemFolder::Sent) => {
                params.direction = Some("sent");
                params.mailbox = Some("inbox");
            }
            MailFolder::System(SystemFolder::Starred) => params.starred = true,
            MailFolder::System(folder) => params.mailbox = Some(folder.slug()),
            MailFolder::Folder(id) => params.folder_id = Some(id.clone()),
            MailFolder::Label(id) => params.label_ids = vec![id.clone()],
        }
        if self.unread {
            params.unread = true;
        }
        if self.starred {
            params.starred = true;
        }
        if self.attach {
            params.has_attachments = true;
        }
        if !self.labels.is_empty() && !matches!(self.folder, MailFolder::Label(_)) {
            params.label_ids = self.labels.clone();
        }
        params.direct = self.direct;
        Some(params)
    }

    pub fn selector(&self) -> Option<MailSelector> {
        if self.search.is_some()
            || !self.threaded()
            || matches!(
                self.folder,
                MailFolder::System(
                    SystemFolder::Trash | SystemFolder::Spam | SystemFolder::Snoozed
                )
            )
        {
            return None;
        }
        let params = self.params()?;
        Some(MailSelector {
            unit: "threads",
            mailbox: match params.mailbox {
                Some("inbox") => Some(Destination::Inbox),
                Some("archive") => Some(Destination::Archive),
                _ => None,
            },
            folder_id: params.folder_id,
            label_ids: params.label_ids,
            descendants: params.direct.then_some(false),
            starred: params.starred,
            unread: params.unread,
            has_attachments: params.has_attachments,
            as_of: None,
        })
    }

    fn expand(&self, id: &str, subtree: &dyn Fn(&str) -> Vec<String>) -> Vec<String> {
        if self.direct {
            vec![id.to_owned()]
        } else {
            subtree(id)
        }
    }

    pub fn matches(&self, row: &MailRow, subtree: &dyn Fn(&str) -> Vec<String>) -> bool {
        if self.search.is_some() {
            return true;
        }
        let in_folder = match &self.folder {
            MailFolder::System(SystemFolder::Starred) => {
                row.starred
                    && !row.folder.is(SystemFolder::Trash)
                    && !row.folder.is(SystemFolder::Spam)
            }
            MailFolder::System(SystemFolder::Inbox) => {
                row.folder.is(SystemFolder::Inbox) || row.folder.is(SystemFolder::Sent)
            }
            MailFolder::Folder(id) => self
                .expand(id, subtree)
                .into_iter()
                .any(|f| row.folder == MailFolder::Folder(f)),
            MailFolder::Label(id) => {
                !matches!(
                    row.folder,
                    MailFolder::System(
                        SystemFolder::Trash
                            | SystemFolder::Spam
                            | SystemFolder::Drafts
                            | SystemFolder::Scheduled
                    )
                ) && self
                    .expand(id, subtree)
                    .iter()
                    .any(|l| row.labels.contains(l))
            }
            folder => row.folder == *folder,
        };
        if !in_folder
            || (self.unread && !row.unread)
            || (self.starred && !row.starred)
            || (self.attach && row.attachment_count == 0)
        {
            return false;
        }
        self.labels.is_empty()
            || self.labels.iter().any(|label| {
                self.expand(label, subtree)
                    .iter()
                    .any(|l| row.labels.contains(l))
            })
    }

    pub fn mirror_view(&self, subtree: &dyn Fn(&str) -> Vec<String>) -> Option<MirrorView> {
        if self.search.is_some() {
            return None;
        }
        let mut direction = None;
        let scope = match &self.folder {
            MailFolder::System(SystemFolder::Inbox) => ViewScope::State("inbox".into()),
            MailFolder::System(SystemFolder::Sent) => {
                direction = Some("sent".to_owned());
                ViewScope::State("inbox".into())
            }
            MailFolder::System(
                folder @ (SystemFolder::Archive | SystemFolder::Spam | SystemFolder::Trash),
            ) => ViewScope::State(folder.slug().to_owned()),
            MailFolder::System(SystemFolder::Starred) => ViewScope::Starred,
            MailFolder::System(_) => return None,
            MailFolder::Folder(id) => ViewScope::Folders(self.expand(id, subtree)),
            MailFolder::Label(id) => ViewScope::Labels(self.expand(id, subtree)),
        };
        let mut labels: Vec<String> = Vec::new();
        if !matches!(self.folder, MailFolder::Label(_)) {
            for label in &self.labels {
                for id in self.expand(label, subtree) {
                    if !labels.contains(&id) {
                        labels.push(id);
                    }
                }
            }
        }
        Some(MirrorView {
            scope,
            direction,
            starred: self.starred,
            unread: self.unread,
            attach: self.attach,
            labels,
            oldest: self.sort == Sort::Oldest,
            threaded: self.threaded(),
        })
    }

    pub fn active_filters(&self) -> usize {
        usize::from(self.unread)
            + usize::from(self.starred)
            + usize::from(self.attach)
            + usize::from(self.direct)
            + self.labels.len()
    }
}
