mod attachments;
mod forward;
mod from;
mod reply;
mod schedule;
mod session;
mod view;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Corners, ElementId, Entity, FocusHandle,
    InteractiveElement, IntoElement, ParentElement, Render, Styled, Subscription, Window, div,
};
use thelemail_core::scheduled;
use thelemail_i18n::m;
use thelemail_render::Mailto;
use thelemail_ui::motion::{COMPOSE_IN, CROSSFADE, Moving as _};
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::shape::CornerRadii as _;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, ShadowToken};
use thelemail_ui::zoom::px;

pub use forward::ForwardStart;
pub use reply::{ReplyStart, ReplyView};
pub use session::{Compose, ComposeEvent};
pub use view::{InlineChrome, View};

use crate::services::Services;
use thelemail_i18n::dates::format_when_long;

const FLOAT_W: f32 = 600.0;
const FLOAT_H: f32 = 640.0;
const FLOAT_MARGIN: f32 = 72.0;
const EDGE: f32 = 32.0;
const GAP: f32 = 12.0;
const DOCK_H: f32 = 40.0;
const DOCK_W: f32 = 250.0;
const DOCK_W_FLAG: f32 = 330.0;
const DOCK_MIN: f32 = 160.0;
const STACK_PAD: f32 = 46.0;
const RADIUS: f32 = 12.0;

struct Session {
    key: u32,
    compose: Entity<Compose>,
    return_focus: Option<FocusHandle>,
    _events: Subscription,
}

pub struct ComposeHost {
    account_id: String,
    sessions: Vec<Session>,
    focused: Option<u32>,
    expanded: bool,
    next: u32,
    fallback: FocusHandle,
}

pub fn new(account_id: String, fallback: FocusHandle, cx: &mut App) -> Entity<ComposeHost> {
    let expanded = cx
        .global::<Services>()
        .core()
        .settings()
        .current()
        .compose_expanded;
    cx.new(|_| ComposeHost {
        account_id,
        sessions: Vec::new(),
        focused: None,
        expanded,
        next: 0,
        fallback,
    })
}

fn save_expanded(expanded: bool, cx: &mut App) {
    let core = cx.global::<Services>().core().clone();
    cx.global::<Services>().runtime().spawn_blocking(move || {
        if core.settings().edit(|s| s.compose_expanded = expanded)
            && let Err(err) = core.settings().save()
        {
            tracing::warn!("compose: expanded state not saved: {err}");
        }
    });
}

impl ComposeHost {
    pub fn covers(&self) -> bool {
        self.expanded && self.focused.is_some()
    }

    pub fn dock_band(&self) -> f32 {
        let docked = self.sessions.iter().any(|s| Some(s.key) != self.focused);
        if docked { DOCK_H } else { 0.0 }
    }

    pub fn open_new(
        &mut self,
        prefill: Option<Mailto>,
        from: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::lifecycle::grace::blocked(&self.account_id, window, cx) {
            return;
        }
        self.add(None, prefill, from, window, cx);
    }

    pub fn open_draft(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if crate::lifecycle::grace::blocked(&self.account_id, window, cx) {
            return;
        }
        let open = self
            .sessions
            .iter()
            .find(|s| s.compose.read(cx).draft_id.as_deref() == Some(id.as_str()))
            .map(|s| (s.key, s.compose.read(cx).focus.clone()));
        match open {
            Some((key, focus)) => {
                self.focused = Some(key);
                window.focus(&focus, cx);
                cx.notify();
            }
            None => self.add(Some(id), None, None, window, cx),
        }
    }

    pub fn is_draft_open(&self, id: &str, cx: &App) -> bool {
        self.sessions
            .iter()
            .any(|s| s.compose.read(cx).draft_id.as_deref() == Some(id))
    }

    pub fn close_draft(&mut self, id: &str, cx: &mut Context<Self>) {
        let open: Vec<Entity<Compose>> = self
            .sessions
            .iter()
            .filter(|s| s.compose.read(cx).draft_id.as_deref() == Some(id))
            .map(|s| s.compose.clone())
            .collect();
        for compose in open {
            compose.update(cx, |c, cx| c.drop_draft(cx));
        }
    }

