use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Text, Window, div, relative,
};
use thelemail_core::trust::{CheckState, TrustCheck};
use thelemail_i18n::m;
use thelemail_ui::button::Button;
use thelemail_ui::overlay::{Dialog, DialogSize, Tone};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;

use super::{check_glyph, mono, sans};

const LABEL: f32 = 116.0;

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct CheckDialog {
    id: SharedString,
    check: TrustCheck,
    open: bool,
    on_close: Option<Close>,
    theme: Option<Theme>,
}

impl CheckDialog {
    pub fn new(id: impl Into<SharedString>, check: TrustCheck) -> Self {
        Self {
            id: id.into(),
            check,
            open: true,
            on_close: None,
            theme: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

fn tone(state: CheckState) -> Tone {
    match state {
        CheckState::Pass => Tone::Success,
        CheckState::Fail => Tone::Danger,
        CheckState::Absent => Tone::Neutral,
    }
}

impl RenderOnce for CheckDialog {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let c = |t| theme.color(t);
        let check = self.check;
        let rows = (!check.rows.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .pt(px(12.0))
                .border_t_1()
                .border_color(c(ColorToken::BorderSoft))
                .children(check.rows.iter().enumerate().map(|(i, row)| {
                    div()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .child(
                            sans(11.5)
                                .flex_none()
                                .w(px(LABEL))
                                .text_color(c(ColorToken::FgMuted))
                                .child(Text::new(("label", i).into(), row.label.clone().into())),
                        )
                        .child(
                            mono(11.0)
                                .flex_1()
                                .min_w_0()
                                .line_height(relative(1.5))
                                .text_color(c(ColorToken::Fg))
                                .child(Text::new(("value", i).into(), row.value.clone().into())),
                        )
                }))
        });
        let close = self.on_close.clone();
        let button_close = close.clone();
        Dialog::new(SharedString::from(format!("{}-dialog", self.id)))
            .open(self.open)
            .size(DialogSize::Sm)
            .tone(tone(check.state))
            .icon(check_glyph(check.state))
            .title(check.label.clone())
            .description(check.explain.clone())
            .theme(theme)
            .when_some(rows, |d, rows| d.child(rows))
            .footer(
                Button::new(SharedString::from(format!("{}-close", self.id)))
                    .label(m::common_close())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        if let Some(close) = button_close.as_ref() {
                            close(window, cx);
                        }
                    }),
            )
            .on_close(move |window, cx| {
                if let Some(close) = close.as_ref() {
                    close(window, cx);
                }
            })
    }
}
