use std::sync::Arc;

use gpui_kit::{
    App, AppContext, Bounds, Context, Entity, Focusable as _, IntoElement, Pixels, Render, Window,
};
use thelemail_core::Core;
use thelemail_core::api::messages;
use thelemail_core::compose::contacts::RecipientChip;
use thelemail_core::compose::forward::QuoteParts;
use thelemail_core::compose::identities::IdentityKind;
use thelemail_core::compose::reply::{ReplyOrigin, reply_quote};
use thelemail_core::compose::reply_recipients::{
    ReplyLists, ReplyMode, ReplyToParty, drop_reply_to, effective_reply_to, reply_targets,
    switch_reply_mode,
};
use thelemail_core::compose::subjects::reply_subject;
use thelemail_core::compose::threading::ReplyThreadIds;
use thelemail_core::mailbox::body;
use thelemail_core::presence::{self, Announcement};
use thelemail_core::recipient::is_own_recipient;
use thelemail_i18n::m;
use thelemail_mime::Party;
use thelemail_render::RenderOptions;
use thelemail_ui::theme::ActiveTokens;

use super::session::Compose;
use super::view::InlineChrome;

pub struct ReplyStart {
    pub origin: ReplyOrigin,
    pub mode: ReplyMode,
    pub draft_id: Option<String>,
    pub can_archive: bool,
    pub fallback: String,
    pub addressed: Vec<String>,
    pub options: RenderOptions,
    pub focus: bool,
}

pub struct ReplyState {
    pub(super) origin: ReplyOrigin,
    pub(super) mode: ReplyMode,
    pub(super) added: Vec<String>,
    pub(super) notice: Vec<ReplyToParty>,
    pub(super) quote: Option<QuoteParts>,
    pub(super) quote_removed: bool,
    pub(super) show_quote: bool,
    pub(super) ids: Option<ReplyThreadIds>,
    pub(super) can_archive: bool,
    pub(super) archive_after: bool,
    pub(super) ident_init: bool,
    pub(super) focus: bool,
    addressed: Vec<String>,
    announcement: Option<Announcement>,
}

fn chip(p: &Party) -> RecipientChip {
    RecipientChip::from_party(
        Some(p.display.as_str()).filter(|d| !d.is_empty()),
        &p.address,
    )
}

fn chip_email(c: &RecipientChip) -> &str {
    &c.email
}

fn core(cx: &gpui_kit::App) -> Arc<Core> {
    cx.global::<crate::services::Services>().core().clone()
}

impl Compose {
    pub fn new_reply(
        account_id: String,
        start: ReplyStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ReplyStart {
            origin,
            mode,
            draft_id,
            can_archive,
            fallback,
            addressed,
            options,
            focus,
        } = start;
        let opened = draft_id.clone();
        let mut this = Self::build(account_id, draft_id, None, window, cx);
        let mine = this.my_emails(cx);
        let mine = mine.iter().map(String::as_str);
        let targets = reply_targets(&origin.seed, mode, mine.clone());
        let added = match mode {
            ReplyMode::Reply => Vec::new(),
            ReplyMode::All => {
                let plain = reply_targets(&origin.seed, ReplyMode::Reply, mine.clone());
                switch_reply_mode(
                    &ReplyLists {
                        to: plain.to,
                        cc: plain.cc,
                        bcc: Vec::new(),
                    },
                    ReplyMode::All,
                    &origin.seed,
                    mine.clone(),
                    &[],
                    |p: &Party| p.address.as_str(),
                    Party::clone,
                )
                .added
            }
        };
        let notice = effective_reply_to(&origin.seed, mine);
        if opened.is_none() {
            this.to = targets.to.iter().map(chip).collect();
            this.cc = targets.cc.iter().map(chip).collect();
            this.show_cc = !this.cc.is_empty();
        }
        let subject = reply_subject(&origin.subject);
        this.subject
            .update(cx, |s, cx| s.set_value(subject, window, cx));
        this.editor.update(cx, |e, cx| {
            e.set_placeholder(m::mail_compose_write_reply());
            cx.notify();
        });
        this.reply = Some(ReplyState {
            origin,
            mode,
            added,
            notice,
            quote: None,
            quote_removed: false,
            show_quote: false,
            ids: None,
            can_archive,
            archive_after: false,
            ident_init: opened.is_some(),
            focus,
            addressed,
            announcement: None,
        });
        this.load_sources(cx);
        this.load_reply_source(fallback, options, window, cx);
        if let Some(id) = opened {
            core(cx).drafts().claim(&this.account_id, &id);
            this.hydrate(id, window, cx);
        }
        this.sync_tokens(cx);
        if focus {
            this.editor.update(cx, |e, cx| e.focus(window, cx));
        }
        this
    }

