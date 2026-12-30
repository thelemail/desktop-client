use thelemail_core::guard::encode_uri_component;
use thelemail_core::links::Link;
use thelemail_core::notify::NotificationTarget;
use thelemail_core::register::plans::Order;

pub use thelemail_core::api::messages::Sort as MailSort;
use thelemail_core::mailbox::query::collection_id;
pub use thelemail_core::mailbox::{MailFolder, SystemFolder, ViewQuery};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MailQuery {
    pub labels: Vec<String>,
    pub unread: bool,
    pub starred: bool,
    pub attach: bool,
    pub sort: MailSort,
    pub direct: bool,
    extra: Vec<(String, String)>,
}

const MAX_LABEL_FILTERS: usize = 32;
const MAIL_KEYS: [&str; 6] = ["labels", "unread", "starred", "attach", "sort", "scope"];

fn parse_labels(raw: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in raw.unwrap_or_default().split(',') {
        let Some(id) = collection_id(part.trim()) else {
            continue;
        };
        if out.contains(&id) {
            continue;
        }
        out.push(id);
        if out.len() == MAX_LABEL_FILTERS {
            break;
        }
    }
    out
}

fn parse_bool(raw: Option<&str>) -> bool {
    matches!(raw, Some("true" | "1"))
}

impl MailQuery {
    fn parse(folder: &MailFolder, query: &Query) -> Self {
        Self {
            labels: parse_labels(query.get("labels")),
            unread: parse_bool(query.get("unread")),
            starred: *folder != MailFolder::System(SystemFolder::Starred)
                && parse_bool(query.get("starred")),
            attach: parse_bool(query.get("attach")),
            sort: if query.get("sort") == Some("oldest") {
                MailSort::Oldest
            } else {
                MailSort::Newest
            },
            direct: query.get("scope") == Some("direct"),
            extra: query
                .0
                .iter()
                .filter(|(name, _)| !MAIL_KEYS.contains(&name.as_str()))
                .cloned()
                .collect(),
        }
    }

    fn search(&self) -> String {
        let mut parts: Vec<String> = self
            .extra
            .iter()
            .map(|(name, value)| {
                format!(
                    "{}={}",
                    encode_uri_component(name),
                    encode_uri_component(value)
                )
            })
            .collect();
        if !self.labels.is_empty() {
            parts.push(format!(
                "labels={}",
                encode_uri_component(&self.labels.join(","))
            ));
        }
        for (on, name) in [
            (self.unread, "unread"),
            (self.starred, "starred"),
            (self.attach, "attach"),
        ] {
            if on {
                parts.push(format!("{name}=true"));
            }
        }
        if self.sort == MailSort::Oldest {
            parts.push("sort=oldest".into());
        }
        if self.direct {
            parts.push("scope=direct".into());
        }
        query_string(parts)
    }

    pub fn active_filters(&self) -> usize {
        usize::from(self.unread)
            + usize::from(self.starred)
            + usize::from(self.attach)
            + usize::from(self.direct)
            + self.labels.len()
    }

    pub fn toggle_label(&mut self, id: &str) {
        let Some(id) = collection_id(id) else {
            return;
        };
        match self.labels.iter().position(|l| *l == id) {
            Some(at) => {
                self.labels.remove(at);
            }
            None if self.labels.len() < MAX_LABEL_FILTERS => self.labels.push(id),
            None => {}
        }
    }

    pub fn clear_filters(&mut self) {
        self.labels.clear();
        self.unread = false;
        self.starred = false;
        self.attach = false;
    }

