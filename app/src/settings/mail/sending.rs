use std::sync::Arc;

use gpui_kit::{IntoElement, ParentElement};
use thelemail_core::account::draft::{Draft, Edit, Server};
use thelemail_i18n::m;
use thelemail_ui::choice::Switch;
use thelemail_ui::load_state::LoadState;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::Theme;

use crate::settings::page::{page, reload, set};

fn toggle(
    id: &'static str,
    title: &'static str,
    description: Option<&'static str>,
    on: bool,
    draft: &Arc<Draft>,
    edit: fn(bool) -> Edit,
    theme: Theme,
) -> SettingsRow {
    let draft = draft.clone();
    let row = SettingsRow::new(id).title(title);
    let row = match description {
        Some(text) => row.description(text),
        None => row,
    };
    row.control(
        Switch::new(id)
            .checked(on)
            .accessibility_label(title)
            .theme(theme)
            .on_change(move |on, _, cx| set(&draft, edit(on), cx)),
    )
    .theme(theme)
}

pub fn view(draft: &Arc<Draft>, theme: Theme) -> impl IntoElement {
    let card = SettingsCard::new("sending-card")
        .title(m::settings_sending_before_title())
        .theme(theme);
    let card = match draft.server() {
        Server::Pending => card.child(
            LoadState::loading("sending-loading", m::common_loading())
                .rows(3)
                .theme(theme),
        ),
        Server::Failed => {
            let retry = draft.clone();
            card.child(
                LoadState::error("sending-failed", m::settings_load_failed())
                    .on_retry(move |_, _, cx| reload(&retry, cx))
                    .theme(theme),
            )
        }
        Server::Loaded(values) => {
            let composing = values.composing;
            card.child(toggle(
                "sending-external",
                m::settings_sending_confirm_external(),
                Some(m::settings_sending_confirm_external_desc()),
                composing.confirm_external,
                draft,
                Edit::ConfirmExternal,
                theme,
            ))
            .child(toggle(
                "sending-subject",
                m::settings_sending_warn_subject(),
                None,
                composing.confirm_subject,
                draft,
                Edit::ConfirmSubject,
                theme,
            ))
            .child(toggle(
                "sending-unencrypted",
                m::settings_sending_warn_unencrypted(),
                Some(m::settings_sending_warn_unencrypted_desc()),
                composing.confirm_unencrypted,
                draft,
                Edit::ConfirmUnencrypted,
                theme,
            ))
        }
    };
    page(
        m::settings_sending_desc(),
        vec![card.into_any_element()],
        theme,
    )
}