    pub(super) fn my_emails(&self, cx: &gpui_kit::App) -> Vec<String> {
        let mut mine: Vec<String> = self
            .addresses(cx)
            .iter()
            .map(|a| a.email.to_lowercase())
            .collect();
        if !self.account_email.is_empty() {
            mine.push(self.account_email.to_lowercase());
        }
        mine
    }

    fn load_reply_source(
        &mut self,
        fallback: String,
        options: RenderOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(reply) = &self.reply else {
            return;
        };
        let seed = reply.origin.seed_id.clone();
        let core = core(cx);
        let account = self.account_id.clone();
        let style = core.account().date_style(&account);
        let work = Self::runtime(cx).spawn(async move {
            let detail = messages::get(core.api(), &account, &seed).await.ok();
            let body = body::load(&core, &account, &seed, options, Default::default())
                .await
                .ok();
            let ids = detail.map(|d| ReplyThreadIds {
                seed_id: seed.clone(),
                external_message_id: d.external_message_id,
                references: d.references,
            });
            (ids, body)
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let Ok((ids, body)) = work.await else {
                return;
            };
            this.update(cx, |this, cx| {
                let Some(reply) = this.reply.as_mut() else {
                    return;
                };
                let (html, text) = body
                    .map(|b| {
                        (
                            b.rendered.content_html.clone(),
                            b.rendered.content_text.clone(),
                        )
                    })
                    .filter(|(h, t)| h.is_some() || t.is_some())
                    .unwrap_or((None, Some(fallback)));
                reply.quote = Some(reply_quote(&reply.origin, html, text, &style));
                if reply.ids.is_none() {
                    reply.ids = ids;
                }
                cx.notify();
            })
            .ok();
        });
        self._tasks.push(task);
    }

    pub(super) fn init_reply_from(&mut self, cx: &mut Context<Self>) {
        let addresses = self.addresses(cx);
        let Some(reply) = self.reply.as_mut() else {
            return;
        };
        if reply.ident_init || addresses.is_empty() {
            return;
        }
        let chosen = reply
            .addressed
            .iter()
            .filter(|a| !a.is_empty())
            .find_map(|candidate| {
                addresses
                    .iter()
                    .find(|a| is_own_recipient(candidate, [a.email.as_str()]))
                    .map(|a| a.email.clone())
            })
            .unwrap_or_else(|| self.account_email.clone());
        reply.ident_init = true;
        self.from_email = Some(chosen);
        self.sync_presence(cx);
    }

    pub(super) fn sync_presence(&mut self, cx: &mut Context<Self>) {
        let alias = self.ident(cx).kind == IdentityKind::Alias;
        let core = core(cx);
        let account = self.account_id.clone();
        let runtime = Self::runtime(cx);
        let Some(reply) = self.reply.as_mut() else {
            return;
        };
        if !alias {
            reply.announcement = None;
        } else if reply.announcement.is_none() {
            let _guard = runtime.enter();
            reply.announcement = Some(presence::announce(&core, &account, &reply.origin.seed_id));
        }
    }

