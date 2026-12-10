use std::cell::Cell;
use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Pixels,
    Styled, Subscription, Task, Window, canvas, div, point,
};
use thelemail_core::compose::reply::{parse_mode, reply_fallback_text, reply_origin};
use thelemail_core::compose::reply_recipients::ReplyMode;
use thelemail_core::mailbox::{self, present};
use thelemail_core::presence;
use thelemail_core::realtime::Hint;
use thelemail_i18n::m;
use thelemail_ui::motion::{EASE_OUT, MotionHandle, SLOW, Spec};
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::state::Resource;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;

use super::{BodyState, Reader, ThreadState, actions};
use crate::mail::compose::{
    Compose, ComposeEvent, ForwardStart, InlineChrome, ReplyStart, ReplyView,
};
use crate::services::Services;

const PANE_MIN: f32 = 360.0;
const PANE_MAX: f32 = 520.0;
const PANE_SHARE: f32 = 0.38;
const PANE_TOGGLE_AT: f32 = 860.0;
const REVEAL_MARGIN: f32 = 24.0;
const GLIDE: Spec = Spec::new(SLOW, EASE_OUT);

pub(super) struct Glide {
    motion: MotionHandle,
    last: f32,
}

pub enum ForwardOpen {
    Draft(String),
    Fresh(Box<ForwardStart>),
}

pub(super) struct ReplyBox {
    id: String,
    thread: String,
    compose: Entity<Compose>,
    view: Entity<ReplyView>,
    expanded: bool,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    _events: Subscription,
}

#[derive(Default)]
pub(super) struct Presence {
    line: Option<String>,
    generation: u64,
    task: Option<Task<()>>,
}

fn pane_on(cx: &App) -> bool {
    cx.global::<Services>()
        .core()
        .settings()
        .current()
        .reply_pane
}

fn save_pane(on: bool, cx: &mut App) {
    let core = cx.global::<Services>().core().clone();
    if !core.settings().edit(|s| s.reply_pane = on) {
        return;
    }
    cx.global::<Services>().runtime().spawn_blocking(move || {
        if let Err(err) = core.settings().save() {
            tracing::warn!("reader: reply pane not saved: {err}");
        }
    });
}

impl Reader {
    pub fn reply(&mut self, mode: ReplyMode, window: &mut Window, cx: &mut Context<Self>) {
        if !present::caps_for(&self.folder).reply
            || crate::lifecycle::grace::blocked(&self.account_id, window, cx)
        {
            return;
        }
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if let Some(open_box) = self.reply.as_ref().filter(|b| b.id == open.id) {
            let compose = open_box.compose.clone();
            compose.update(cx, |c, cx| {
                if c.reply_mode() != Some(mode) {
                    c.set_mode(mode, cx);
                }
                c.focus_editor(window, cx);
            });
            self.reveal_reply = true;
            cx.notify();
            return;
        }
        if matches!(open.thread, ThreadState::Pending) || open.row.is_none() {
            open.want_reply = Some(mode);
            return;
        }
        open.reply_checked = true;
        self.reveal_reply = true;
        let draft = Self::core(cx)
            .drafts()
            .for_source(&self.account_id, &open.id, false);
        match draft {
            Some(draft) => {
                let mode = draft
                    .reply
                    .as_ref()
                    .and_then(|r| parse_mode(&r.mode))
                    .unwrap_or(mode);
                self.open_reply(mode, Some(draft.id), true, window, cx);
            }
            None => self.open_reply(mode, None, true, window, cx),
        }
    }

    pub fn forward_target(&self, cx: &App) -> Option<ForwardOpen> {
        if !present::caps_for(&self.folder).reply {
            return None;
        }
        let open = self.open.as_ref()?;
        if let Some(draft) = Self::core(cx)
            .drafts()
            .for_source(&self.account_id, &open.id, true)
        {
            return Some(ForwardOpen::Draft(draft.id));
        }
        let start = self.reply_start(ReplyMode::Reply, None, false, cx)?;
        let seed_row = open
            .thread()
            .and_then(|t| t.entries.last())
            .map(|e| e.row.clone())
            .or_else(|| open.row.clone());
        Some(ForwardOpen::Fresh(Box::new(ForwardStart {
            source_id: start.origin.source_id,
            seed_id: start.origin.seed_id,
            seed_row,
            addressed: start.addressed,
            options: start.options,
        })))
    }

