use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Styled, Subscription, Window, div,
};
use thelemail_core::recovery::phrase;
use thelemail_i18n::m;
use thelemail_ui::auth::{WordCell, phrase_grid};
use thelemail_ui::theme::ActiveTokens;
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhraseEvent {
    Changed,
    Submitted,
}

pub struct PhraseInput {
    id: &'static str,
    words: Vec<Entity<InputState>>,
    settled: Vec<Zeroizing<String>>,
    invalid: bool,
    disabled: bool,
    lengths: &'static [usize],
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PhraseEvent> for PhraseInput {}

impl PhraseInput {
    pub fn new(
        id: &'static str,
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = Self {
            id,
            words: Vec::new(),
            settled: Vec::new(),
            invalid: false,
            disabled: false,
            lengths: &[],
            _subscriptions: Vec::new(),
        };
        input.resize(count, window, cx);
        input
    }

    pub fn lengths(mut self, lengths: &'static [usize]) -> Self {
        self.lengths = lengths;
        self
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn resize(&mut self, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.words.truncate(count);
        self._subscriptions.truncate(count);
        self.settled
            .resize_with(count, || Zeroizing::new(String::new()));
        for index in self.words.len()..count {
            let word = cx.new(|cx| InputState::new(window, cx));
            self._subscriptions.push(cx.subscribe_in(
                &word,
                window,
                move |this, state, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.word_changed(index, state, window, cx),
                    InputEvent::PressEnter { .. } => {
                        if index + 1 < this.words.len() {
                            this.focus(index + 1, window, cx);
                        } else {
                            cx.emit(PhraseEvent::Submitted);
                        }
                    }
                    _ => {}
                },
            ));
            self.words.push(word);
        }
        cx.notify();
    }

    pub fn focus(&self, index: usize, window: &mut Window, cx: &mut App) {
        if let Some(word) = self.words.get(index) {
            word.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    pub fn filled(&self, cx: &App) -> bool {
        self.words
            .iter()
            .all(|w| !w.read(cx).value().trim().is_empty())
    }

    pub fn phrase(&self, cx: &App) -> Zeroizing<String> {
        phrase::join(&self.values(cx))
    }

    pub fn clear(&self, window: &mut Window, cx: &mut App) {
        for word in &self.words {
            word.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    pub fn set_state(&mut self, invalid: bool, disabled: bool, cx: &mut Context<Self>) {
        if (self.invalid, self.disabled) != (invalid, disabled) {
            self.invalid = invalid;
            self.disabled = disabled;
            cx.notify();
        }
    }

    fn values(&self, cx: &App) -> Vec<Zeroizing<String>> {
        self.words
            .iter()
            .map(|word| Zeroizing::new(word.read(cx).value().to_string()))
            .collect()
    }

    fn word_changed(
        &mut self,
        index: usize,
        state: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = Zeroizing::new(state.read(cx).value().to_string());
        let before = self.settled[index].clone();
        let pasted = phrase::inserted(&before, &raw);
        let count = phrase::count(pasted);
        if count != self.words.len() && self.lengths.contains(&count) {
            self.resize(count, window, cx);
        }
        let index = index.min(self.words.len() - 1);
        let mut words = self.values(cx);
        words[index].clone_from(&self.settled[index]);
        if let Some(last) = phrase::spread(&mut words, index, pasted) {
            for (input, value) in self.words.iter().zip(words.iter()) {
                if input.read(cx).value().as_ref() != value.as_str() {
                    let value = value.to_string();
                    input.update(cx, |s, cx| s.set_value(value, window, cx));
                }
            }
            self.focus(last, window, cx);
        } else {
            let clean = phrase::clean_word(&raw);
            let advance = !clean.is_empty()
                && raw.trim_start().chars().any(char::is_whitespace)
                && index + 1 < self.words.len();
            if clean != raw.as_str() {
                state.update(cx, |s, cx| s.set_value(clean, window, cx));
            }
            if advance {
                self.focus(index + 1, window, cx);
            }
        }
        for (settled, input) in self.settled.iter_mut().zip(&self.words) {
            let value = input.read(cx).value();
            if settled.as_str() != value.as_ref() {
                *settled = Zeroizing::new(value.to_string());
            }
        }
        cx.emit(PhraseEvent::Changed);
        cx.notify();
    }

    fn word_key(
        &mut self,
        index: usize,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "backspace"
            && index > 0
            && self.words[index].read(cx).value().is_empty()
        {
            self.focus(index - 1, window, cx);
            cx.stop_propagation();
        }
    }
}

impl Render for PhraseInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let count = self.words.len();
        let this = cx.weak_entity();
        let cells = self.words.iter().enumerate().map(|(i, word)| {
            let wrong = self.invalid && phrase::is_bad_word(&word.read(cx).value());
            let keys = this.clone();
            div()
                .min_w_0()
                .on_key_down(move |event, window, cx| {
                    keys.update(cx, |this, cx| this.word_key(i, event, window, cx))
                        .ok();
                })
                .child(
                    WordCell::new(
                        (self.id, i),
                        i + 1,
                        word,
                        m::auth_s_word_label(i + 1, count),
                    )
                    .invalid(wrong)
                    .disabled(self.disabled)
                    .theme(theme),
                )
        });
        phrase_grid().children(cells.collect::<Vec<_>>())
    }
}
