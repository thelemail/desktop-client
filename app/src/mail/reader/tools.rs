use std::time::Duration;
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::text::TextTokens as _;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, IntoElement, ParentElement, SharedString, Styled,
    Text, Window, div, relative,
};
use thelemail_core::api::messages::ReportKind;
use thelemail_core::api::{ApiError, ErrorCode};
use thelemail_core::mailbox::block::{self, BlockError};
use thelemail_core::mailbox::headers::{self, HeadersError};
use thelemail_core::mailbox::report;
use thelemail_core::mailbox::row::Direction;
use thelemail_core::mailbox::unsubscribe::{self, UnsubscribeMethod};
use thelemail_core::mailbox::{self, MailRow, SystemFolder, Verb};
use thelemail_i18n::m;
use thelemail_render::Mailto;
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::choice::{Checkbox, SegmentOption, Segmented, SegmentedSize};
use thelemail_ui::icons::IconName;
use thelemail_ui::load_state::LoadState;
use thelemail_ui::overlay::{
    ConfirmDialog, Dialog, DialogSize, PARAGRAPH_GAP, Toast, Toasts, prose,
};
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use super::Reader;
use crate::mail::ComposeMailto;
use crate::services::Services;

const COPIED_FOR: Duration = Duration::from_millis(1800);

enum Loaded {
    Loading,
    Ready(String),
    Failed(SharedString),
}

pub(super) struct Headers {
    id: String,
    subject: String,
    state: Loaded,
    copied: u64,
}

pub(super) struct Block {
    name: String,
    address: String,
    count: usize,
    move_existing: bool,
    busy: bool,
    error: Option<SharedString>,
}

pub(super) struct Report {
    id: String,
    subject: String,
    sender: String,
    kind: ReportKind,
    include: bool,
    busy: bool,
    error: Option<SharedString>,
}

pub(super) struct Unsub {
    id: String,
    name: String,
    address: String,
    method: UnsubscribeMethod,
    from: Option<String>,
    expired: bool,
    busy: bool,
    error: Option<SharedString>,
}

pub(super) enum Tool {
    Headers(Headers),
    Block(Block),
    Report(Report),
    Unsub(Unsub),
}

fn display_name(row: &MailRow) -> String {
    let name = row.from.trim();
    if name.is_empty() {
        row.from_addr.clone()
    } else {
        name.to_owned()
    }
}

fn sub_line(name: &str, address: &str) -> String {
    if !name.is_empty() && name != address {
        format!("{name} · {address}")
    } else {
        address.to_owned()
    }
}

pub(super) fn can_block(row: &MailRow) -> bool {
    row.direction == Direction::Received && !row.from_addr.trim().is_empty()
}

pub(super) fn can_report(row: &MailRow) -> bool {
    row.direction == Direction::Received && !row.folder.is(SystemFolder::Trash)
}

fn headers_error(err: HeadersError) -> SharedString {
    match err {
        HeadersError::Locked => m::mail_headers_locked().into(),
        HeadersError::DecryptFailed => m::mail_headers_decrypt_failed().into(),
        HeadersError::LoadFailed(_) => m::mail_headers_load_failed().into(),
    }
}

fn block_error(err: &BlockError) -> SharedString {
    match err {
        BlockError::Locked => m::mail_block_unlock_required().into(),
        BlockError::Unconfirmed(_) | BlockError::SealFailed => {
            m::mailbox_block_seal_failed().into()
        }
        BlockError::Api(ApiError::SessionLost) => m::mailbox_block_unlock_required().into(),
        BlockError::Api(_) => m::mail_block_failed().into(),
    }
}

fn unsub_error(err: &ApiError, name: &str) -> SharedString {
    match (err, err.body().map(|b| &b.code)) {
        (ApiError::SessionLost | ApiError::Unauthorized(_), _) => {
            m::mail_unsub_unlock_required().into()
        }
        (ApiError::RateLimited { .. }, _) => m::mail_unsub_rate_limited().into(),
        (_, Some(ErrorCode::UnsubscribeRejected)) => m::mail_unsub_rejected(name).into(),
        (_, Some(ErrorCode::UnsubscribeUnreachable)) => m::mail_unsub_unreachable(name).into(),
        _ => m::mail_unsub_failed().into(),
    }
}