    pub fn open_forward(
        &mut self,
        start: ForwardStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::lifecycle::grace::blocked(&self.account_id, window, cx) {
            return;
        }
        let open = self
            .sessions
            .iter()
            .find(|s| {
                s.compose
                    .read(cx)
                    .forwards(&start.source_id, &start.seed_id)
            })
            .map(|s| (s.key, s.compose.read(cx).focus.clone()));
        if let Some((key, focus)) = open {
            self.focused = Some(key);
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        self.insert(
            move |account, window, cx| Compose::new_forward(account, start, window, cx),
            window,
            cx,
        );
    }

    fn add(
        &mut self,
        draft_id: Option<String>,
        prefill: Option<Mailto>,
        from: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert(
            move |account, window, cx| Compose::new(account, draft_id, prefill, from, window, cx),
            window,
            cx,
        );
    }

    fn insert(
        &mut self,
        make: impl FnOnce(String, &mut Window, &mut Context<Compose>) -> Compose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.next += 1;
        let key = self.next;
        let return_focus = window.focused(cx);
        let account = self.account_id.clone();
        let compose = cx.new(|cx| make(account, window, cx));
        let events = cx.subscribe_in(&compose, window, move |this, _, event, window, cx| {
            this.on_event(key, event, window, cx)
        });
        self.sessions.push(Session {
            key,
            compose,
            return_focus,
            _events: events,
        });
        self.focused = Some(key);
        cx.notify();
    }

    fn on_event(
        &mut self,
        key: u32,
        event: &ComposeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposeEvent::Focus => {
                self.focused = Some(key);
                if let Some(session) = self.sessions.iter().find(|s| s.key == key) {
                    let handle = session.compose.read(cx).focus.clone();
                    window.focus(&handle, cx);
                }
            }
            ComposeEvent::Minimize => {
                if self.focused == Some(key) {
                    self.focused = None;
                }
                self.restore_focus(key, window, cx);
            }
            ComposeEvent::Expand(next) => {
                self.focused = Some(key);
                if self.expanded != *next {
                    self.expanded = *next;
                    save_expanded(*next, cx);
                }
            }
            ComposeEvent::Close => self.remove(key, window, cx),
            ComposeEvent::Pane(_) | ComposeEvent::Typed => {}
            ComposeEvent::Sent { scheduled_at, .. } => {
                self.remove(key, window, cx);
                let core = cx.global::<Services>().core().clone();
                let text = match scheduled_at {
                    Some(when) => {
                        if let Ok(stamp) = when.parse::<jiff::Timestamp>() {
                            let style = core.account().date_style(&self.account_id);
                            m::mail_toast_scheduled(format_when_long(
                                stamp.as_millisecond(),
                                jiff::Timestamp::now().as_millisecond(),
                                &style,
                            ))
                        } else {
                            m::mail_toast_sent().to_owned()
                        }
                    }
                    None => m::mail_toast_sent().to_owned(),
                };
                if scheduled_at.is_some() {
                    let account = self.account_id.clone();
                    let _guard = cx.global::<Services>().runtime().enter();
                    scheduled::refresh(&core, &account);
                }
                Toasts::push(window, cx, Toast::success(text));
            }
        }
        cx.notify();
    }

    fn remove(&mut self, key: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.sessions.iter().position(|s| s.key == key) else {
            return;
        };
        self.restore_focus(key, window, cx);
        self.sessions.remove(index);
        if self.focused == Some(key) {
            self.focused = None;
        }
        cx.notify();
    }

    fn restore_focus(&self, key: u32, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self
            .sessions
            .iter()
            .find(|s| s.key == key)
            .and_then(|s| s.return_focus.clone())
            .filter(|h| {
                !self
                    .sessions
                    .iter()
                    .any(|s| s.compose.read(cx).focus.contains(h, window))
            })
            .unwrap_or_else(|| self.fallback.clone());
        window.focus(&handle, cx);
    }

    fn frame(theme: Theme) -> gpui_kit::Div {
        div()
            .bg(theme.color(ColorToken::Surface))
            .border_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .shadow(theme.shadow(ShadowToken::Lg))
            .overflow_hidden()
    }