    pub fn view(&self, folder: MailFolder) -> ViewQuery {
        ViewQuery {
            folder,
            labels: self.labels.clone(),
            unread: self.unread,
            starred: self.starred,
            attach: self.attach,
            sort: self.sort,
            direct: self.direct,
            search: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub add_account: bool,
    pub slot: Option<u8>,
    pub redirect: Option<String>,
}

impl Entry {
    pub fn add_account(redirect: Option<String>) -> Self {
        Self {
            add_account: true,
            slot: None,
            redirect,
        }
    }

    pub fn for_slot(slot: u8, redirect: Option<String>) -> Self {
        Self {
            add_account: false,
            slot: Some(slot),
            redirect,
        }
    }

    fn query(&self) -> String {
        let mut parts = Vec::new();
        if self.add_account {
            parts.push("addAccount=1".to_string());
        }
        if let Some(slot) = self.slot {
            parts.push(format!("slot={slot}"));
        }
        if let Some(redirect) = &self.redirect {
            parts.push(format!("redirect={}", encode_uri_component(redirect)));
        }
        query_string(parts)
    }

    fn parse(query: &Query) -> Self {
        Self {
            add_account: query.get("addAccount") == Some("1"),
            slot: query.get("slot").and_then(parse_slot),
            redirect: query.get("redirect").map(str::to_string),
        }
    }
}

fn query_string(parts: Vec<String>) -> String {
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

fn redirect_query(redirect: &Option<String>) -> String {
    query_string(
        redirect
            .iter()
            .map(|r| format!("redirect={}", encode_uri_component(r)))
            .collect(),
    )
}

fn parse_slot(raw: &str) -> Option<u8> {
    if raw.is_empty() || raw.len() > 2 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

struct Query(Vec<(String, String)>);

impl Query {
    fn parse(raw: &str) -> Self {
        Self(
            raw.split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| {
                    let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                    (decode_component(name), decode_component(value))
                })
                .collect(),
        )
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

fn decode_component(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .filter(|pair| pair.iter().all(u8::is_ascii_hexdigit))
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (other, _) => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthPage {
    Chooser { redirect: Option<String> },
    Login(Entry),
    Register(Entry),
    Recover { email: Option<String> },
    OpenKit,
    Invite(String),
    OpenLink,
    ForwardingConfirm { token: Option<String> },
    NotificationEmailConfirm { token: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SettingsSection {
    About,
    Account,
    Addresses,
    Address(String),
    Appearance,
    Blocked,
    Collections,
    Domains,
    Domain(String),
    NewDomain,
    Import,
    Notify,
    Offline,
    Privacy,
    Profile,
    Reading,
    Region,
    Search,
    Security,
    Sending,
}

impl SettingsSection {
    const PLAIN: [(&'static str, Self); 17] = [
        ("about", Self::About),
        ("account", Self::Account),
        ("addresses", Self::Addresses),
        ("appearance", Self::Appearance),
        ("blocked", Self::Blocked),
        ("collections", Self::Collections),
        ("domains", Self::Domains),
        ("import", Self::Import),
        ("notify", Self::Notify),
        ("offline", Self::Offline),
        ("privacy", Self::Privacy),
        ("profile", Self::Profile),
        ("reading", Self::Reading),
        ("region", Self::Region),
        ("search", Self::Search),
        ("security", Self::Security),
        ("sending", Self::Sending),
    ];

    fn path(&self) -> String {
        match self {
            Self::Address(id) => format!("addresses/{id}"),
            Self::Domain(id) => format!("domains/{id}"),
            Self::NewDomain => "domains/new".into(),
            plain => Self::PLAIN
                .iter()
                .find(|(_, s)| s == plain)
                .map(|(slug, _)| (*slug).to_string())
                .unwrap_or_default(),
        }
    }

    fn parse(rest: &[&str]) -> Option<Self> {
        match rest {
            [] => Some(Self::Profile),
            ["addresses", id] => Some(Self::Address((*id).to_string())),
            ["domains", "new"] => Some(Self::NewDomain),
            ["domains", id] => Some(Self::Domain((*id).to_string())),
            [slug] => Self::PLAIN
                .iter()
                .find(|(s, _)| s == slug)
                .map(|(_, section)| section.clone()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecyclePage {
    Suspended,
    Expired,
    Restore,
    Export,
    Downgrade,
    DeletionPending,
    BillingChoose,
    BillingReturn,
    BillingCancel,
}

impl LifecyclePage {
    const ALL: [(&'static str, Self); 9] = [
        ("lifecycle/suspended", Self::Suspended),
        ("lifecycle/expired", Self::Expired),
        ("lifecycle/restore", Self::Restore),
        ("lifecycle/export", Self::Export),
        ("lifecycle/downgrade", Self::Downgrade),
        ("deletion-pending", Self::DeletionPending),
        ("billing/choose", Self::BillingChoose),
        ("billing/return", Self::BillingReturn),
        ("billing/cancel", Self::BillingCancel),
    ];

    fn path(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, p)| *p == self)
            .map(|(path, _)| *path)
            .unwrap_or_default()
    }

    fn parse(rest: &[&str]) -> Option<Self> {
        let joined = rest.join("/");
        Self::ALL
            .iter()
            .find(|(path, _)| *path == joined)
            .map(|(_, p)| *p)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountPage {
    Mail {
        folder: MailFolder,
        id: Option<String>,
        query: MailQuery,
    },
    Settings(SettingsSection),
    Lifecycle(LifecyclePage),
    Checkout(Option<Order>),
    Recovery {
        redirect: Option<String>,
    },
}

#[cfg(debug_assertions)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalleryTab {
    Colours,
    Shadows,
    Shapes,
    Type,
    Motion,
    Icons,
    Buttons,
    Fields,
    Choices,
    Overlays,
    States,
    Avatars,
    Brand,
    Trust,
    Send,
    Editor,
    Language,
}

#[cfg(debug_assertions)]
impl GalleryTab {
    pub const ALL: [(&'static str, Self); 17] = [
        ("colours", Self::Colours),
        ("shadows", Self::Shadows),
        ("shapes", Self::Shapes),
        ("type", Self::Type),
        ("motion", Self::Motion),
        ("icons", Self::Icons),
        ("buttons", Self::Buttons),
        ("fields", Self::Fields),
        ("choices", Self::Choices),
        ("overlays", Self::Overlays),
        ("states", Self::States),
        ("avatars", Self::Avatars),
        ("brand", Self::Brand),
        ("trust", Self::Trust),
        ("send", Self::Send),
        ("editor", Self::Editor),
        ("language", Self::Language),
    ];

    pub fn slug(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, t)| *t == self)
            .map(|(slug, _)| *slug)
            .unwrap_or_default()
    }

    fn parse(slug: &str) -> Option<Self> {
        Self::ALL.iter().find(|(s, _)| *s == slug).map(|(_, t)| *t)
    }
}

#[cfg(debug_assertions)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugPage {
    Tokens(GalleryTab),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Auth(AuthPage),
    Account {
        slot: u8,
        page: AccountPage,
    },
    #[cfg(debug_assertions)]
    Debug(DebugPage),
}

impl Route {
    pub fn inbox(slot: u8) -> Self {
        Self::Account {
            slot,
            page: AccountPage::Mail {
                folder: MailFolder::System(SystemFolder::Inbox),
                id: None,
                query: MailQuery::default(),
            },
        }
    }

    pub fn mail(slot: u8, folder: MailFolder) -> Self {
        Self::Account {
            slot,
            page: AccountPage::Mail {
                folder,
                id: None,
                query: MailQuery::default(),
            },
        }
    }

    pub fn slot(&self) -> Option<u8> {
        match self {
            Self::Account { slot, .. } => Some(*slot),
            Self::Auth(_) => None,
            #[cfg(debug_assertions)]
            Self::Debug(_) => None,
        }
    }

    pub fn path(&self) -> String {
        match self {
            Self::Auth(page) => match page {
                AuthPage::Chooser { redirect } => format!("/{}", redirect_query(redirect)),
                AuthPage::Login(entry) => format!("/login{}", entry.query()),
                AuthPage::Register(entry) => format!("/register{}", entry.query()),
                AuthPage::Recover { email } => format!(
                    "/recover{}",
                    query_string(
                        email
                            .iter()
                            .map(|e| format!("email={}", encode_uri_component(e)))
                            .collect()
                    )
                ),
                AuthPage::OpenKit => "/offline-kit".into(),
                AuthPage::Invite(token) => format!("/invite/{token}"),
                AuthPage::OpenLink => "/open-link".into(),
                AuthPage::ForwardingConfirm { token } => {
                    format!("/forwarding/confirm{}", token_query(token))
                }
                AuthPage::NotificationEmailConfirm { token } => {
                    format!("/notification-email/confirm{}", token_query(token))
                }
            },
            Self::Account { slot, page } => match page {
                AccountPage::Mail { folder, id, query } => match id {
                    Some(id) => {
                        format!("/u/{slot}/mail/{}/{id}{}", folder.segment(), query.search())
                    }
                    None => format!("/u/{slot}/mail/{}{}", folder.segment(), query.search()),
                },
                AccountPage::Settings(section) => {
                    format!("/u/{slot}/settings/{}", section.path())
                }
                AccountPage::Lifecycle(page) => format!("/u/{slot}/{}", page.path()),
                AccountPage::Checkout(order) => format!(
                    "/u/{slot}/billing/start{}",
                    query_string(
                        order
                            .iter()
                            .flat_map(Order::query)
                            .map(|(k, v)| format!("{k}={}", encode_uri_component(&v)))
                            .collect()
                    )
                ),
                AccountPage::Recovery { redirect } => {
                    format!("/u/{slot}/recovery{}", redirect_query(redirect))
                }
            },
            #[cfg(debug_assertions)]
            Self::Debug(DebugPage::Tokens(tab)) => format!("/debug/tokens/{}", tab.slug()),
        }
    }

    pub fn chooser() -> Self {
        Self::Auth(AuthPage::Chooser { redirect: None })
    }

    pub fn login(entry: Entry) -> Self {
        Self::Auth(AuthPage::Login(entry))
    }

    pub fn pathname(&self) -> String {
        let path = self.path();
        match path.split_once('?') {
            Some((pathname, _)) => pathname.to_string(),
            None => path,
        }
    }

    pub fn search(&self) -> String {
        let path = self.path();
        path.find('?')
            .map(|i| path[i..].to_string())
            .unwrap_or_default()
    }

    pub fn parse(location: &str) -> Option<Self> {
        let (path, query) = location.split_once('?').unwrap_or((location, ""));
        let query = Query::parse(query);
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        match segments.as_slice() {
            [] => Some(Self::Auth(AuthPage::Chooser {
                redirect: query.get("redirect").map(str::to_string),
            })),
            ["login"] => Some(Self::login(Entry::parse(&query))),
            ["register"] => Some(Self::Auth(AuthPage::Register(Entry::parse(&query)))),
            ["recover"] => Some(Self::Auth(AuthPage::Recover {
                email: query.get("email").map(str::to_string),
            })),
            ["offline-kit"] => Some(Self::Auth(AuthPage::OpenKit)),
            ["invite", token] => Some(Self::Auth(AuthPage::Invite((*token).to_string()))),
            ["open-link"] => Some(Self::Auth(AuthPage::OpenLink)),
            ["forwarding", "confirm"] => Some(Self::Auth(AuthPage::ForwardingConfirm {
                token: query.get("token").map(str::to_string),
            })),
            ["notification-email", "confirm"] => {
                Some(Self::Auth(AuthPage::NotificationEmailConfirm {
                    token: query.get("token").map(str::to_string),
                }))
            }
            #[cfg(debug_assertions)]
            ["debug", "tokens"] => Some(Self::Debug(DebugPage::Tokens(GalleryTab::Colours))),
            #[cfg(debug_assertions)]
            ["debug", "tokens", tab] => {
                Some(Self::Debug(DebugPage::Tokens(GalleryTab::parse(tab)?)))
            }
            ["u", slot, rest @ ..] => {
                if !slot.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let slot: u8 = slot.parse().ok()?;
                let page = match rest {
                    ["mail"] => AccountPage::Mail {
                        folder: MailFolder::System(SystemFolder::Inbox),
                        id: None,
                        query: MailQuery::default(),
                    },
                    ["mail", folder] => {
                        let folder = MailFolder::parse(folder)?;
                        AccountPage::Mail {
                            query: MailQuery::parse(&folder, &query),
                            folder,
                            id: None,
                        }
                    }
                    ["mail", folder, id] => {
                        let folder = MailFolder::parse(folder)?;
                        AccountPage::Mail {
                            query: MailQuery::parse(&folder, &query),
                            folder,
                            id: Some((*id).to_string()),
                        }
                    }
                    ["settings", section @ ..] => {
                        AccountPage::Settings(SettingsSection::parse(section)?)
                    }
                    ["billing", "start"] => {
                        AccountPage::Checkout(Order::from_query(|k| query.get(k)))
                    }
                    ["recovery"] => AccountPage::Recovery {
                        redirect: query.get("redirect").map(str::to_string),
                    },
                    other => AccountPage::Lifecycle(LifecyclePage::parse(other)?),
                };
                Some(Self::Account { slot, page })
            }
            _ => None,
        }
    }

    pub fn for_notification(
        target: &NotificationTarget,
        accounts: &[(String, u8)],
    ) -> Option<Self> {
        let slot = accounts
            .iter()
            .find(|(id, _)| *id == target.account_id)
            .map(|(_, slot)| *slot)?;
        Some(Self::Account {
            slot,
            page: AccountPage::Mail {
                folder: MailFolder::System(SystemFolder::Inbox),
                id: Some(target.message_id.clone()),
                query: MailQuery::default(),
            },
        })
    }
}

impl From<Link> for Route {
    fn from(link: Link) -> Self {
        Self::Auth(match link {
            Link::Invite(token) => AuthPage::Invite(token),
            Link::ForwardingConfirm(token) => AuthPage::ForwardingConfirm { token: Some(token) },
            Link::NotificationEmailConfirm(token) => {
                AuthPage::NotificationEmailConfirm { token: Some(token) }
            }
        })
    }
}

fn token_query(token: &Option<String>) -> String {
    query_string(
        token
            .iter()
            .map(|t| format!("token={}", encode_uri_component(t)))
            .collect(),
    )
}

fn account_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/u/") else {
        return false;
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && matches!(rest.as_bytes().get(digits), None | Some(b'/'))
}

fn invite_path(path: &str) -> bool {
    path.strip_prefix("/invite/")
        .is_some_and(|token| !token.is_empty() && !token.contains('/'))
}

pub fn resolve_return_to(raw: Option<&str>, slot: u8) -> Route {
    let inbox = Route::inbox(slot);
    let Some(raw) =
        raw.filter(|r| r.starts_with('/') && !r.starts_with("//") && !r.starts_with("/\\"))
    else {
        return inbox;
    };
    let path = raw.split(['?', '#']).next().unwrap_or_default();
    if !account_path(path) && !invite_path(path) {
        return inbox;
    }
    let bare = path
        .strip_prefix("/u/")
        .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_digit()));
    if bare {
        return inbox;
    }
    let rewritten = match raw.strip_prefix("/u/") {
        Some(rest) => {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            format!("/u/{slot}{}", &rest[digits..])
        }
        None => raw.to_string(),
    };
    Route::parse(&rewritten).unwrap_or(inbox)
}

#[derive(Debug, Clone)]
pub struct History {
    entries: Vec<(Route, u64)>,
    index: usize,
    next: u64,
}

impl History {
    pub fn new(start: Route) -> Self {
        Self {
            entries: vec![(start, 0)],
            index: 0,
            next: 1,
        }
    }

    pub fn current(&self) -> &Route {
        &self.entries[self.index].0
    }

    pub fn entry(&self) -> u64 {
        self.entries[self.index].1
    }

    fn fresh(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }

    pub fn push(&mut self, route: Route) -> bool {
        if *self.current() == route {
            return false;
        }
        let id = self.fresh();
        self.entries.truncate(self.index + 1);
        self.entries.push((route, id));
        self.index += 1;
        true
    }

    pub fn replace(&mut self, route: Route) {
        self.entries[self.index].0 = route;
    }

    pub fn reset(&mut self, route: Route) {
        let id = self.fresh();
        self.entries = vec![(route, id)];
        self.index = 0;
    }

    pub fn can_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_forward(&self) -> bool {
        self.index + 1 < self.entries.len()
    }

    pub fn back(&mut self) -> bool {
        if !self.can_back() {
            return false;
        }
        self.index -= 1;
        true
    }

    pub fn forward(&mut self) -> bool {
        if !self.can_forward() {
            return false;
        }
        self.index += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_mail_query_becomes_the_core_view_for_its_folder() {
        let route = Route::parse("/u/0/mail/archive?labels=0193b2f4-5a6b-7c8d-9e0f-1a2b3c4d5e6f&unread=true&attach=true&sort=oldest&scope=direct").unwrap();
        let Route::Account {
            page: AccountPage::Mail { folder, query, .. },
            ..
        } = route
        else {
            panic!("not a mail route");
        };
        let view = query.view(folder.clone());
        assert_eq!(view.folder, folder);
        assert_eq!(view.labels, query.labels);
        assert!(view.unread && view.attach && view.direct && !view.starred);
        assert_eq!(view.sort, MailSort::Oldest);
        assert_eq!(
            MailQuery::default().view(MailFolder::INBOX),
            ViewQuery::default()
        );
    }

    use super::*;

    const ACCOUNT_A: &str = "0c0c0c0c-0c0c-4c0c-8c0c-0c0c0c0c0c0c";
    const ACCOUNT_B: &str = "1d1d1d1d-1d1d-4d1d-8d1d-1d1d1d1d1d1d";
    const COLLECTION: &str = "2e2e2e2e-2e2e-4e2e-8e2e-2e2e2e2e2e2e";

    fn settings(section: SettingsSection) -> Route {
        Route::Account {
            slot: 0,
            page: AccountPage::Settings(section),
        }
    }

    #[test]
    fn every_web_route_round_trips() {
        let paths = [
            "/",
            "/login",
            "/register",
            "/recover",
            "/recover?email=nora%2Bkit%40thelemail.test",
            "/invite/abc123",
            "/open-link",
            "/forwarding/confirm",
            "/forwarding/confirm?token=f1_-x",
            "/notification-email/confirm",
            "/notification-email/confirm?token=n1",
            "/u/0/mail/inbox",
            "/u/1/mail/starred",
            "/u/0/mail/sent",
            "/u/0/mail/drafts",
            "/u/0/mail/scheduled",
            "/u/0/mail/snoozed",
            "/u/0/mail/archive",
            "/u/0/mail/spam",
            "/u/0/mail/trash/m-1",
            "/u/0/mail/f-2e2e2e2e-2e2e-4e2e-8e2e-2e2e2e2e2e2e",
            "/u/0/mail/l-2e2e2e2e-2e2e-4e2e-8e2e-2e2e2e2e2e2e/m-2",
            "/u/0/mail/inbox?unread=true&attach=true&sort=oldest",
            "/u/0/mail/f-2e2e2e2e-2e2e-4e2e-8e2e-2e2e2e2e2e2e?scope=direct",
            "/u/0/mail/archive/m-3?labels=2e2e2e2e-2e2e-4e2e-8e2e-2e2e2e2e2e2e&starred=true",
            "/u/0/settings/about",
            "/u/0/settings/account",
            "/u/0/settings/addresses",
            "/u/0/settings/addresses/a-1",
            "/u/0/settings/appearance",
            "/u/0/settings/blocked",
            "/u/0/settings/collections",
            "/u/0/settings/domains",
            "/u/0/settings/domains/d-1",
            "/u/0/settings/domains/new",
            "/u/0/settings/import",
            "/u/0/settings/notify",
            "/u/0/settings/offline",
            "/u/0/settings/profile",
            "/u/0/settings/reading",
            "/u/0/settings/region",
            "/u/0/settings/search",
            "/u/0/settings/security",
            "/u/0/settings/sending",
            "/u/0/lifecycle/suspended",
            "/u/0/lifecycle/expired",
            "/u/0/lifecycle/restore",
            "/u/0/lifecycle/export",
            "/u/0/lifecycle/downgrade",
            "/u/0/deletion-pending",
            "/u/0/recovery",
            "/u/0/billing/choose",
            "/u/0/billing/start",
            "/u/0/billing/start?plan=team&interval=month&type=business&seats=7",
            "/u/0/billing/start?plan=personal_plus&interval=year&type=personal",
            "/u/0/billing/return",
            "/u/0/billing/cancel",
        ];
        for path in paths {
            let route = Route::parse(path).unwrap_or_else(|| panic!("{path} did not parse"));
            assert_eq!(route.path(), path);
        }
        #[cfg(debug_assertions)]
        for (slug, _) in GalleryTab::ALL {
            let path = format!("/debug/tokens/{slug}");
            assert_eq!(Route::parse(&path).map(|r| r.path()), Some(path));
        }
    }

    fn mail_query(path: &str) -> MailQuery {
        match Route::parse(path) {
            Some(Route::Account {
                page: AccountPage::Mail { query, .. },
                ..
            }) => query,
            other => panic!("{path} parsed as {other:?}"),
        }
    }

    #[test]
    fn mail_filters_parse_like_the_web() {
        let query = mail_query(
            "/u/0/mail/inbox?labels=2E2E2E2E-2E2E-4E2E-8E2E-2E2E2E2E2E2E,%20nope,2e2e2e2e-2e2e-4e2e-8e2e-2e2e2e2e2e2e&unread=1&starred=yes&attach=true&sort=newest&scope=all",
        );
        assert_eq!(query.labels, [COLLECTION]);
        assert!(query.unread);
        assert!(!query.starred);
        assert!(query.attach);
        assert_eq!(query.sort, MailSort::Newest);
        assert!(!query.direct);
        assert_eq!(query.active_filters(), 3);
    }

    #[test]
    fn the_starred_filter_is_ignored_inside_starred() {
        assert!(!mail_query("/u/0/mail/starred?starred=true").starred);
        assert!(mail_query("/u/0/mail/sent?starred=true").starred);
    }

    #[test]
    fn label_filters_stop_at_thirty_two() {
        let ids: Vec<String> = (0..40)
            .map(|n| format!("00000000-0000-4000-8000-{n:012}"))
            .collect();
        let query = mail_query(&format!("/u/0/mail/inbox?labels={}", ids.join(",")));
        assert_eq!(query.labels, ids[..32]);
    }

    #[test]
    fn filters_are_written_back_canonically_and_keep_unknown_keys() {
        let route =
            Route::parse("/u/0/mail/inbox?sort=oldest&q=from%3Anora&unread=1&labels=").unwrap();
        assert_eq!(
            route.path(),
            "/u/0/mail/inbox?q=from%3Anora&unread=true&sort=oldest"
        );
    }

    #[test]
    fn clearing_filters_keeps_sort_and_scope() {
        let mut query = mail_query(&format!(
            "/u/0/mail/inbox?labels={COLLECTION}&unread=true&starred=true&attach=true&sort=oldest&scope=direct"
        ));
        query.clear_filters();
        assert_eq!(query.active_filters(), 1);
        assert_eq!(query.sort, MailSort::Oldest);
        assert!(query.direct);
    }

    #[test]
    fn toggling_a_label_adds_then_removes_it() {
        let mut query = MailQuery::default();
        query.toggle_label(&COLLECTION.to_uppercase());
        assert_eq!(query.labels, [COLLECTION]);
        query.toggle_label("not-a-label");
        assert_eq!(query.labels, [COLLECTION]);
        query.toggle_label(COLLECTION);
        assert!(query.labels.is_empty());
    }

    #[test]
    fn bare_settings_is_the_profile() {
        assert_eq!(
            Route::parse("/u/0/settings"),
            Some(settings(SettingsSection::Profile))
        );
    }

    #[test]
    fn bare_mail_is_the_inbox() {
        assert_eq!(Route::parse("/u/2/mail"), Some(Route::inbox(2)));
    }

    #[test]
    fn collection_ids_are_lowercased_like_the_web() {
        let upper = format!("/u/0/mail/f-{}", COLLECTION.to_uppercase());
        assert_eq!(
            Route::parse(&upper),
            Some(Route::Account {
                slot: 0,
                page: AccountPage::Mail {
                    folder: MailFolder::Folder(COLLECTION.into()),
                    id: None,
                    query: MailQuery::default(),
                }
            })
        );
    }

    #[test]
    fn unknown_paths_are_rejected() {
        for path in [
            "/u/x/mail",
            "/u/-1/mail",
            "/u/+1/mail",
            "/u/999/mail",
            "/u/0/mail/outbox",
            "/u/0/mail/f-not-a-uuid",
            "/u/0/settings/nope",
            "/u/0/calendar",
            "/u/0/lifecycle",
            "/auth/callback",
            "/invite",
        ] {
            assert_eq!(Route::parse(path), None, "{path}");
        }
    }

    #[test]
    fn a_notification_opens_its_message_in_the_right_slot() {
        let accounts = vec![(ACCOUNT_A.to_string(), 0), (ACCOUNT_B.to_string(), 4)];
        let target = NotificationTarget {
            account_id: ACCOUNT_B.into(),
            message_id: "m-9".into(),
        };
        assert_eq!(
            Route::for_notification(&target, &accounts).map(|r| r.path()),
            Some("/u/4/mail/inbox/m-9".to_string())
        );
    }

    #[test]
    fn a_notification_for_an_account_not_signed_in_opens_nothing() {
        let target = NotificationTarget {
            account_id: ACCOUNT_B.into(),
            message_id: "m-9".into(),
        };
        assert_eq!(
            Route::for_notification(&target, &[(ACCOUNT_A.into(), 0)]),
            None
        );
        assert_eq!(Route::for_notification(&target, &[]), None);
    }

    #[test]
    fn back_and_forward_walk_the_history() {
        let mut h = History::new(Route::inbox(0));
        assert!(!h.can_back());
        assert!(h.push(settings(SettingsSection::Profile)));
        assert!(h.push(settings(SettingsSection::Security)));
        assert!(h.back());
        assert_eq!(h.current(), &settings(SettingsSection::Profile));
        assert!(h.back());
        assert_eq!(h.current(), &Route::inbox(0));
        assert!(!h.back());
        assert!(h.forward());
        assert!(h.forward());
        assert_eq!(h.current(), &settings(SettingsSection::Security));
        assert!(!h.forward());
    }

    #[test]
    fn entries_keep_their_identity_across_back_forward_and_replace() {
        let mut h = History::new(Route::inbox(0));
        let first = h.entry();
        h.push(Route::mail(0, MailFolder::System(SystemFolder::Archive)));
        let second = h.entry();
        assert_ne!(first, second);
        h.replace(Route::mail(0, MailFolder::System(SystemFolder::Spam)));
        assert_eq!(h.entry(), second);
        h.back();
        assert_eq!(h.entry(), first);
        h.forward();
        assert_eq!(h.entry(), second);
        h.back();
        h.push(Route::mail(0, MailFolder::System(SystemFolder::Trash)));
        assert_ne!(h.entry(), second);
        assert_ne!(h.entry(), first);
        h.reset(Route::inbox(0));
        assert_ne!(h.entry(), first);
    }

    #[test]
    fn pushing_after_going_back_drops_the_forward_entries() {
        let mut h = History::new(Route::inbox(0));
        h.push(settings(SettingsSection::Profile));
        h.push(settings(SettingsSection::Security));
        h.back();
        h.back();
        h.push(settings(SettingsSection::Reading));
        assert!(!h.can_forward());
        assert!(h.back());
        assert_eq!(h.current(), &Route::inbox(0));
    }

    #[test]
    fn pushing_the_current_route_adds_no_entry() {
        let mut h = History::new(Route::inbox(0));
        assert!(!h.push(Route::inbox(0)));
        assert!(!h.can_back());
    }

    #[test]
    fn replace_and_reset() {
        let mut h = History::new(Route::inbox(0));
        h.push(settings(SettingsSection::Profile));
        h.replace(settings(SettingsSection::Region));
        assert_eq!(h.current(), &settings(SettingsSection::Region));
        assert!(h.back());
        assert!(h.forward());
        h.reset(Route::chooser());
        assert!(!h.can_back());
        assert!(!h.can_forward());
        assert_eq!(h.current(), &Route::chooser());
    }

    #[test]
    fn guard_redirects_round_trip_with_their_query() {
        for path in [
            "/?redirect=%2Fu%2F2%2Fmail%2Fsent",
            "/login?slot=2&redirect=%2Fu%2F2%2Fmail%2Finbox",
            "/login?addAccount=1&redirect=%2Fu%2F0%2Fsettings%2Faccount",
            "/login?addAccount=1",
            "/register?addAccount=1",
            "/u/3/recovery?redirect=%2Fu%2F3%2Fmail%2Fsent%3Fq%3Da%20b",
        ] {
            let route = Route::parse(path).unwrap_or_else(|| panic!("{path} did not parse"));
            assert_eq!(route.path(), path);
        }
        assert_eq!(
            Route::parse("/login?slot=2&redirect=%2Fu%2F2%2Fmail%2Finbox"),
            Some(Route::login(Entry::for_slot(
                2,
                Some("/u/2/mail/inbox".into())
            )))
        );
    }

    #[test]
    fn query_values_decode_like_the_browser() {
        let route = Route::parse("/login?redirect=%2Fu%2F0%2Fmail+x%zz%E2%9C%93").unwrap();
        assert_eq!(
            route,
            Route::login(Entry {
                redirect: Some("/u/0/mail x%zz✓".into()),
                ..Entry::default()
            })
        );
        assert_eq!(
            Route::parse("/login?slot=abc&slot=1"),
            Some(Route::login(Entry::default()))
        );
        assert_eq!(
            Route::parse("/login?slot=+1"),
            Some(Route::login(Entry::default()))
        );
    }

    #[test]
    fn pathname_and_search_split_a_route() {
        let route = Route::Account {
            slot: 1,
            page: AccountPage::Recovery {
                redirect: Some("/u/1/mail/sent".into()),
            },
        };
        assert_eq!(route.pathname(), "/u/1/recovery");
        assert_eq!(route.search(), "?redirect=%2Fu%2F1%2Fmail%2Fsent");
        assert_eq!(Route::inbox(1).search(), "");
    }

    #[test]
    fn return_targets_follow_the_web_rules() {
        let cases = [
            (None, "/u/3/mail/inbox"),
            (Some("https://evil.test/u/0"), "/u/3/mail/inbox"),
            (Some("//evil.test/u/0"), "/u/3/mail/inbox"),
            (Some("/\\evil.test"), "/u/3/mail/inbox"),
            (Some("/settings"), "/u/3/mail/inbox"),
            (Some("/u/0"), "/u/3/mail/inbox"),
            (Some("/u/0/"), "/u/3/mail/inbox"),
            (Some("/u/0/mail/sent"), "/u/3/mail/sent"),
            (Some("/u/12/settings/profile?x=1"), "/u/3/settings/profile"),
            (Some("/u/0/mail/nowhere"), "/u/3/mail/inbox"),
            (Some("/invite/tok"), "/invite/tok"),
            (Some("/invite/a/b"), "/u/3/mail/inbox"),
        ];
        for (raw, want) in cases {
            assert_eq!(resolve_return_to(raw, 3).path(), want, "{raw:?}");
        }
    }

    #[test]
    fn an_email_link_opens_its_auth_page() {
        let origin = "https://app.thelemail.com";
        let route = |raw: &str| thelemail_core::links::parse(raw, origin).map(Route::from);
        assert_eq!(
            route("https://app.thelemail.com/invite/abc"),
            Some(Route::Auth(AuthPage::Invite("abc".into())))
        );
        assert_eq!(
            route("https://app.thelemail.com/forwarding/confirm?token=f1").map(|r| r.path()),
            Some("/forwarding/confirm?token=f1".to_string())
        );
        assert_eq!(
            route("https://app.thelemail.com/notification-email/confirm?token=n1")
                .map(|r| r.path()),
            Some("/notification-email/confirm?token=n1".to_string())
        );
    }
}
