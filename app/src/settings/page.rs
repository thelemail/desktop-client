use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::{AnyElement, App, Div, IntoElement, ParentElement, Styled, Text, div, relative};
use thelemail_core::account::draft::{Draft, Edit};
use thelemail_ui::settings::CARD_GAP;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use crate::services::Services;

const LEDE_FONT: f32 = 14.0;
const LEDE_MAX: f32 = 560.0;

pub fn set(draft: &Arc<Draft>, edit: Edit, cx: &App) {
    let _guard = cx.global::<Services>().runtime().enter();
    draft.set(edit);
}

pub fn reload(draft: &Arc<Draft>, cx: &App) {
    let draft = draft.clone();
    cx.global::<Services>()
        .runtime()
        .spawn(async move { draft.hydrate().await });
}

pub fn lede(text: &'static str, theme: Theme) -> Div {
    div()
        .max_w(px(LEDE_MAX))
        .font_family(FONT_SANS.name)
        .text_size(px(LEDE_FONT * FONT_SANS.size_adjust))
        .line_height(relative(1.55))
        .text_color(theme.color(ColorToken::FgMuted))
        .child(Text::new("page-lede".into(), text.into()))
}

pub fn page(desc: &'static str, cards: Vec<AnyElement>, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(lede(desc, theme))
        .children(cards)
}