    fn dock(&self, session: &Session, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let flagged = session.compose.read(cx).attention(cx).is_some();
        let bar = session.compose.update(cx, |c, cx| c.render_dock(theme, cx));
        Self::frame(theme)
            .id(ElementId::Name(
                format!("compose-dock-{}", session.key).into(),
            ))
            .flex_none()
            .w(px(if flagged { DOCK_W_FLAG } else { DOCK_W }))
            .min_w(px(DOCK_MIN))
            .flex_shrink(1.0)
            .h(px(DOCK_H))
            .corners(Corners {
                top_left: px(RADIUS),
                top_right: px(RADIUS),
                bottom_left: px(0.0),
                bottom_right: px(0.0),
            })
            .child(bar)
            .into_any_element()
    }
}

impl Render for ComposeHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let viewport = window.viewport_size();
        let height = (thelemail_ui::zoom::unzoom(viewport.height) - FLOAT_MARGIN).min(FLOAT_H);
        let focused = self.focused;
        let expanded = self.expanded;
        let mut bars: Vec<AnyElement> = Vec::new();
        let mut float: Option<AnyElement> = None;
        let mut full: Option<AnyElement> = None;
        let stacked = self.sessions.len() > 1;
        for index in 0..self.sessions.len() {
            let key = self.sessions[index].key;
            if Some(key) != focused {
                let bar = self.dock(&self.sessions[index], theme, cx);
                bars.push(bar);
                continue;
            }
            let compose = self.sessions[index].compose.clone();
            let view = if expanded {
                View::Expanded
            } else {
                View::Float
            };
            let body = compose.update(cx, |c, cx| c.render_window(view, theme, window, cx));
            let id = ElementId::Name(format!("compose-{key}").into());
            let focus = compose.read(cx).focus.clone();
            let actions = compose.downgrade();
            let send = actions.clone();
            let escape = actions.clone();
            let close = actions.clone();
            let keys = actions.clone();
            let shell = div()
                .id(id.clone())
                .key_context("Compose")
                .track_focus(&focus)
                .size_full()
                .on_action(move |_: &SendMessage, window, cx| {
                    send.update(cx, |c, cx| c.run_send(None, window, cx)).ok();
                })
                .on_action(move |_: &CloseCompose, window, cx| {
                    escape
                        .update(cx, |c, cx| {
                            if c.from_open || c.send_menu {
                                c.from_open = false;
                                c.send_menu = false;
                                cx.notify();
                            } else if c.session.error().is_none() {
                                c.close_keeping_draft(window, cx);
                            }
                        })
                        .ok();
                })
                .on_action(move |_: &crate::menus::CloseWindow, window, cx| {
                    close
                        .update(cx, |c, cx| {
                            if c.session.error().is_none() {
                                c.close_keeping_draft(window, cx);
                            }
                        })
                        .ok();
                })
                .on_key_down(move |event, window, cx| {
                    keys.update(cx, |c, cx| c.sender_key(event, window, cx))
                        .ok();
                })
                .child(body);
            if expanded {
                let look = CROSSFADE.sample(
                    ElementId::NamedChild(id.clone().into(), "fade".into()),
                    true,
                    window,
                    cx,
                );
                full = Some(
                    Self::frame(theme)
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .pb(px(if stacked { STACK_PAD } else { 0.0 }))
                        .border_0()
                        .opacity(look.opacity)
                        .occlude()
                        .child(shell)
                        .into_any_element(),
                );
            } else {
                let look = COMPOSE_IN.sample(
                    ElementId::NamedChild(id.clone().into(), "in".into()),
                    true,
                    window,
                    cx,
                );
                float = Some(
                    Self::frame(theme)
                        .flex_none()
                        .w(px(FLOAT_W))
                        .h(px(height))
                        .corners(Corners {
                            top_left: px(RADIUS),
                            top_right: px(RADIUS),
                            bottom_left: px(0.0),
                            bottom_right: px(0.0),
                        })
                        .look(&look)
                        .occlude()
                        .child(shell)
                        .into_any_element(),
                );
            }
        }
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .children(full)
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .right(px(EDGE))
                    .left(px(EDGE))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .items_end()
                    .gap(px(GAP))
                    .children(bars)
                    .when_some(float, |el, float| el.child(float)),
            )
    }
}

gpui_kit::actions!(thelemail_compose, [SendMessage, CloseCompose]);