fn spawn_toast(window: &mut Window, cx: &mut App, toast: Toast) {
    Toasts::push(window, cx, toast);
}

impl Reader {
    pub(super) fn close_tool(&mut self, cx: &mut Context<Self>) {
        let busy = match &self.tool {
            Some(Tool::Block(b)) => b.busy,
            Some(Tool::Report(r)) => r.busy,
            Some(Tool::Unsub(u)) => u.busy,
            _ => false,
        };
        if !busy {
            self.tool = None;
            cx.notify();
        }
    }

    pub(super) fn open_headers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, id)) = self.print_target() else {
            return;
        };
        self.tool = Some(Tool::Headers(Headers {
            id,
            subject: row.subject.clone(),
            state: Loaded::Loading,
            copied: 0,
        }));
        self.load_original_headers(window, cx);
        cx.notify();
    }

    fn load_original_headers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Tool::Headers(h)) = &mut self.tool else {
            return;
        };
        h.state = Loaded::Loading;
        let id = h.id.clone();
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let target = id.clone();
        self.request(
            window,
            cx,
            async move { headers::original_headers(&core, &account, &target).await },
            move |this, result, _, cx| {
                if let Some(Tool::Headers(h)) = &mut this.tool
                    && h.id == id
                {
                    h.state = match result {
                        Ok(text) => Loaded::Ready(text),
                        Err(err) => Loaded::Failed(headers_error(err)),
                    };
                    cx.notify();
                }
            },
        );
    }

    fn copy_headers(&mut self, cx: &mut Context<Self>) {
        let Some(Tool::Headers(h)) = &mut self.tool else {
            return;
        };
        let Loaded::Ready(text) = &h.state else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        h.copied += 1;
        let stamp = h.copied;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Tool::Headers(h)) = &mut this.tool
                    && h.copied == stamp
                {
                    h.copied = 0;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn open_block(&mut self, cx: &mut Context<Self>) {
        let Some((row, _)) = self.print_target() else {
            return;
        };
        if !can_block(&row) {
            return;
        }
        let address = row.from_addr.trim().to_owned();
        let count = block::blockable_from(&Self::core(cx), &self.account_id, &address).len();
        self.tool = Some(Tool::Block(Block {
            name: display_name(&row),
            address,
            count,
            move_existing: count > 0,
            busy: false,
            error: None,
        }));
        cx.notify();
    }

    fn confirm_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Tool::Block(b)) = &mut self.tool else {
            return;
        };
        if b.busy {
            return;
        }
        b.busy = true;
        b.error = None;
        let address = b.address.clone();
        let core = Self::core(cx);
        let account = self.account_id.clone();
        cx.notify();
        self.request(
            window,
            cx,
            {
                let address = address.clone();
                async move { block::block_sender(&core, &account, &address).await }
            },
            move |this, result, window, cx| {
                let Some(Tool::Block(b)) = &mut this.tool else {
                    return;
                };
                match result {
                    Ok(_) => {
                        let move_existing = b.move_existing;
                        this.tool = None;
                        this.blocked(&address, move_existing, window, cx);
                    }
                    Err(err) => {
                        b.busy = false;
                        b.error = Some(block_error(&err));
                    }
                }
                cx.notify();
            },
        );
    }

    fn blocked(
        &mut self,
        address: &str,
        move_existing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = Self::core(cx);
        let targets: Vec<String> = if move_existing {
            block::blockable_from(&core, &self.account_id, address)
                .into_iter()
                .map(|r| r.id)
                .collect()
        } else {
            Vec::new()
        };
        if let Some(open) = self.open.as_ref().map(|o| o.id.clone())
            && targets.contains(&open)
        {
            self.list
                .update(cx, |list, cx| list.advance_past(&open, cx));
        }
        let text = if targets.is_empty() {
            m::mail_toast_blocked(address)
        } else {
            m::mail_toast_blocked_moved(targets.len() as u64, address)
        };
        spawn_toast(window, cx, Toast::success(text));
        if targets.is_empty() {
            return;
        }
        let account = self.account_id.clone();
        let work = cx
            .global::<Services>()
            .runtime()
            .spawn(async move { mailbox::act_many(&core, &account, &targets, Verb::Spam).await });
        cx.spawn_in(window, async move |_, cx| {
            let failed = work.await.map_or(true, |outcome| outcome.failed > 0);
            if failed {
                let _ = cx.update(|window, cx| {
                    spawn_toast(window, cx, Toast::error(m::mail_err_move_spam()));
                });
            }
        })
        .detach();
    }

    pub(super) fn open_report(&mut self, cx: &mut Context<Self>) {
        let Some((row, id)) = self.print_target() else {
            return;
        };
        if !can_report(&row) {
            return;
        }
        let include = self
            .settings(cx)
            .is_some_and(|s| s.privacy.share_spam_headers == Some(true));
        self.tool = Some(Tool::Report(Report {
            id,
            subject: row.subject.clone(),
            sender: row.from_addr.trim().to_owned(),
            kind: ReportKind::Phishing,
            include,
            busy: false,
            error: None,
        }));
        cx.notify();
    }

    fn confirm_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Tool::Report(r)) = &mut self.tool else {
            return;
        };
        if r.busy {
            return;
        }
        r.busy = true;
        r.error = None;
        let (id, kind, include) = (r.id.clone(), r.kind, r.include);
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let already = core
            .mailbox()
            .find_any(&account, &id)
            .is_some_and(|row| row.folder.is(SystemFolder::Spam));
        let open = self.open.as_ref().map(|o| o.id.clone());
        cx.notify();
        self.request(
            window,
            cx,
            {
                let id = id.clone();
                async move { report::report_and_spam(&core, &account, &id, kind, include).await }
            },
            move |this, result, window, cx| {
                let Some(Tool::Report(r)) = &mut this.tool else {
                    return;
                };
                match result {
                    Ok(done) => {
                        this.tool = None;
                        if !already && let Some(open) = &open {
                            this.list.update(cx, |list, cx| list.advance_past(open, cx));
                        }
                        let head: String = if done.outcome.duplicate {
                            m::mail_toast_already_reported().into()
                        } else if kind == ReportKind::Phishing {
                            m::mail_toast_reported_phishing().into()
                        } else {
                            m::mail_toast_reported_spam().into()
                        };
                        let text =
                            if done.outcome.headers_requested && !done.outcome.headers_included {
                                m::mail_toast_headers_unreadable(&head)
                            } else {
                                head
                            };
                        let toast = Toast::success(text);
                        let toast = match done.undo {
                            Some(undo) => this.undo_toast(toast, undo, cx),
                            None => toast,
                        };
                        spawn_toast(window, cx, toast);
                        if !done.moved {
                            spawn_toast(window, cx, Toast::error(m::mail_err_move_spam()));
                        }
                    }
                    Err(ApiError::SessionLost) => {
                        r.busy = false;
                        r.error = Some(m::mail_report_unlock_required().into());
                    }
                    Err(_) => {
                        r.busy = false;
                        r.error = Some(m::mail_report_failed().into());
                    }
                }
                cx.notify();
            },
        );
    }

    fn undo_toast(&self, toast: Toast, undo: mailbox::Undo, cx: &mut Context<Self>) -> Toast {
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let runtime = cx.global::<Services>().runtime().clone();
        toast.undo(move |window, cx| {
            let (core, account, undo) = (core.clone(), account.clone(), undo.clone());
            let job = runtime.spawn(async move { mailbox::undo(&core, &account, undo).await });
            window
                .spawn(cx, async move |cx| {
                    let note = match job.await {
                        Ok(Ok(())) => Toast::success(m::mail_toast_moved_back_inbox()),
                        _ => Toast::error(m::mail_err_undo()),
                    };
                    let _ = cx.update(|window, cx| spawn_toast(window, cx, note));
                })
                .detach();
        })
    }

    pub(super) fn open_unsubscribe(
        &mut self,
        row: &MailRow,
        delivered_to: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(method) = row
            .unsubscribe
            .as_ref()
            .and_then(unsubscribe::unsubscribe_method)
        else {
            return;
        };
        let core = Self::core(cx);
        let addresses = core
            .addresses()
            .get(&self.account_id)
            .data()
            .cloned()
            .unwrap_or_default();
        let profile = core.account().profile(&self.account_id).data().cloned();
        let full_name = profile
            .as_ref()
            .map(|p| p.full_name.trim().to_owned())
            .filter(|n| !n.is_empty());
        let email = profile.map(|p| p.email).unwrap_or_default();
        let from = unsubscribe::unsubscribe_identity(
            &addresses,
            full_name.as_deref(),
            &email,
            delivered_to,
        )
        .map(|i| i.email);
        self.tool = Some(Tool::Unsub(Unsub {
            id: row.id.clone(),
            name: display_name(row),
            address: row.from_addr.trim().to_owned(),
            method,
            from,
            expired: false,
            busy: false,
            error: None,
        }));
        cx.notify();
    }

    fn confirm_unsubscribe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Tool::Unsub(u)) = &mut self.tool else {
            return;
        };
        if u.busy {
            return;
        }
        match u.method.clone() {
            UnsubscribeMethod::Mailto(target) => {
                let mailto = Mailto {
                    to: vec![target.to],
                    subject: Some(target.subject),
                    body: Some(target.body),
                    ..Mailto::default()
                };
                let from = u.from.clone();
                self.tool = None;
                window.dispatch_action(Box::new(ComposeMailto { mailto, from }), cx);
            }
            UnsubscribeMethod::Page { url } => match thelemail_core::shell::open_external(&url) {
                Ok(()) => self.tool = None,
                Err(_) => u.error = Some(m::mail_unsub_failed().into()),
            },
            UnsubscribeMethod::OneClick { url, tag } => {
                u.busy = true;
                u.error = None;
                let (id, name) = (u.id.clone(), u.name.clone());
                let core = Self::core(cx);
                let account = self.account_id.clone();
                self.request(
                    window,
                    cx,
                    {
                        let url = url.clone();
                        async move { unsubscribe::one_click(&core, &account, &id, &url, &tag).await }
                    },
                    move |this, result, window, cx| {
                        let Some(Tool::Unsub(u)) = &mut this.tool else {
                            return;
                        };
                        match result {
                            Ok(()) => {
                                this.tool = None;
                                spawn_toast(
                                    window,
                                    cx,
                                    Toast::success(m::mail_toast_unsubscribed(&name)),
                                );
                            }
                            Err(err) if err.code() == Some(&ErrorCode::UnsubscribeTagExpired) => {
                                u.busy = false;
                                u.expired = true;
                                u.method = UnsubscribeMethod::Page { url: url.clone() };
                            }
                            Err(err) => {
                                u.busy = false;
                                u.error = Some(unsub_error(&err, &name));
                            }
                        }
                        cx.notify();
                    },
                );
            }
        }
        cx.notify();
    }
}

