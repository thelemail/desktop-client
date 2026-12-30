use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, Entity, IntoElement, ParentElement, SharedString, Styled, div,
};
use thelemail_core::recovery::phrase::answered;
use thelemail_i18n::m;
use thelemail_ui::auth::{PhraseWord, phrase_grid};
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::field::TextField;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::text::TextTokens as _;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;
use zeroize::Zeroizing;

type Words = [Zeroizing<String>];

pub fn words_panel(
    id: &'static str,
    count: usize,
    words: Option<&Words>,
    cover: Option<AnyElement>,
    theme: Theme,
) -> Div {
    let shown = cover.is_none();
    let words: Vec<SharedString> = match words {
        Some(words) if shown => words
            .iter()
            .map(|w| SharedString::from(w.to_string()))
            .collect(),
        _ => vec![SharedString::default(); count],
    };
    let grid = phrase_grid().children(words.into_iter().enumerate().map(|(i, word)| {
        PhraseWord::new((id, i), i + 1, word)
            .shown(shown)
            .theme(theme)
    }));
    let veil = theme.color(ColorToken::BgRaised);
    div().relative().child(grid).children(cover.map(|cover| {
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .face(Face::new(veil.alpha(veil.a * 0.55)))
            .child(cover)
    }))
}

pub fn quiz_passed(
    quiz: &[usize],
    answers: &[Entity<InputState>],
    words: Option<&Words>,
    cx: &App,
) -> bool {
    let Some(words) = words else {
        return false;
    };
    !quiz.is_empty()
        && quiz.iter().zip(answers).all(|(&i, state)| {
            words
                .get(i)
                .is_some_and(|word| answered(word, &state.read(cx).value()))
        })
}

pub fn quiz_rows(
    id: &'static str,
    quiz: &[usize],
    answers: &[Entity<InputState>],
    words: Option<&Words>,
    disabled: bool,
    theme: Theme,
    cx: &App,
) -> Div {
    let rows = quiz
        .iter()
        .zip(answers)
        .enumerate()
        .map(|(j, (&i, state))| {
            let value = state.read(cx).value();
            let ok = words
                .and_then(|w| w.get(i))
                .is_some_and(|word| answered(word, &value));
            let bad = !value.is_empty() && !ok;
            let label = m::settings_ceremony_recovery_word_n(i + 1);
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .w(px(84.0))
                        .flex_none()
                        .figures(12.0)
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(label.clone()),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        TextField::new((id, j), state)
                            .mono()
                            .label(label)
                            .invalid(bad)
                            .disabled(disabled)
                            .theme(theme),
                    ),
                )
                .child(div().w(px(16.0)).flex_none().when(ok || bad, |el| {
                    el.child(
                        Icon::hidden(if ok { IconName::Check } else { IconName::Close })
                            .size(16.0)
                            .color(theme.color(if ok {
                                ColorToken::Success700
                            } else {
                                ColorToken::Danger700
                            })),
                    )
                }))
                .into_any_element()
        })
        .collect::<Vec<_>>();
    div().flex().flex_col().gap(px(10.0)).children(rows)
}