    pub fn reply_workspace(&self) -> bool {
        self.reply.as_ref().is_some_and(|b| b.expanded)
    }

    pub(super) fn ensure_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if open.reply_checked || matches!(open.thread, ThreadState::Pending) || open.row.is_none() {
            return;
        }
        if let Some(mode) = open.want_reply.take() {
            self.reply(mode, window, cx);
            return;
        }
        let core = Self::core(cx);
        let drafts = core.drafts();
        if matches!(
            drafts.get(&self.account_id),
            Resource::NotLoaded | Resource::Loading
        ) {
            return;
        }
        open.reply_checked = true;
        if self.reply.is_some() || !present::caps_for(&self.folder).reply {
            return;
        }
        let Some(draft) = drafts.for_source(&self.account_id, &open.id, false) else {
            return;
        };
        let mode = draft
            .reply
            .as_ref()
            .and_then(|r| parse_mode(&r.mode))
            .unwrap_or(ReplyMode::Reply);
        self.open_reply(mode, Some(draft.id), false, window, cx);
    }

    fn open_reply(
        &mut self,
        mode: ReplyMode,
        draft_id: Option<String>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(start) = self.reply_start(mode, draft_id, focus, cx) else {
            return;
        };
        let Some((id, thread)) = self.open.as_ref().map(|o| {
            let thread = o.row.as_ref().map_or(o.id.as_str(), |r| r.thread_key());
            (o.id.clone(), thread.to_owned())
        }) else {
            return;
        };
        let account = self.account_id.clone();
        let compose = cx.new(|cx| Compose::new_reply(account, start, window, cx));
        let view = ReplyView::new(compose.clone(), cx);
        let events = cx.subscribe_in(&compose, window, |this, _, event, window, cx| {
            this.on_reply_event(event, window, cx)
        });
        self.reply = Some(ReplyBox {
            id,
            thread,
            compose,
            view,
            expanded: false,
            bounds: Rc::default(),
            _events: events,
        });
        cx.notify();
    }

    fn reply_start(
        &self,
        mode: ReplyMode,
        draft_id: Option<String>,
        focus: bool,
        cx: &App,
    ) -> Option<ReplyStart> {
        let open = self.open.as_ref()?;
        let entries = open
            .thread()
            .map(|t| t.entries.as_slice())
            .unwrap_or_default();
        let row = open.row.clone()?;
        let row = match entries.iter().find(|e| e.row.id == row.id) {
            Some(entry) if row.is_fallback() && !entry.row.is_fallback() => entry.row.clone(),
            _ => row,
        };
        let last = entries.last();
        let own_name = Self::core(cx)
            .account()
            .profile(&self.account_id)
            .data()
            .map(|p| {
                if p.full_name.trim().is_empty() {
                    p.email.clone()
                } else {
                    p.full_name.clone()
                }
            })
            .unwrap_or_default();
        let origin = reply_origin(&row, last, &own_name);
        let seed_text = match open.bodies.get(&origin.seed_id) {
            Some(BodyState::Ready(body)) => body.rendered.content_text.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let fallback = reply_fallback_text(&[
            &seed_text,
            last.map_or("", |e| e.row.snippet.as_str()),
            &row.snippet,
        ]);
        let mut addressed: Vec<String> = Vec::new();
        addressed.extend(last.and_then(|e| e.delivered_to.clone()));
        addressed.extend(
            entries
                .iter()
                .find(|e| e.row.id == row.id)
                .and_then(|e| e.delivered_to.clone()),
        );
        addressed.extend(entries.iter().filter_map(|e| e.delivered_to.clone()));
        addressed.push(last.map_or(row.from_addr.clone(), |e| e.row.from_addr.clone()));
        addressed.push(row.from_addr.clone());
        addressed.extend(origin.seed.recipients.iter().map(|r| r.address.clone()));
        addressed.extend(row.recipients.iter().map(|r| r.address.clone()));
        addressed.extend(
            entries
                .iter()
                .flat_map(|e| e.row.recipients.iter().map(|r| r.address.clone())),
        );
        Some(ReplyStart {
            origin,
            mode,
            draft_id,
            can_archive: present::caps_for(&self.folder).archive,
            fallback,
            addressed,
            options: self.render_options(cx),
            focus,
        })
    }

    fn on_reply_event(
        &mut self,
        event: &ComposeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposeEvent::Close => {
                self.reply = None;
                window.focus(&self.heading, cx);
            }
            ComposeEvent::Expand(next) => {
                if let Some(open_box) = self.reply.as_mut() {
                    open_box.expanded = *next;
                }
            }
            ComposeEvent::Pane(next) => save_pane(*next, cx),
            ComposeEvent::Typed => self.follow_caret(window, cx),
            ComposeEvent::Sent { archive, .. } => {
                let sent = self.reply.take();
                window.focus(&self.heading, cx);
                let core = Self::core(cx);
                let ids = sent.map(|b| {
                    let conversation = core
                        .mailbox()
                        .find_thread(&self.account_id, &b.thread)
                        .map_or_else(|| b.id.clone(), |row| row.id);
                    (b.id, conversation)
                });
                {
                    let _guard = cx.global::<Services>().runtime().enter();
                    mailbox::refresh_soon(&core, &self.account_id);
                }
                match ids {
                    Some((open, conversation)) if *archive => {
                        actions::archive_replied(self, &open, &conversation, window, cx)
                    }
                    _ => {
                        Toasts::push(window, cx, Toast::success(m::mail_toast_reply_sent()));
                        self.refresh_thread(cx);
                    }
                }
            }
            ComposeEvent::Focus | ComposeEvent::Minimize => {}
        }
        cx.notify();
    }

    pub(super) fn drop_reply(&mut self) {
        self.reply = None;
        self.presence = Presence::default();
    }

    pub(super) fn sync_reply(&mut self, cx: &mut Context<Self>) {
        let Some(open_box) = &self.reply else {
            self.column = None;
            return;
        };
        let toggle = self.width >= PANE_TOGGLE_AT;
        let pane = pane_on(cx);
        self.column = (open_box.expanded && pane && toggle)
            .then(|| (self.width * PANE_SHARE).clamp(PANE_MIN, PANE_MAX));
        let chrome = InlineChrome {
            expanded: open_box.expanded,
            pane,
            pane_toggle: toggle,
            presence: self.presence.line.clone(),
        };
        open_box.view.update(cx, |v, cx| v.set_chrome(chrome, cx));
    }

    pub(super) fn hides_conversation(&self) -> bool {
        self.reply_workspace() && self.column.is_none()
    }

    pub(super) fn column_width(&self) -> f32 {
        self.column.unwrap_or(self.width)
    }

    pub(super) fn inline_reply(&self) -> Option<AnyElement> {
        self.reply.as_ref().filter(|b| !b.expanded).map(|b| {
            let bounds = b.bounds.clone();
            div()
                .relative()
                .child(b.view.clone())
                .child(
                    canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .into_any_element()
        })
    }

    fn reveal_target(&self) -> Option<f32> {
        let area = self.reply.as_ref().filter(|b| !b.expanded)?.bounds.get()?;
        let viewport = self.scroll.bounds();
        let view_h = f32::from(viewport.size.height);
        let top = f32::from(area.origin.y - viewport.origin.y);
        let height = f32::from(area.size.height);
        let wanted = if height + REVEAL_MARGIN * 2.0 > view_h {
            REVEAL_MARGIN
        } else {
            view_h - REVEAL_MARGIN - height
        };
        let current = f32::from(self.scroll.offset().y);
        let max = f32::from(self.scroll.max_offset().y);
        Some((current + wanted - top).clamp(-max, 0.0))
    }

    pub(super) fn step_reveal(&mut self, window: &mut Window) {
        if !self.reveal_reply {
            return;
        }
        if !self.reply.as_ref().is_some_and(|b| !b.expanded) {
            self.reveal_reply = false;
            return;
        }
        if self.reveal_target().is_none() {
            window.request_animation_frame();
            return;
        }
        self.reveal_reply = false;
        let current = f32::from(self.scroll.offset().y);
        self.glide = Some(Glide {
            motion: MotionHandle::at(current),
            last: current,
        });
    }

    pub(super) fn step_glide(&mut self, window: &mut Window, cx: &App) {
        let Some(target) = self.glide.as_ref().and_then(|_| self.reveal_target()) else {
            self.glide = None;
            return;
        };
        let offset = self.scroll.offset();
        let Some(glide) = self.glide.as_mut() else {
            return;
        };
        if (f32::from(offset.y) - glide.last).abs() > 1.0 {
            self.glide = None;
            return;
        }
        let sample = glide.motion.sample(target, GLIDE, window, cx);
        glide.last = sample.value;
        self.scroll
            .set_offset(point(offset.x, gpui_kit::px(sample.value)));
        if sample.settled && (sample.value - target).abs() < 0.5 {
            self.glide = None;
        } else {
            window.request_animation_frame();
        }
    }

    fn follow_caret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(compose) = self
            .reply
            .as_ref()
            .filter(|b| !b.expanded)
            .map(|b| b.compose.clone())
        else {
            return;
        };
        let reader = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let Some(caret) = compose.read(cx).caret_in_window(window, cx) else {
                return;
            };
            reader
                .update(cx, |reader, cx| {
                    reader.glide = None;
                    reader.scroll_into_view(caret.origin.y, f32::from(caret.size.height), cx);
                })
                .ok();
        });
    }

    pub(super) fn workspace(&self, content: AnyElement, theme: Theme) -> AnyElement {
        let Some(open_box) = self.reply.as_ref().filter(|b| b.expanded) else {
            return content;
        };
        let view = open_box.view.clone();
        match self.column {
            Some(width) => div()
                .size_full()
                .flex()
                .child(
                    div()
                        .flex_none()
                        .w(px(width))
                        .h_full()
                        .border_r_1()
                        .border_color(theme.color(ColorToken::Border))
                        .child(content),
                )
                .child(div().flex_1().min_w_0().h_full().child(view))
                .into_any_element(),
            None => div().size_full().child(view).into_any_element(),
        }
    }

    pub(super) fn presence_line(&self) -> Option<String> {
        self.presence.line.clone()
    }

    fn shares_addresses(&self, cx: &App) -> bool {
        Self::core(cx)
            .addresses()
            .get(&self.account_id)
            .data()
            .is_some_and(|list| list.iter().any(|a| a.shared))
    }

    pub(super) fn watch_presence(&mut self, cx: &mut Context<Self>) {
        self.presence.generation += 1;
        self.presence.task = None;
        let Some(id) = self.open.as_ref().map(|o| o.id.clone()) else {
            self.presence.line = None;
            return;
        };
        if !self.shares_addresses(cx) {
            self.presence.line = None;
            return;
        }
        let generation = self.presence.generation;
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let work = cx.global::<Services>().runtime().spawn({
            let core = core.clone();
            let account = account.clone();
            async move { presence::fetch(&core, &account, &id).await }
        });
        self.presence.task = Some(cx.spawn(async move |this, cx| {
            let Ok(entries) = work.await else {
                return;
            };
            let wait = presence::recheck_after(&entries, jiff::Timestamp::now().as_millisecond());
            let line = presence::line_for(&core, &account, &entries);
            let current = this
                .update(cx, |this, cx| {
                    if this.presence.generation != generation {
                        return false;
                    }
                    if this.presence.line != line {
                        this.presence.line = line;
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false);
            let Some(wait) = wait.filter(|_| current) else {
                return;
            };
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                if this.presence.generation == generation {
                    this.watch_presence(cx);
                }
            });
        }));
    }

    pub(super) fn presence_hint(&mut self, hint: &Hint, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let thread = open.thread().and_then(|t| t.root.clone());
        if presence::hint_matches(hint, &open.id, thread.as_deref()) {
            self.watch_presence(cx);
        }
    }
}
