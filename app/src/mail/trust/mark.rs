use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::base::{Align, Placement};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Text, Window, accesskit, div, relative,
};
use thelemail_core::trust::{CheckState, MessageTrust, TrustAction};
use thelemail_i18n::m;
use thelemail_ui::a11y::{A11yStateExt as _, KeyRingExt as _, keyed_focus};
use thelemail_ui::badge::{BadgeStatus, Content, Mark, Shown, change};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::face::{Face, FaceExt as _, FaceHoverExt as _};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{Popover, Tip, Tooltipped as _};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, RADIUS_CONTROL, RADIUS_CONTROL_COMPACT, STATUS_H};

use super::check::CheckDialog;
use super::{check_glyph, mark_look, mono, sans, tier_icon};

pub const MARK_HEIGHT: f32 = STATUS_H;
const DOT: f32 = 18.0;
const DOT_ICON: f32 = 13.0;
const HOVER_EDGE: f32 = 0.45;
const TIERS: usize = 100;
const PANEL: f32 = 320.0;
const HEAD: f32 = 24.0;

type Confirm = Rc<dyn Fn(Pending, &mut Window, &mut App)>;

#[derive(Default)]
struct MarkState {
    open: bool,
    busy: bool,
    failed: bool,
    detail: Option<usize>,
    detail_open: bool,
}

pub struct Pending(Entity<MarkState>);

impl Pending {
    pub fn finish(self, accepted: bool, cx: &mut App) {
        self.0.update(cx, |s, cx| {
            s.busy = false;
            s.failed = !accepted;
            if accepted {
                s.open = false;
            }
            cx.notify();
        });
        cx.refresh_windows();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Chip,
    Static,
}

#[derive(Clone)]
pub enum Sender {
    Checking(SharedString),
    Unchecked(SharedString),
    Known(Rc<MessageTrust>),
}

impl Sender {
    fn content(&self, theme: &Theme) -> Content {
        let trust = match self {
            Self::Checking(label) => return Content::pending(label.clone(), theme),
            Self::Unchecked(label) => {
                return Content::status(BadgeStatus::Warning, label.clone(), theme);
            }
            Self::Known(trust) => trust,
        };
        let look = mark_look(trust.tier, theme);
        Content {
            label: trust.label.clone().into(),
            mark: Some(Mark::Icon(tier_icon(trust.tier))),
            state: TIERS + trust.tier as usize,
            words: true,
            bg: look.bg,
            edge: look.edge,
            fg: look.fg,
            icon: look.icon,
            width: 0.0,
        }
    }
}

#[derive(IntoElement)]
pub struct TrustMark {
    id: SharedString,
    sender: Sender,
    variant: Kind,
    compact: bool,
    on_confirm: Option<Confirm>,
    theme: Option<Theme>,
}

impl TrustMark {
    pub fn chip(id: impl Into<SharedString>, sender: Sender) -> Self {
        Self {
            id: id.into(),
            sender,
            variant: Kind::Chip,
            compact: false,
            on_confirm: None,
            theme: None,
        }
    }