fn act(
    this: &gpui_kit::WeakEntity<Reader>,
    f: impl Fn(&mut Reader, &mut Window, &mut Context<Reader>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let this = this.clone();
    move |window, cx| {
        this.update(cx, |r, cx| f(r, window, cx)).ok();
    }
}

pub(super) fn render(
    reader: &mut Reader,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> Option<AnyElement> {
    let this = cx.entity().downgrade();
    let close = act(&this, |r, _, cx| r.close_tool(cx));
    Some(match reader.tool.as_ref()? {
        Tool::Headers(h) => headers_dialog(h, &this, theme, close),
        Tool::Block(b) => block_dialog(b, &this, theme, close),
        Tool::Report(r) => report_dialog(r, &this, theme, close),
        Tool::Unsub(u) => unsub_dialog(u, &this, theme, close),
    })
}

fn headers_dialog(
    h: &Headers,
    this: &gpui_kit::WeakEntity<Reader>,
    theme: Theme,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let body = match &h.state {
        Loaded::Loading => LoadState::loading("reader-headers-loading", m::mail_headers_loading())
            .theme(theme)
            .into_any_element(),
        Loaded::Failed(text) => LoadState::error("reader-headers-error", text.clone())
            .on_retry({
                let retry = act(this, |r, window, cx| r.load_original_headers(window, cx));
                move |_, window, cx| retry(window, cx)
            })
            .theme(theme)
            .into_any_element(),
        Loaded::Ready(text) if text.is_empty() => prose(theme)
            .child(Text::new(
                "reader-headers-missing".into(),
                m::mail_headers_missing().into(),
            ))
            .into_any_element(),
        Loaded::Ready(text) => div()
            .px(px(14.0))
            .py(px(12.0))
            .face(Face::new(theme.color(ColorToken::SurfaceMuted)))
            .code(12.0)
            .line_height(relative(1.6))
            .text_color(theme.color(ColorToken::Fg))
            .child(Text::new(
                "reader-headers-text".into(),
                text.replace("\r\n", "\n").into(),
            ))
            .into_any_element(),
    };
    let ready = matches!(h.state, Loaded::Ready(ref t) if !t.is_empty());
    let copied = h.copied > 0;
    let close_button = Button::new("reader-headers-close")
        .variant(Variant::Neutral)
        .label(m::common_close())
        .theme(theme)
        .on_click({
            let close = act(this, |r, _, cx| r.close_tool(cx));
            move |_, window, cx| close(window, cx)
        });
    let copy_button = Button::new("reader-headers-copy")
        .variant(Variant::Primary)
        .icon(if copied {
            IconName::Check
        } else {
            IconName::Copy
        })
        .label(if copied {
            m::common_copied()
        } else {
            m::common_copy()
        })
        .disabled(!ready)
        .theme(theme)
        .on_click({
            let copy = act(this, |r, _, cx| r.copy_headers(cx));
            move |_, window, cx| copy(window, cx)
        });
    Dialog::new("reader-headers")
        .open(true)
        .size(DialogSize::Lg)
        .icon(IconName::Code)
        .title(m::mail_headers_title())
        .when(!h.subject.is_empty(), |d| d.description(h.subject.clone()))
        .theme(theme)
        .on_close(close)
        .child(body)
        .footer(close_button)
        .footer(copy_button)
        .into_any_element()
}

fn block_dialog(
    b: &Block,
    this: &gpui_kit::WeakEntity<Reader>,
    theme: Theme,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let toggle = act(this, |r, _, cx| {
        if let Some(Tool::Block(b)) = &mut r.tool {
            b.move_existing = !b.move_existing;
            cx.notify();
        }
    });
    ConfirmDialog::new(
        "reader-block",
        m::mail_block_title(),
        m::mail_block_confirm(),
    )
    .open(true)
    .icon(IconName::BlockPerson)
    .subtitle(sub_line(&b.name, &b.address))
    .busy(b.busy)
    .error(b.error.clone())
    .theme(theme)
    .child(
        prose(theme)
            .when(b.count > 0, |el| el.mb(px(PARAGRAPH_GAP)))
            .child(Spans::new(&m::mail_block_body(&b.address)).text("body", &theme))
            .child(Text::new(
                "hint".into(),
                m::mail_block_unblock_hint().into(),
            )),
    )
    .when(b.count > 0, |d| {
        d.child(
            Checkbox::new("reader-block-move")
                .checked(b.move_existing)
                .label(m::mail_block_move_existing(b.count as u64))
                .hint(m::desktop_block_move_existing_detail())
                .disabled(b.busy)
                .theme(theme)
                .on_change(move |_, window, cx| toggle(window, cx)),
        )
    })
    .on_confirm(act(this, |r, window, cx| r.confirm_block(window, cx)))
    .on_close(close)
    .into_any_element()
}

fn kind_value(kind: ReportKind) -> &'static str {
    match kind {
        ReportKind::Phishing => "phishing",
        ReportKind::Spam => "spam",
    }
}

fn report_dialog(
    r: &Report,
    this: &gpui_kit::WeakEntity<Reader>,
    theme: Theme,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let hints = [
        (ReportKind::Phishing, m::mail_report_kind_phishing_hint()),
        (ReportKind::Spam, m::mail_report_kind_spam_hint()),
    ]
    .map(|(kind, copy)| {
        div()
            .col_start(1)
            .row_start(1)
            .opacity(if kind == r.kind { 1.0 } else { 0.0 })
            .map(|el| {
                if kind == r.kind {
                    el.child(Text::new("hint".into(), copy.into()))
                } else {
                    el.child(copy)
                }
            })
    });
    let detail: String = if r.sender.is_empty() {
        m::desktop_report_headers_detail().into()
    } else {
        m::desktop_report_headers_detail_sender(&r.sender)
    };
    let pick = {
        let this = this.clone();
        move |value: SharedString, _: &mut Window, cx: &mut App| {
            this.update(cx, |reader, cx| {
                if let Some(Tool::Report(r)) = &mut reader.tool {
                    r.kind = if value.as_ref() == "spam" {
                        ReportKind::Spam
                    } else {
                        ReportKind::Phishing
                    };
                    cx.notify();
                }
            })
            .ok();
        }
    };
    let toggle = act(this, |reader, _, cx| {
        if let Some(Tool::Report(r)) = &mut reader.tool {
            r.include = !r.include;
            cx.notify();
        }
    });
    ConfirmDialog::new(
        "reader-report",
        m::mail_report_title(),
        m::mail_report_confirm(),
    )
    .open(true)
    .danger()
    .icon(IconName::Spam)
    .when(!r.subject.is_empty(), |d| d.subtitle(r.subject.clone()))
    .busy(r.busy)
    .error(r.error.clone())
    .theme(theme)
    .child(prose(theme).child(Text::new("body".into(), m::mail_report_body().into())))
    .child(
        Segmented::new(
            "reader-report-kind",
            vec![
                SegmentOption::new("phishing", m::mail_report_kind_phishing()),
                SegmentOption::new("spam", m::mail_report_kind_spam()),
            ],
        )
        .value(Some(kind_value(r.kind)))
        .size(SegmentedSize::Md)
        .block()
        .label(m::mail_report_reason_aria())
        .disabled(r.busy)
        .theme(theme)
        .on_change(pick),
    )
    .child(
        div()
            .font_family(FONT_SANS.name)
            .text_size(px(12.5 * FONT_SANS.size_adjust))
            .line_height(relative(1.5))
            .text_color(theme.color(ColorToken::FgMuted))
            .grid()
            .grid_cols(1)
            .grid_rows(1)
            .children(hints),
    )
    .child(
        Checkbox::new("reader-report-headers")
            .checked(r.include)
            .label(m::mail_report_include_headers())
            .hint(detail)
            .disabled(r.busy)
            .theme(theme)
            .on_change(move |_, window, cx| toggle(window, cx)),
    )
    .on_confirm(act(this, |reader, window, cx| {
        reader.confirm_report(window, cx)
    }))
    .on_close(close)
    .into_any_element()
}

fn unsub_dialog(
    u: &Unsub,
    this: &gpui_kit::WeakEntity<Reader>,
    theme: Theme,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let (body, confirm) = match &u.method {
        UnsubscribeMethod::OneClick { url, .. } => (
            m::mail_unsub_body_one_click(unsubscribe::host_of(url)),
            m::mail_unsub_confirm(),
        ),
        UnsubscribeMethod::Mailto(target) => (
            m::desktop_unsub_body_mailto(u.from.as_deref().unwrap_or_default(), &target.to),
            m::desktop_unsub_write(),
        ),
        UnsubscribeMethod::Page { url } if u.expired => (
            m::mail_unsub_body_expired(unsubscribe::host_of(url)),
            m::mail_unsub_open_page(),
        ),
        UnsubscribeMethod::Page { url } => (
            m::desktop_unsub_body_page(unsubscribe::host_of(url)),
            m::mail_unsub_open_page(),
        ),
    };
    let no_identity = matches!(u.method, UnsubscribeMethod::Mailto(_)) && u.from.is_none();
    ConfirmDialog::new("reader-unsubscribe", m::mail_unsub_title(&u.name), confirm)
        .open(true)
        .icon(IconName::Unsubscribe)
        .subtitle(sub_line(&u.name, &u.address))
        .busy(u.busy)
        .disabled(no_identity)
        .error(u.error.clone())
        .theme(theme)
        .child(prose(theme).child(Spans::new(&body).text("body", &theme)))
        .on_confirm(act(this, |r, window, cx| r.confirm_unsubscribe(window, cx)))
        .on_close(close)
        .into_any_element()
}