    pub fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.focus(window, cx));
    }

    pub fn caret_in_window(&self, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        let editor = self.editor.read(cx);
        if !editor.focus_handle(cx).is_focused(window) {
            return None;
        }
        editor.caret_bounds()
    }

    pub fn reply_mode(&self) -> Option<ReplyMode> {
        self.reply.as_ref().map(|r| r.mode)
    }

    pub fn set_mode(&mut self, next: ReplyMode, cx: &mut Context<Self>) {
        let mine = self.my_emails(cx);
        let Some(reply) = self.reply.as_mut() else {
            return;
        };
        if reply.mode == next {
            return;
        }
        let switched = switch_reply_mode(
            &ReplyLists {
                to: self.to.clone(),
                cc: self.cc.clone(),
                bcc: self.bcc.clone(),
            },
            next,
            &reply.origin.seed,
            mine.iter().map(String::as_str),
            &reply.added,
            chip_email,
            chip,
        );
        reply.mode = next;
        reply.added = switched.added;
        self.to = switched.to;
        self.cc = switched.cc;
        if !self.cc.is_empty() {
            self.show_cc = true;
        }
        self.sync_tokens(cx);
        self.touched(cx);
    }

    pub(super) fn reply_to_sender(&mut self, cx: &mut Context<Self>) {
        let mine = self.my_emails(cx);
        let Some(reply) = self.reply.as_mut() else {
            return;
        };
        let dropped = drop_reply_to(
            (&self.to, &self.cc),
            reply.mode,
            &reply.origin.seed,
            mine.iter().map(String::as_str),
            &reply.added,
            chip_email,
            chip,
        );
        reply.added = dropped.added;
        reply.origin.seed = dropped.seed;
        reply.notice.clear();
        self.to = dropped.to;
        self.cc = dropped.cc;
        self.sync_tokens(cx);
        self.touched(cx);
    }

    pub(super) fn toggle_quote(&mut self, cx: &mut Context<Self>) {
        if let Some(reply) = self.reply.as_mut() {
            reply.show_quote = !reply.show_quote;
        } else if let Some(forward) = self.forward.as_mut() {
            forward.show_quote = !forward.show_quote;
        }
        cx.notify();
    }

    pub(super) fn remove_quote(&mut self, cx: &mut Context<Self>) {
        if let Some(reply) = self.reply.as_mut() {
            reply.quote_removed = true;
            reply.show_quote = false;
        } else if let Some(forward) = self.forward.as_mut() {
            forward.quote_removed = true;
            forward.show_quote = false;
        }
        self.touched(cx);
    }

    pub(super) fn quote_shown(&self) -> Option<(&QuoteParts, bool)> {
        match (&self.reply, &self.forward) {
            (Some(r), _) if !r.quote_removed => r.quote.as_ref().map(|q| (q, r.show_quote)),
            (None, Some(f)) if !f.quote_removed => f.quote.as_ref().map(|q| (q, f.show_quote)),
            _ => None,
        }
    }

    pub(super) fn send_reply(
        &mut self,
        archive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reply) = self.reply.as_mut() {
            reply.archive_after = archive && reply.can_archive;
        }
        self.run_send(None, window, cx);
    }
}

pub struct ReplyView {
    compose: Entity<Compose>,
    chrome: InlineChrome,
}

impl ReplyView {
    pub fn new(compose: Entity<Compose>, cx: &mut gpui_kit::App) -> Entity<Self> {
        cx.new(|cx| {
            cx.observe(&compose, |_, _, cx| cx.notify()).detach();
            Self {
                compose,
                chrome: InlineChrome::default(),
            }
        })
    }

    pub fn set_chrome(&mut self, chrome: InlineChrome, cx: &mut Context<Self>) {
        if self.chrome != chrome {
            self.chrome = chrome;
            cx.notify();
        }
    }
}

impl Render for ReplyView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let chrome = self.chrome.clone();
        self.compose
            .update(cx, |c, cx| c.render_inline(chrome, theme, window, cx))
    }
}