    pub fn fixed(id: impl Into<SharedString>, trust: Rc<MessageTrust>) -> Self {
        Self {
            variant: Kind::Static,
            ..Self::chip(id, Sender::Known(trust))
        }
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn on_confirm(mut self, f: impl Fn(Pending, &mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Some(Rc::new(f));
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    fn key(&self, name: &str) -> SharedString {
        format!("{}-{name}", self.id).into()
    }
}

fn dot_frame(size: f32, bg: Hsla, edge: Hsla) -> gpui_kit::Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .border_1()
        .border_color(edge)
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
}

fn dot(icon: IconName, look: &super::Look, size: f32, glyph: f32) -> gpui_kit::Div {
    dot_frame(size, look.bg, look.edge).child(Icon::hidden(icon).size(glyph).color(look.icon))
}

fn small(shown: &Shown) -> gpui_kit::Div {
    dot_frame(DOT, shown.bg(), shown.edge()).children(shown.mark(DOT_ICON))
}

impl RenderOnce for TrustMark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let compact = self.compact;
        let steps = [
            m::mail_reader_fetching(),
            m::mail_reader_retrying(),
            m::mail_reader_decrypting(),
            m::mail_reader_checking_sender(),
        ];
        let siblings = match self.sender {
            Sender::Checking(_) => &steps[..],
            _ => &[],
        };
        let content = self.sender.content(&theme).fitted(siblings, window);
        let label = content.label.clone();
        let over = content.fg.opacity(HOVER_EDGE);
        let shown = (self.variant == Kind::Chip)
            .then(|| change(&ElementId::Name(self.id.clone()), content, window, cx));
        let Sender::Known(trust) = self.sender.clone() else {
            return div()
                .id(self.key("waiting"))
                .flex_none()
                .opacity(shown.as_ref().map_or(1.0, Shown::opacity))
                .role(Role::Status)
                .aria_label(label)
                .children(shown.map(|shown| {
                    if compact {
                        small(&shown).into_any_element()
                    } else {
                        div()
                            .h(px(MARK_HEIGHT))
                            .face(Face::new(shown.bg()).edge(shown.edge()))
                            .child(shown.field())
                            .into_any_element()
                    }
                }))
                .into_any_element();
        };
        let look = mark_look(trust.tier, &theme);
        let icon = tier_icon(trust.tier);

        let Some(shown) = shown else {
            return div()
                .id(self.key("static"))
                .flex_none()
                .flex()
                .items_center()
                .role(Role::Image)
                .aria_label(label.clone())
                .tip(
                    Tip::new(self.key("static-tip"), label).theme(theme),
                    None,
                    window,
                    cx,
                )
                .child(dot(icon, &look, DOT, DOT_ICON))
                .into_any_element();
        };

        let state = window.use_keyed_state(self.key("state"), cx, |_, _| MarkState::default());
        let s = state.read(cx);
        let (open, busy, failed, detail, detail_open) =
            (s.open, s.busy, s.failed, s.detail, s.detail_open);
        let trigger_label = label.clone();
        let trigger_id = self.key("chip");
        let focus: Vec<FocusHandle> = (0..trust.checks.len())
            .map(|i| keyed_focus(self.key(&format!("row-focus-{i}")), window, cx))
            .collect();
        let popover = Popover::new(self.key("popover"))
            .width(PANEL)
            .placement(Placement::Bottom)
            .align(Align::End)
            .label(SharedString::from(trust.headline.clone()))
            .theme(theme)
            .open(open, {
                let state = state.clone();
                move |open, window, cx| {
                    state.update(cx, |s, _| {
                        s.open = open;
                        if !open {
                            s.failed = false;
                        }
                    });
                    window.refresh();
                }
            })
            .trigger(move |open, toggle, focus| {
                div()
                    .flex_none()
                    .h(px(MARK_HEIGHT))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id(trigger_id)
                            .role(Role::Button)
                            .aria_label(trigger_label.clone())
                            .aria_expanded(open)
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                toggle(window, cx);
                            })
                            .map(|el| {
                                if compact {
                                    el.rounded_full()
                                        .key_ring(&focus, DOT / 2.0, &theme)
                                        .hover(|s| s.opacity(0.88))
                                        .child(small(&shown))
                                } else {
                                    el.h(px(MARK_HEIGHT))
                                        .flex()
                                        .items_center()
                                        .key_ring(&focus, RADIUS_CONTROL, &theme)
                                        .face_hover(
                                            Face::new(shown.bg()).edge(shown.edge()),
                                            shown.bg(),
                                            over,
                                        )
                                        .child(shown.field())
                                }
                            }),
                    )
            })
            .content({
                let trust = trust.clone();
                let state = state.clone();
                let confirm = self.on_confirm.clone();
                let id = self.id.clone();
                move |_close| panel(id, trust, state, confirm, focus, busy, failed, theme)
            });

        let dialog = detail
            .and_then(|i| trust.checks.get(i).cloned())
            .map(|check| {
                let state = state.clone();
                CheckDialog::new(self.key("check"), check)
                    .open(detail_open)
                    .theme(theme)
                    .on_close(move |window, cx| {
                        state.update(cx, |s, _| s.detail_open = false);
                        window.refresh();
                    })
            });

        div()
            .flex_none()
            .child(popover)
            .children(dialog)
            .into_any_element()
    }
}

