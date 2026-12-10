use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement, RenderOnce, Role,
    StatefulInteractiveElement as _, Styled, Text, Window, accesskit, div,
};
use thelemail_i18n::m;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::spinner::Spinner;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

#[derive(IntoElement, Default)]
pub struct SendingVeil {
    theme: Option<Theme>,
}

impl SendingVeil {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for SendingVeil {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let c = |t| theme.color(t);
        let sans = |size: f32| {
            div()
                .font_family(FONT_SANS.name)
                .text_size(px(size * FONT_SANS.size_adjust))
        };
        div()
            .id("sending-veil-region")
            .role(Role::Status)
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(13.0))
            .p(px(32.0))
            .bg(c(ColorToken::Surface).opacity(0.88))
            .child(
                Spinner::new("sending-veil", 34.0, c(ColorToken::Primary))
                    .ring(c(ColorToken::Pine100)),
            )
            .child(
                sans(16.0)
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(c(ColorToken::FgStrong))
                    .child(Text::new("title".into(), m::mail_sending_title().into())),
            )
            .child(
                sans(12.5)
                    .max_w(px(12.5 * 0.5 * 40.0))
                    .text_center()
                    .line_height(px(12.5 * 1.55))
                    .text_color(c(ColorToken::FgMuted))
                    .child(Text::new("detail".into(), m::mail_sending_detail().into())),
            )
            .a11y_state(false, false)
            .live(accesskit::Live::Polite)
    }
}
