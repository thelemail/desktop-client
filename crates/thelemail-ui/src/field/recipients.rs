use crate::zoom::px;
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::{Align, Placement};
use gpui_kit::component::input::{
    Backspace, Enter, Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp,
    OutdentInline,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Bounds, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, relative,
};
use thelemail_i18n::m;

use crate::avatar::{Avatar, initials, palette_slot};
use crate::choice::{Chip, ChipSize};
use crate::icons::{IconName, glyph};
use crate::motion::{MENU, Moving as _};
use crate::overlay::Layer;
use crate::overlay::anchor::{Place, anchored_passive, bounds_of};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{
    ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL_COMPACT, RADIUS_MENU, ShadowToken,
};

const CHIP_AVATAR: f32 = 18.0;
const ROW_AVATAR: f32 = 28.0;
const LOCK: f32 = 11.0;
const BAD: f32 = 13.0;
const LABEL_MAX: f32 = 200.0;
const INPUT_MIN: f32 = 90.0;
const GAP: f32 = 5.0;
const MENU_MIN: f32 = 300.0;
const MENU_MAX: f32 = 380.0;
const MENU_OFFSET: f32 = 6.0;
const UNKNOWN_SLOT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipientLock {
    Encrypted,
    Cleartext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipientToken {
    pub label: SharedString,
    pub email: SharedString,
    pub valid: bool,
    pub known: bool,
    pub lock: Option<RecipientLock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipientSuggestion {
    pub name: SharedString,
    pub email: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecipientEvent {
    Commit { text: String, pick: Option<usize> },
    Remove(usize),
    RemoveLast,
    Query(String),
    Focus,
    Blur,
}

pub type HoldsOpen = fn(&str) -> bool;

pub struct RecipientInput {
    id: ElementId,
    label: SharedString,
    empty_hint: SharedString,
    hinted: SharedString,
    input: Entity<InputState>,
    tokens: Vec<RecipientToken>,
    suggestions: Vec<RecipientSuggestion>,
    highlight: usize,
    focused: bool,
    dismissed: bool,
    holds_open: HoldsOpen,
    field: Rc<Cell<Bounds<Pixels>>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RecipientEvent> for RecipientInput {}

impl Focusable for RecipientInput {
    fn focus_handle(&self, cx: &gpui_kit::App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

pub fn has_separator(text: &str) -> bool {
    text.contains([',', ';', '\n', '<'])
}

fn suggestion_label(name: &str, email: &str) -> String {
    if name.is_empty() || name == email {
        email.to_owned()
    } else {
        format!("{name}, {email}")
    }
}

pub fn step_highlight(current: usize, count: usize, down: bool) -> usize {
    if count == 0 {
        return 0;
    }
    if down {
        (current + 1).min(count - 1)
    } else {
        current.saturating_sub(1)
    }
}

impl RecipientInput {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        empty_hint: impl Into<SharedString>,
        holds_open: HoldsOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let empty_hint = empty_hint.into();
        let hint = empty_hint.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let subscriptions = vec![cx.subscribe_in(&input, window, Self::on_input)];
        Self {
            id: id.into(),
            label: label.into(),
            hinted: empty_hint.clone(),
            empty_hint,
            input,
            tokens: Vec::new(),
            suggestions: Vec::new(),
            highlight: 0,
            focused: false,
            dismissed: false,
            holds_open,
            field: Rc::new(Cell::new(Bounds::default())),
            _subscriptions: subscriptions,
        }
    }

    pub fn text(&self, cx: &gpui_kit::App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn tokens(&self) -> &[RecipientToken] {
        &self.tokens
    }

    pub fn set_tokens(&mut self, tokens: Vec<RecipientToken>, cx: &mut Context<Self>) {
        self.tokens = tokens;
        cx.notify();
    }

    pub fn relabel(
        &mut self,
        label: impl Into<SharedString>,
        empty_hint: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = std::mem::replace(&mut self.empty_hint, empty_hint.into());
        self.label = label.into();
        if self.hinted == previous {
            self.hinted = SharedString::default();
        }
        self.sync_hint(window, cx);
        cx.notify();
    }

    fn sync_hint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = if self.tokens.is_empty() {
            self.empty_hint.clone()
        } else {
            SharedString::default()
        };
        if self.hinted != wanted {
            self.hinted = wanted.clone();
            self.input
                .update(cx, |s, cx| s.set_placeholder(wanted, window, cx));
        }
    }

    pub fn set_suggestions(
        &mut self,
        suggestions: Vec<RecipientSuggestion>,
        cx: &mut Context<Self>,
    ) {
        if suggestions != self.suggestions {
            self.highlight = self.highlight.min(suggestions.len().saturating_sub(1));
        }
        self.suggestions = suggestions;
        cx.notify();
    }

    pub fn clear_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.highlight = 0;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn is_focused(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    fn menu_open(&self) -> bool {
        self.focused && !self.dismissed && !self.suggestions.is_empty()
    }

    fn on_input(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.highlight = 0;
                self.dismissed = false;
                let text = self.text(cx);
                cx.emit(RecipientEvent::Query(text));
                cx.notify();
            }
            InputEvent::Focus => {
                self.focused = true;
                cx.emit(RecipientEvent::Focus);
                cx.notify();
            }
            InputEvent::Blur => {
                self.focused = false;
                self.dismissed = false;
                if !self.text(cx).trim().is_empty() {
                    cx.emit(RecipientEvent::Commit {
                        text: self.text(cx),
                        pick: None,
                    });
                }
                cx.emit(RecipientEvent::Blur);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {}
        }
    }

    fn pick(&self) -> Option<usize> {
        self.menu_open().then_some(self.highlight)
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.prevent_default();
        let text = self.text(cx);
        let pick = self.pick();
        cx.emit(RecipientEvent::Commit { text, pick });
    }

    fn separator(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let mods = keystroke.modifiers;
        if mods.platform || mods.control || mods.alt || mods.function {
            return;
        }
        if !matches!(keystroke.key_char.as_deref(), Some(",") | Some(";")) {
            return;
        }
        let text = self.text(cx);
        if self.menu_open() || (!text.trim().is_empty() && !(self.holds_open)(&text)) {
            self.commit(window, cx);
        }
    }

    fn filled_or_offering(&self, cx: &gpui_kit::App) -> bool {
        self.menu_open() || !self.text(cx).trim().is_empty()
    }

    fn on_enter(&mut self, action: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if !action.secondary && self.filled_or_offering(cx) {
            self.commit(window, cx);
        }
    }

    fn on_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filled_or_offering(cx) {
            self.commit(window, cx);
        }
    }

    fn on_backspace(&mut self, cx: &mut Context<Self>) {
        if self.text(cx).is_empty() && !self.tokens.is_empty() {
            cx.stop_propagation();
            cx.emit(RecipientEvent::RemoveLast);
        }
    }

    fn on_step(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.menu_open() {
            return;
        }
        cx.stop_propagation();
        self.highlight = step_highlight(self.highlight, self.suggestions.len(), down);
        if let Some(s) = self.suggestions.get(self.highlight) {
            let spoken = suggestion_label(&s.name, &s.email);
            crate::overlay::announce(window, cx, spoken);
        }
        cx.notify();
    }

    fn on_escape(&mut self, cx: &mut Context<Self>) {
        if !self.menu_open() {
            return;
        }
        cx.stop_propagation();
        self.dismissed = true;
        cx.notify();
    }

    fn paste(&mut self, pasted: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !has_separator(pasted) {
            return false;
        }
        let (value, range) = {
            let state = self.input.read(cx);
            (state.value().to_string(), state.selected_range())
        };
        let start = range.start.min(value.len());
        let end = range.end.clamp(start, value.len());
        let text = format!("{}{}{}", &value[..start], pasted, &value[end..]);
        cx.emit(RecipientEvent::Commit { text, pick: None });
        self.clear_text(window, cx);
        true
    }

    fn chip(
        &self,
        index: usize,
        token: &RecipientToken,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Chip {
        let id = ElementId::NamedChild(self.id.clone().into(), format!("chip-{index}").into());
        let leading = if token.valid {
            let (letters, slot) = if token.known {
                (
                    initials(Some(&token.label), Some(&token.email)),
                    palette_slot(&token.email.to_lowercase()),
                )
            } else {
                (
                    token
                        .label
                        .chars()
                        .next()
                        .map(|c| c.to_uppercase().collect())
                        .unwrap_or_else(|| "?".to_owned()),
                    UNKNOWN_SLOT,
                )
            };
            Avatar::new(
                ElementId::NamedChild(id.clone().into(), "avatar".into()),
                letters,
                slot,
            )
            .size(CHIP_AVATAR)
            .theme(theme)
            .into_any_element()
        } else {
            div()
                .pl(px(3.0))
                .child(glyph(
                    IconName::CircleExclamation,
                    px(BAD),
                    theme.color(ColorToken::Danger700),
                ))
                .into_any_element()
        };
        let lock = token.valid.then_some(token.lock).flatten().map(|lock| {
            let (icon, tone, label) = match lock {
                RecipientLock::Encrypted => (
                    IconName::Lock,
                    ColorToken::Success700,
                    m::mail_recip_encrypted(),
                ),
                RecipientLock::Cleartext => (
                    IconName::LockOpen,
                    ColorToken::Warning700,
                    m::mail_recip_cleartext(),
                ),
            };
            div()
                .id(ElementId::NamedChild(id.clone().into(), "lock".into()))
                .role(Role::Image)
                .flex()
                .items_center()
                .aria_label(label)
                .child(glyph(icon, px(LOCK), theme.color(tone)))
        });
        let shown = if token.label == token.email || token.label.is_empty() {
            token.email.clone()
        } else {
            token.label.clone()
        };
        let remove = cx.entity().downgrade();
        Chip::new(id, shown)
            .size(ChipSize::Sm)
            .max_label(LABEL_MAX)
            .danger(!token.valid)
            .leading(leading)
            .when_some(lock, |chip, lock| chip.trailing(lock))
            .on_remove(m::mail_recip_remove_chip(&token.email), move |_, cx| {
                remove
                    .update(cx, |_, cx| cx.emit(RecipientEvent::Remove(index)))
                    .ok();
            })
            .theme(theme)
    }

    fn menu(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let id = ElementId::NamedChild(self.id.clone().into(), "suggest".into());
        let look = MENU.sample(id.clone(), true, window, cx);
        let count = self.suggestions.len();
        let rows = self.suggestions.iter().enumerate().map(|(i, s)| {
            let active = i == self.highlight;
            let hover = cx.entity().downgrade();
            let choose = cx.entity().downgrade();
            div()
                .id(ElementId::NamedChild(
                    id.clone().into(),
                    format!("row-{i}").into(),
                ))
                .role(Role::ListBoxOption)
                .aria_label(suggestion_label(&s.name, &s.email))
                .aria_selected(active)
                .aria_position_in_set(i + 1)
                .aria_size_of_set(count)
                .when(active, |el| el.aria_active_descendant())
                .flex()
                .items_center()
                .gap(px(10.0))
                .w_full()
                .px(px(9.0))
                .py(px(7.0))
                .rounded(px(RADIUS_CONTROL_COMPACT))
                .cursor_pointer()
                .when(active, |el| el.bg(theme.color(ColorToken::Pine100)))
                .on_hover(move |over, _, cx| {
                    if *over {
                        hover
                            .update(cx, |this, cx| {
                                this.highlight = i;
                                cx.notify();
                            })
                            .ok();
                    }
                })
                .on_mouse_down(gpui_kit::MouseButton::Left, move |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    choose
                        .update(cx, |this, cx| {
                            let text = this.text(cx);
                            cx.emit(RecipientEvent::Commit {
                                text,
                                pick: Some(i),
                            });
                            this.focus(window, cx);
                        })
                        .ok();
                })
                .child(
                    Avatar::new(
                        ElementId::NamedChild(id.clone().into(), format!("avatar-{i}").into()),
                        initials(Some(&s.name), Some(&s.email)),
                        palette_slot(&s.email.to_lowercase()),
                    )
                    .size(ROW_AVATAR)
                    .theme(theme),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .min_w_0()
                        .child(
                            div()
                                .font_family(FONT_SANS.name)
                                .text_size(px(13.5 * FONT_SANS.size_adjust))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.color(ColorToken::FgStrong))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(s.name.clone()),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO.name)
                                .text_size(px(12.0 * FONT_MONO.size_adjust))
                                .text_color(theme.color(ColorToken::FgMuted))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(s.email.clone()),
                        ),
                )
        });
        let panel = div()
            .id("listbox")
            .role(Role::ListBox)
            .aria_label(self.label.clone())
            .min_w(px(MENU_MIN))
            .max_w(px(MENU_MAX))
            .p(px(5.0))
            .rounded(px(RADIUS_MENU))
            .border_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .bg(theme.color(ColorToken::Surface))
            .shadow(theme.shadow(ShadowToken::Lg))
            .look(&look)
            .children(rows);
        anchored_passive(
            &id,
            Layer::Popover,
            0,
            Place::Side {
                trigger: self.field.get(),
                placement: Placement::Bottom,
                align: Align::Start,
                offset: px(MENU_OFFSET),
            },
            panel,
            window,
            cx,
        )
    }
}

impl Render for RecipientInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_hint(window, cx);
        let theme = *cx.tokens();
        let chips: Vec<_> = self
            .tokens
            .clone()
            .iter()
            .enumerate()
            .map(|(i, t)| self.chip(i, t, theme, cx))
            .collect();
        let keys = cx.entity().downgrade();
        let pastes = cx.entity().downgrade();
        let input = Input::new(&self.input)
            .id(ElementId::NamedChild(
                self.id.clone().into(),
                "input".into(),
            ))
            .appearance(false)
            .aria_label(self.label.clone())
            .on_paste(move |item, window, cx| {
                let Some(text) = item.text() else {
                    return false;
                };
                pastes
                    .update(cx, |this, cx| this.paste(&text, window, cx))
                    .unwrap_or(false)
            })
            .flex_1()
            .min_w(px(INPUT_MIN))
            .px(px(2.0))
            .py(px(3.0))
            .font_family(FONT_SANS.name)
            .text_size(px(14.0 * FONT_SANS.size_adjust))
            .line_height(relative(1.4));
        let menu = self.menu_open().then(|| self.menu(theme, window, cx));
        let focus = self.input.read(cx).focus_handle(cx);
        div()
            .id(self.id.clone())
            .relative()
            .flex()
            .flex_1()
            .flex_wrap()
            .items_center()
            .gap(px(GAP))
            .min_w_0()
            .min_h(px(24.0))
            .text_color(theme.color(ColorToken::FgStrong))
            .capture_key_down(move |event, window, cx| {
                keys.update(cx, |this, cx| this.separator(event, window, cx))
                    .ok();
            })
            .capture_action(
                cx.listener(|this, action: &Enter, window, cx| this.on_enter(action, window, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &IndentInline, window, cx| this.on_tab(window, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &OutdentInline, window, cx| this.on_tab(window, cx)),
            )
            .capture_action(cx.listener(|this, _: &Backspace, _, cx| this.on_backspace(cx)))
            .capture_action(
                cx.listener(|this, _: &MoveUp, window, cx| this.on_step(false, window, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &MoveDown, window, cx| this.on_step(true, window, cx)),
            )
            .capture_action(cx.listener(|this, _: &Escape, _, cx| this.on_escape(cx)))
            .on_click(move |_, window, cx| focus.focus(window, cx))
            .children(chips)
            .child(input)
            .child(bounds_of(self.field.clone()))
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highlight_clamps_at_both_ends() {
        assert_eq!(step_highlight(0, 3, false), 0);
        assert_eq!(step_highlight(0, 3, true), 1);
        assert_eq!(step_highlight(2, 3, true), 2);
        assert_eq!(step_highlight(0, 0, true), 0);
    }

    #[test]
    fn only_lists_and_angle_brackets_take_over_a_paste() {
        assert!(has_separator("a@x.y, b@x.y"));
        assert!(has_separator("a@x.y;b@x.y"));
        assert!(has_separator("a@x.y\nb@x.y"));
        assert!(has_separator("Ada <a@x.y>"));
        assert!(!has_separator("a@x.y"));
    }
}
