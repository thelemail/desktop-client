pub mod blocked;
pub mod collections;
pub mod import;
pub mod reading;
pub mod sending;

use std::sync::Arc;

use gpui_kit::{AnyElement, App, IntoElement, ParentElement, Styled, div, px};
use thelemail_core::account::draft::{Draft, Edit};
use thelemail_ui::settings::GROUP_GAP;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use crate::services::Services;

fn set(draft: &Arc<Draft>, edit: Edit, cx: &App) {
    let _guard = cx.global::<Services>().runtime().enter();
    draft.set(edit);
}

fn reload(draft: &Arc<Draft>, cx: &App) {
    let draft = draft.clone();
    cx.global::<Services>()
        .runtime()
        .spawn(async move { draft.hydrate().await });
}

fn page(desc: &'static str, cards: Vec<AnyElement>, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(GROUP_GAP))
        .child(
            div()
                .font_family(FONT_SANS.name)
                .text_size(px(13.5 * FONT_SANS.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(desc),
        )
        .children(cards)
}
