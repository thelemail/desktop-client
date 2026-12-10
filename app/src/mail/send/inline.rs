use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Text, Window, accesskit, div,
};
use thelemail_core::send::view::{InlineAction, InlineError, InlineKind, Tone};
use thelemail_i18n::m;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

type Act = Rc<dyn Fn(InlineAction, &mut Window, &mut App)>;
type Dismiss = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct InlineSendError {
    id: SharedString,
    error: InlineError,
    on_action: Option<Act>,
    on_dismiss: Option<Dismiss>,
    theme: Option<Theme>,
}

fn glyph(kind: InlineKind) -> IconName {
    match kind {
        InlineKind::RecipientUnknown => IconName::At,
        InlineKind::Locked => IconName::Lock,
        InlineKind::SignedOut => IconName::ArrowRightToBracket,
        InlineKind::Encrypt | InlineKind::EncryptAgain => IconName::CircleExclamation,
        InlineKind::Downgrade | InlineKind::Unsupported | InlineKind::Malware => {
            IconName::ShieldExclamation
        }
        InlineKind::KeyInvalid | InlineKind::Rejected => IconName::CircleExclamation,
        InlineKind::RateLimited | InlineKind::ScheduleUnsupported => IconName::Timer,
        InlineKind::Server => IconName::Server,
        InlineKind::Network => IconName::WifiSlash,
        InlineKind::UpdateRequired => IconName::ArrowsRotate,
    }
}

fn action_glyph(action: InlineAction) -> IconName {
    match action {
        InlineAction::EditRecipient | InlineAction::BackToDraft => IconName::Pencil,
        InlineAction::Unlock => IconName::Key,
        InlineAction::SignIn => IconName::ArrowRightToBracket,
        InlineAction::Retry => IconName::ArrowsRotate,
        InlineAction::Reload => IconName::RotateRight,
        InlineAction::GotIt => IconName::Timer,
        InlineAction::Update => IconName::Download,
    }
}

impl InlineSendError {
    pub fn new(id: impl Into<SharedString>, error: InlineError) -> Self {
        Self {
            id: id.into(),
            error,
            on_action: None,
            on_dismiss: None,
            theme: None,
        }
    }

    pub fn on_action(mut self, f: impl Fn(InlineAction, &mut Window, &mut App) + 'static) -> Self {
        self.on_action = Some(Rc::new(f));
        self
    }

    pub fn on_dismiss(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(f));
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for InlineSendError {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let c = |t| theme.color(t);
        let (bg, ic) = match self.error.tone {
            Tone::Info => (ColorToken::Info100, ColorToken::Info700),
            Tone::Pine => (ColorToken::Pine100, ColorToken::Pine700),
            Tone::Warn => (ColorToken::Warning100, ColorToken::Warning700),
        };
        let sans = |size: f32| {
            div()
                .font_family(FONT_SANS.name)
                .text_size(px(size * FONT_SANS.size_adjust))
        };
        let action = self.error.action;
        let on_action = self.on_action.clone();
        let on_dismiss = self.on_dismiss.clone();
        let variant = if self.error.tone == Tone::Warn {
            Variant::Caution
        } else {
            Variant::Primary
        };
        div()
            .id(self.id.clone())
            .role(Role::Alert)
            .flex()
            .items_start()
            .gap(px(11.0))
            .flex_none()
            .px(px(16.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(c(ColorToken::Border))
            .bg(c(bg))
            .child(
                div()
                    .flex_none()
                    .size(px(30.0))
                    .mt(px(1.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(c(ColorToken::Surface))
                    .child(Icon::hidden(glyph(self.error.kind)).size(17.0).color(c(ic))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        sans(13.5)
                            .mb(px(2.0))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(c(ColorToken::FgStrong))
                            .child(Text::new("title".into(), self.error.title.into())),
                    )
                    .child(
                        sans(12.5)
                            .line_height(px(12.5 * 1.5))
                            .text_color(c(ColorToken::FgMuted))
                            .child(Spans::new(&self.error.text).text("text", &theme)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .flex_none()
                    .pt(px(1.0))
                    .child(
                        Button::new(format!("{}-action", self.id))
                            .variant(variant)
                            .size(Size::Sm)
                            .icon(action_glyph(action))
                            .label(action.label())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                if let Some(f) = &on_action {
                                    f(action, window, cx);
                                }
                            }),
                    )
                    .child(
                        Button::new(format!("{}-dismiss", self.id))
                            .ghost()
                            .size(Size::IconXs)
                            .icon(IconName::Xmark)
                            .tooltip(m::mail_send_err_dismiss())
                            .accessibility_label(m::mail_send_err_dismiss())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                if let Some(f) = &on_dismiss {
                                    f(window, cx);
                                }
                            }),
                    ),
            )
            .a11y_state(false, false)
            .live(accesskit::Live::Assertive)
    }
}
