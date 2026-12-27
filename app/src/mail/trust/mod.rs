mod check;
mod dirfail;
mod mark;
mod tofu;

use gpui_kit::{Div, Hsla, ParentElement as _, Styled, div, transparent_black};
use thelemail_core::trust::{CheckState, TrustTier};
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::IconName;
use thelemail_ui::text::TextTokens as _;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

pub use dirfail::DirectoryFailDialog;
pub use mark::{MARK_HEIGHT, Pending, Sender, TrustMark};
pub use tofu::TofuDialog;

pub fn tier_icon(tier: TrustTier) -> IconName {
    match tier {
        TrustTier::Official | TrustTier::Delegated => IconName::Verified,
        TrustTier::Verified => IconName::Privacy,
        TrustTier::Encrypted => IconName::Secure,
        TrustTier::Authenticated => IconName::Selected,
        TrustTier::None => IconName::Warning,
        TrustTier::Attention => IconName::Passkey,
        TrustTier::Failed => IconName::Spam,
    }
}

pub struct Look {
    pub bg: Hsla,
    pub fg: Hsla,
    pub icon: Hsla,
    pub edge: Hsla,
}

pub fn mark_look(tier: TrustTier, theme: &Theme) -> Look {
    let c = |t| theme.color(t);
    let soft = |bg, fg, icon| Look {
        bg: c(bg),
        fg: c(fg),
        icon: c(icon),
        edge: transparent_black(),
    };
    match tier {
        TrustTier::Official => Look {
            edge: c(ColorToken::Brass600).opacity(0.42),
            ..soft(
                ColorToken::Brass100,
                ColorToken::Brass700,
                ColorToken::Brass700,
            )
        },
        TrustTier::Verified | TrustTier::Delegated | TrustTier::Encrypted => soft(
            ColorToken::Success100,
            ColorToken::Success700,
            ColorToken::Success500,
        ),
        TrustTier::Authenticated => Look {
            bg: transparent_black(),
            fg: c(ColorToken::Success700),
            icon: c(ColorToken::Success700),
            edge: c(ColorToken::Success500).opacity(0.38),
        },
        TrustTier::None | TrustTier::Attention => soft(
            ColorToken::Warning100,
            ColorToken::Warning700,
            ColorToken::Warning500,
        ),
        TrustTier::Failed => soft(
            ColorToken::Danger100,
            ColorToken::Danger700,
            ColorToken::Danger500,
        ),
    }
}

pub fn check_glyph(state: CheckState) -> IconName {
    match state {
        CheckState::Pass => IconName::Check,
        CheckState::Fail => IconName::Close,
        CheckState::Absent => IconName::Remove,
    }
}

fn sans(size: f32) -> Div {
    div()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
}

fn mono(size: f32) -> Div {
    div().code(size)
}

pub(super) struct Disclose {
    pub id: gpui_kit::SharedString,
    pub label: &'static str,
    pub icon: IconName,
    pub trailing: bool,
    pub open: bool,
    pub size: f32,
}

fn disclose(
    d: Disclose,
    theme: Theme,
    toggle: impl Fn(&mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> Div {
    let link = Link::new(d.id, d.label).expanded(d.open).theme(theme);
    let link = if d.trailing {
        link.trailing_icon(d.icon)
    } else {
        link.icon(d.icon)
    };
    sans(d.size)
        .flex()
        .py(px(4.0))
        .child(link.on_click(move |_, window, cx| toggle(window, cx)))
}
