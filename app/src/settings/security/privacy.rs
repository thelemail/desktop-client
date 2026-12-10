use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::{App, IntoElement, ParentElement, Styled, Text, div};
use thelemail_core::account::draft::{Draft, Edit, Server};
use thelemail_i18n::m;
use thelemail_ui::choice::Switch;
use thelemail_ui::load_state::LoadState;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO};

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

pub fn card(draft: &Arc<Draft>, theme: Theme) -> impl IntoElement {
    let card = SettingsCard::new("privacy-card")
        .title(m::settings_security_privacy())
        .theme(theme)
        .child(
            SettingsRow::new("privacy-remote")
                .title(m::settings_security_remote_images())
                .description(m::settings_security_remote_images_desc())
                .control(
                    div()
                        .font_family(FONT_MONO.name)
                        .text_size(px(11.0 * FONT_MONO.size_adjust))
                        .text_color(theme.color(ColorToken::Success700))
                        .child(Text::new(
                            "always-proxied".into(),
                            m::settings_security_always_proxied().into(),
                        )),
                )
                .theme(theme),
        );
    match draft.server() {
        Server::Pending => card.child(
            LoadState::loading("privacy-loading", m::common_loading())
                .rows(2)
                .theme(theme),
        ),
        Server::Failed => {
            let retry = draft.clone();
            card.child(
                LoadState::error("privacy-failed", m::settings_load_failed())
                    .on_retry(move |_, _, cx| reload(&retry, cx))
                    .theme(theme),
            )
        }
        Server::Loaded(values) => {
            let strip = draft.clone();
            let spam = draft.clone();
            card.child(
                SettingsRow::new("privacy-strip")
                    .title(m::settings_security_strip_tracking())
                    .description(m::settings_security_strip_tracking_desc())
                    .control(
                        Switch::new("privacy-strip-switch")
                            .checked(values.privacy.strip_tracking_params)
                            .accessibility_label(m::settings_security_strip_tracking())
                            .theme(theme)
                            .on_change(move |on, _, cx| set(&strip, Edit::StripTrack(on), cx)),
                    )
                    .theme(theme),
            )
            .child(
                SettingsRow::new("privacy-spam")
                    .title(m::settings_security_spam_headers())
                    .description(m::settings_security_spam_headers_desc())
                    .control(
                        Switch::new("privacy-spam-switch")
                            .checked(values.share_spam_headers())
                            .accessibility_label(m::settings_security_spam_headers())
                            .theme(theme)
                            .on_change(move |on, _, cx| set(&spam, Edit::ShareSpamHeaders(on), cx)),
                    )
                    .theme(theme),
            )
        }
    }
}