#[allow(clippy::too_many_arguments)]
fn panel(
    id: SharedString,
    trust: Rc<MessageTrust>,
    state: Entity<MarkState>,
    confirm: Option<Confirm>,
    focus: Vec<FocusHandle>,
    busy: bool,
    failed: bool,
    theme: Theme,
) -> AnyElement {
    let c = |t| theme.color(t);
    let head = mark_look(trust.tier, &theme);
    let key = |name: &str, i: usize| SharedString::from(format!("{id}-{name}-{i}"));
    let rows = trust.checks.iter().enumerate().map(|(i, check)| {
        let state = state.clone();
        let tone = match check.state {
            CheckState::Pass => ColorToken::Fg,
            CheckState::Absent => ColorToken::FgMuted,
            CheckState::Fail => ColorToken::Danger700,
        };
        let group = key("row-group", i);
        div()
            .id(key("row", i))
            .group(group.clone())
            .flex()
            .items_start()
            .gap(px(7.0))
            .when_some(focus.get(i), |el, focus| {
                el.key_ring(&focus.clone().tab_index(0), RADIUS_CONTROL_COMPACT, &theme)
            })
            .mx(px(-6.0))
            .px(px(6.0))
            .py(px(4.0))
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(SharedString::from(check.label.clone()))
            .hover(|s| s.bg(c(ColorToken::SurfaceMuted)))
            .text_color(c(tone))
            .on_click(move |_, window, cx| {
                state.update(cx, |s, _| {
                    s.open = false;
                    s.detail = Some(i);
                    s.detail_open = true;
                });
                window.refresh();
            })
            .child(
                div().flex_none().mt(px(1.0)).child(
                    Icon::hidden(check_glyph(check.state))
                        .size(13.0)
                        .color(c(tone)),
                ),
            )
            .child(
                sans(12.5)
                    .flex_1()
                    .min_w_0()
                    .line_height(relative(1.35))
                    .child(check.label.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .mt(px(1.0))
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .child(
                        Icon::hidden(IconName::Next)
                            .size(13.0)
                            .color(c(ColorToken::FgFaint)),
                    ),
            )
    });
    let action = (trust.action == Some(TrustAction::ConfirmKeyChange))
        .then_some(confirm)
        .flatten()
        .map(|confirm| {
            let state = state.clone();
            div()
                .mt(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    Button::new(SharedString::from(format!("{id}-accept")))
                        .variant(Variant::Caution)
                        .size(Size::Sm)
                        .block()
                        .label(m::mail_trust_accept_key())
                        .busy(busy)
                        .busy_label(m::mail_trust_confirming())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            if state.read(cx).busy {
                                return;
                            }
                            state.update(cx, |s, _| {
                                s.busy = true;
                                s.failed = false;
                            });
                            window.refresh();
                            confirm(Pending(state.clone()), window, cx);
                        }),
                )
                .when(failed, |el| {
                    el.child(
                        sans(12.0)
                            .id(SharedString::from(format!("{id}-accept-failed")))
                            .role(Role::Alert)
                            .line_height(relative(1.4))
                            .text_color(c(ColorToken::Danger700))
                            .child(Text::new(
                                "text".into(),
                                m::mail_compose_accept_key_failed().into(),
                            ))
                            .a11y_state(false, false)
                            .live(accesskit::Live::Assertive),
                    )
                })
        });
    div()
        .px(px(4.0))
        .pt(px(2.0))
        .pb(px(3.0))
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .mb(px(11.0))
                .child(dot(tier_icon(trust.tier), &head, HEAD, 15.0))
                .child(
                    sans(14.0)
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.25))
                        .text_color(c(ColorToken::FgStrong))
                        .child(Text::new(
                            SharedString::from(format!("{id}-headline")).into(),
                            trust.headline.clone().into(),
                        )),
                ),
        )
        .child(div().flex().flex_col().gap(px(6.0)).children(rows))
        .when_some(trust.footnote.clone(), |el, note| {
            el.child(
                mono(11.0)
                    .mt(px(11.0))
                    .line_height(relative(1.45))
                    .text_color(c(ColorToken::FgMuted))
                    .child(Text::new(
                        SharedString::from(format!("{id}-footnote")).into(),
                        note.into(),
                    )),
            )
        })
        .children(action)
        .into_any_element()
}
