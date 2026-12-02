use std::sync::Arc;

use gpui_kit::{App, Context, Window};
use thelemail_core::Core;
use thelemail_core::api::messages;
use thelemail_core::attachments as att;
use thelemail_core::compose::forward::{QuoteParts, forward_fallback_text, forward_quote};
use thelemail_core::compose::subjects::forward_subject;
use thelemail_core::compose::threading::ReplyThreadIds;
use thelemail_core::compose::upload::Source;
use thelemail_core::mailbox::{MailRow, body};
use thelemail_core::recipient::is_own_recipient;
use thelemail_i18n::dates::DateStyle;
use thelemail_i18n::m;
use thelemail_mime::Disposition;
use thelemail_render::RenderOptions;

use super::session::Compose;

pub struct ForwardStart {
    pub source_id: String,
    pub seed_id: String,
    pub seed_row: Option<MailRow>,
    pub addressed: Vec<String>,
    pub options: RenderOptions,
}

pub struct ForwardState {
    pub(super) source: String,
    pub(super) seed: String,
    pub(super) quote: Option<QuoteParts>,
    pub(super) quote_removed: bool,
    pub(super) show_quote: bool,
    pub(super) ids: Option<ReplyThreadIds>,
}

impl ForwardState {
    pub(super) fn new(source: String, seed: String, quote_removed: bool) -> Self {
        Self {
            source,
            seed,
            quote: None,
            quote_removed,
            show_quote: false,
            ids: None,
        }
    }
}

struct Loaded {
    ids: Option<ReplyThreadIds>,
    quote: QuoteParts,
    files: Option<(Vec<Source>, bool)>,
}

fn core(cx: &App) -> Arc<Core> {
    cx.global::<crate::services::Services>().core().clone()
}

async fn reattach(
    core: &Arc<Core>,
    account: &str,
    seed: &str,
    detail: &messages::MessageDetail,
) -> (Vec<Source>, bool) {
    let Ok(items) = att::list(core, account, seed, &detail.attachments, true).await else {
        return (Vec::new(), !detail.attachments.is_empty());
    };
    let mut sources = Vec::new();
    let mut failed = false;
    for item in items.iter().filter(|i| i.listed()) {
        match att::frame(core, account, seed, item).await {
            Ok(frame) => sources.push(Source {
                filename: frame.header.filename.clone(),
                content_type: frame.header.content_type.clone(),
                disposition: Disposition::Attachment,
                content_id: None,
                bytes: Arc::new(frame.payload.clone()),
            }),
            Err(_) => failed = true,
        }
    }
    (sources, failed)
}

impl Compose {
    pub fn forwards(&self, source: &str, seed: &str) -> bool {
        self.forward
            .as_ref()
            .is_some_and(|f| f.source == source && f.seed == seed)
    }

    pub fn new_forward(
        account_id: String,
        start: ForwardStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::build(account_id, None, None, window, cx);
        let subject = forward_subject(start.seed_row.as_ref().map_or("", |r| r.subject.as_str()));
        this.subject
            .update(cx, |s, cx| s.set_value(subject, window, cx));
        this.forward = Some(ForwardState::new(start.source_id, start.seed_id, false));
        this.forward_from = start.addressed;
        this.editor.update(cx, |e, cx| {
            e.set_placeholder(m::mail_compose_add_note());
            cx.notify();
        });
        this.load_sources(cx);
        this.load_forward(start.seed_row, start.options, true, window, cx);
        this.to_input.update(cx, |i, cx| i.focus(window, cx));
        this
    }

    pub(super) fn reopen_forward(
        &mut self,
        source: String,
        seed: String,
        quote_removed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.forward.is_some() {
            return;
        }
        let row = core(cx).mailbox().find_any(&self.account_id, &seed);
        self.forward = Some(ForwardState::new(source, seed, quote_removed));
        self.editor.update(cx, |e, cx| {
            e.set_placeholder(m::mail_compose_add_note());
            cx.notify();
        });
        let options = RenderOptions {
            strip_tracking: self.settings(cx).privacy.strip_tracking_params,
            utc_offset_seconds: jiff::ZonedDateTime::now().offset().seconds(),
        };
        self.load_forward(row, options, false, window, cx);
    }

    pub(super) fn init_forward_from(&mut self, cx: &mut Context<Self>) {
        if self.forward_from.is_empty() || self.from_email.is_some() {
            return;
        }
        let addresses = self.addresses(cx);
        if addresses.is_empty() {
            return;
        }
        let candidates = std::mem::take(&mut self.forward_from);
        self.from_email = candidates
            .iter()
            .filter(|a| !a.is_empty())
            .find_map(|candidate| {
                addresses
                    .iter()
                    .find(|a| is_own_recipient(candidate, [a.email.as_str()]))
                    .map(|a| a.email.clone())
            });
    }

    fn load_forward(
        &mut self,
        row: Option<MailRow>,
        options: RenderOptions,
        fresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(forward) = &self.forward else {
            return;
        };
        let seed = forward.seed.clone();
        let core = core(cx);
        let account = self.account_id.clone();
        let own_name = self
            .full_name
            .clone()
            .unwrap_or_else(|| self.account_email.clone());
        let localization = self.settings(cx).localization;
        let work = Self::runtime(cx).spawn(async move {
            let style = DateStyle::current(localization.date_format, localization.time_format);
            let now = jiff::Timestamp::now().as_millisecond();
            let fallback =
                forward_fallback_text(&[], row.as_ref().map_or("", |r| r.snippet.as_str()));
            let detail = messages::get(core.api(), &account, &seed).await.ok();
            let rendered = body::load(&core, &account, &seed, options, Default::default())
                .await
                .ok()
                .map(|b| {
                    (
                        b.rendered.content_html.clone(),
                        b.rendered.content_text.clone(),
                    )
                })
                .filter(|(h, t)| h.is_some() || t.is_some());
            let quote = match rendered {
                Some((html, text)) => {
                    forward_quote(row.as_ref(), &own_name, html, text, now, &style)
                }
                None => forward_quote(row.as_ref(), &own_name, None, Some(fallback), now, &style),
            };
            let files = match (&detail, fresh) {
                (Some(detail), true) => Some(reattach(&core, &account, &seed, detail).await),
                _ => None,
            };
            let ids = detail.map(|d| ReplyThreadIds {
                seed_id: seed.clone(),
                external_message_id: d.external_message_id,
                references: d.references,
            });
            Loaded { ids, quote, files }
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let Ok(loaded) = work.await else {
                return;
            };
            this.update(cx, |this, cx| {
                let Some(forward) = this.forward.as_mut() else {
                    return;
                };
                forward.quote = Some(loaded.quote);
                if forward.ids.is_none() {
                    forward.ids = loaded.ids;
                }
                if let Some((sources, failed)) = loaded.files {
                    if !sources.is_empty() {
                        this.attachments.update(cx, |a, cx| a.restore(sources, cx));
                    }
                    if failed {
                        let text = m::mail_compose_att_reattach_failed().to_owned();
                        this.attachments.update(cx, |a, cx| a.set_error(text, cx));
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self._tasks.push(task);
    }
}
