use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::{
    App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Text, Window, div,
};
use thelemail_core::send::guards::{
    SendGuard, send_guard_confirm_label, send_guard_reasons, send_guard_title,
};
use thelemail_i18n::m;
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

type Act = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SendGuardDialog {
    id: SharedString,
    guards: Vec<SendGuard>,
    on_confirm: Option<Act>,
    on_cancel: Option<Act>,
    theme: Option<Theme>,
}

impl SendGuardDialog {
    pub fn new(id: impl Into<SharedString>, guards: Vec<SendGuard>) -> Self {
        Self {
            id: id.into(),
            guards,
            on_confirm: None,
            on_cancel: None,
            theme: None,
        }
    }

    pub fn on_confirm(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Some(Rc::new(f));
        self
    }

    pub fn on_cancel(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(Rc::new(f));
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for SendGuardDialog {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let muted = theme.color(ColorToken::FgMuted);
        let reasons = send_guard_reasons(&self.guards)
            .into_iter()
            .enumerate()
            .map(|(i, reason)| {
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(div().flex_none().child("•"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Text::new(("reason", i).into(), reason.into())),
                    )
            });
        let list = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .font_family(FONT_SANS.name)
            .text_size(px(13.5 * FONT_SANS.size_adjust))
            .line_height(px(13.5 * 1.5))
            .text_color(muted)
            .children(reasons);
        let mut dialog = ConfirmDialog::new(
            self.id,
            send_guard_title(&self.guards),
            send_guard_confirm_label(&self.guards),
        )
        .open(!self.guards.is_empty())
        .icon(IconName::ShieldExclamation)
        .cancel_label(m::mail_send_guard_keep_editing())
        .theme(theme)
        .child(list);
        if let Some(confirm) = self.on_confirm {
            dialog = dialog.on_confirm(move |window, cx| confirm(window, cx));
        }
        if let Some(cancel) = self.on_cancel {
            let close = cancel.clone();
            dialog = dialog
                .on_cancel(move |window, cx| cancel(window, cx))
                .on_close(move |window, cx| close(window, cx));
        }
        dialog
    }
}
