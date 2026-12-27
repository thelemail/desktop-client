use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Window, div,
};
use thelemail_i18n::m;
use thelemail_ui::auth::{AuthStep, Gate, link_row};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::feedback::{Link, Status, Tone};
use thelemail_ui::field::{FieldLabel, FieldSize, TextField};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::zoom::px;

use crate::nav::navigator;
use crate::router::Route;
use crate::services::Services;

pub struct OpenLink {
    input: Entity<InputState>,
    invalid: bool,
    _subscription: Subscription,
}

pub fn new(window: &mut Window, cx: &mut App) -> Entity<OpenLink> {
    cx.new(|cx| OpenLink::new(window, cx))
}

impl OpenLink {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscription =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => {
                        if this.invalid {
                            this.invalid = false;
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter { .. } => this.open(cx),
                    _ => {}
                },
            );
        input.update(cx, |s, cx| s.focus(window, cx));
        Self {
            input,
            invalid: false,
            _subscription: subscription,
        }
    }

    fn origin(cx: &App) -> String {
        cx.global::<Services>()
            .core()
            .net()
            .config()
            .web_origin
            .clone()
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).value().to_string();
        match thelemail_core::links::parse(&raw, &Self::origin(cx)) {
            Some(link) => {
                navigator(cx).update(cx, |nav, cx| nav.replace(Route::from(link), cx));
            }
            None => {
                self.invalid = true;
                cx.notify();
            }
        }
    }
}

impl Render for OpenLink {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.entity().downgrade();
        let empty = self.input.read(cx).value().trim().is_empty();
        let origin = Self::origin(cx);
        let (tone, text): (Tone, SharedString) = if self.invalid {
            (Tone::Bad, m::desktop_open_link_invalid().into())
        } else {
            (Tone::Hint, m::desktop_open_link_hint(&origin).into())
        };
        let card = AuthStep::new("open-link-card", m::desktop_open_link_title())
            .gate(Gate::Closed)
            .lede(m::desktop_open_link_lede())
            .theme(theme)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::desktop_open_link_label())
                            .theme(theme)
                            .control(
                                TextField::new("open-link-input", &self.input)
                                    .size(FieldSize::Lg)
                                    .mono()
                                    .label(m::desktop_open_link_label())
                                    .invalid(self.invalid)
                                    .theme(theme),
                            ),
                    )
                    .child(
                        Status::new("open-link-status")
                            .slot()
                            .tone(tone)
                            .text(text)
                            .theme(theme),
                    ),
            )
            .child(
                Button::new("open-link-submit")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::desktop_open_link_button())
                    .disabled(empty)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| this.open(cx)).ok();
                    }),
            )
            .child(
                link_row(&theme).child(
                    Link::new("open-link-back", m::common_back())
                        .theme(theme)
                        .on_click(|_, _, cx| {
                            navigator(cx).update(cx, |nav, cx| nav.back(cx));
                        }),
                ),
            );
        crate::auth_shell::bare(theme, cx).child(card)
    }
}
