use crate::zoom::px;
use std::sync::{Arc, LazyLock};

use gpui_kit::base::SelectableText;
use gpui_kit::{
    Div, ElementId, FontFeatures, FontWeight, InteractiveElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled, div,
};

use crate::theme::Theme;
use crate::tokens::{FONT_MONO, FONT_SANS, Family, TextStyleToken};

pub trait TextTokens: Styled + Sized {
    fn family(self, family: &Family) -> Self {
        self.font_family(family.name)
    }

    fn figures(self, size: f32) -> Self {
        self.family(&FONT_SANS)
            .font_features(tabular())
            .text_size(px(size * FONT_SANS.size_adjust))
    }

    fn code(self, size: f32) -> Self {
        self.family(&FONT_MONO)
            .font_features(tabular())
            .text_size(px(size * FONT_MONO.size_adjust))
    }

    fn text_token(self, style: &TextStyleToken, theme: &Theme) -> Self {
        self.family(&style.family)
            .text_size(px(style.size * style.family.size_adjust))
            .line_height(px(style.line_height))
            .font_weight(bundled_weight(style.weight))
            .text_color(theme.color(style.color))
    }
}

impl<E: Styled> TextTokens for E {}

pub fn bundled_weight(weight: f32) -> FontWeight {
    FontWeight((weight / 100.0).round() * 100.0)
}

pub fn cased(style: &TextStyleToken, text: &str) -> SharedString {
    if style.uppercase {
        text.to_uppercase().into()
    } else {
        SharedString::from(text.to_string())
    }
}

static TABULAR: LazyLock<FontFeatures> =
    LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));

pub fn tabular() -> FontFeatures {
    TABULAR.clone()
}

pub fn marked(
    text: impl Into<SharedString>,
    marks: &[std::ops::Range<usize>],
    theme: &Theme,
) -> gpui_kit::StyledText {
    let text = text.into();
    let fill = theme
        .color(crate::tokens::ColorToken::Brass500)
        .opacity(0.38);
    let mut at = 0;
    let highlights: Vec<_> = marks
        .iter()
        .filter_map(|m| {
            let start = m.start.max(at).min(text.len());
            let end = m.end.min(text.len()).max(start);
            if end == start || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                return None;
            }
            at = end;
            Some((
                start..end,
                gpui_kit::HighlightStyle {
                    background_color: Some(fill),
                    ..Default::default()
                },
            ))
        })
        .collect();
    gpui_kit::StyledText::new(text).with_highlights(highlights)
}

pub fn selectable(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let id = id.into();
    let text = text.into();
    div()
        .id(id.clone())
        .role(Role::Label)
        .aria_value(text.clone())
        .min_w_0()
        .child(SelectableText::new(
            ElementId::NamedChild(id.into(), "text".into()),
            text,
        ))
}
