use gpui_kit::{App, Entity, IntoElement, ParentElement, Text, div};
use thelemail_core::productkeys::Blocked;
use thelemail_i18n::m;
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::theme::Theme;

use crate::gate::Gate;

pub fn blocked_message(blocked: Blocked) -> &'static str {
    match blocked {
        Blocked::Refused => m::desktop_account_head_refused(),
        Blocked::Held => m::desktop_account_head_held(),
        Blocked::Paused => m::desktop_policy_keys_paused(),
    }
}

pub fn dialog(gate: &Entity<Gate>, theme: Theme, cx: &App) -> impl IntoElement + use<> {
    let sign_in = gate.downgrade();
    let close = gate.downgrade();
    let cancel = gate.downgrade();
    ConfirmDialog::new(
        "account-head-refused",
        m::desktop_account_head_refused_title(),
        m::auth_login_title(),
    )
    .open(gate.read(cx).head_refused().is_some())
    .cancel_label(m::common_close())
    .theme(theme)
    .child(div().child(Text::new(
        "account-head-refused-body".into(),
        m::desktop_account_head_refused_body().into(),
    )))
    .on_confirm(move |_, cx| {
        sign_in.update(cx, |gate, cx| gate.sign_in_again(cx)).ok();
    })
    .on_cancel(move |_, cx| {
        cancel.update(cx, |gate, cx| gate.dismiss_refusal(cx)).ok();
    })
    .on_close(move |_, cx| {
        close.update(cx, |gate, cx| gate.dismiss_refusal(cx)).ok();
    })
}
