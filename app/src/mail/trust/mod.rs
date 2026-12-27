mod check;
mod dirfail;
mod mark;
mod tofu;

use gpui_kit::{Div, Hsla, Styled, div, transparent_black};
use thelemail_core::trust::{CheckState, TrustTier};
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS};
use thelemail_ui::zoom::px;

pub use dirfail::DirectoryFailDialog;
pub use mark::{MARK_HEIGHT, Pending, TrustMark};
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
    div()
        .font_family(FONT_MONO.name)
        .text_size(px(size * FONT_MONO.size_adjust))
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
    theme: &Theme,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    toggle: impl Fn(&mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> gpui_kit::Stateful<Div> {
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{InteractiveElement, ParentElement, Role, StatefulInteractiveElement};
    use thelemail_ui::icons::Icon;
    let link = theme.color(ColorToken::Link);
    let ring = theme.color(ColorToken::FocusRing);
    let focus = window
        .use_keyed_state(
            gpui_kit::SharedString::from(format!("{}-focus", d.id)),
            cx,
            |_, cx| cx.focus_handle(),
        )
        .read(cx)
        .clone();
    let glyph = d.icon;
    let icon = move || Icon::hidden(glyph).size(14.0).color(link);
    sans(d.size)
        .id(d.id)
        .track_focus(&focus.tab_index(0))
        .flex()
        .items_center()
        .gap(px(if d.trailing { 5.0 } else { 6.0 }))
        .py(px(4.0))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .rounded(px(thelemail_ui::tokens::RADIUS_CONTROL_COMPACT))
        .font_weight(gpui_kit::FontWeight::MEDIUM)
        .text_color(link)
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(d.label)
        .aria_expanded(d.open)
        .focus_visible(move |s| s.border_color(ring))
        .on_click(move |_, window, cx| toggle(window, cx))
        .when(!d.trailing, |el| el.child(icon()))
        .child(d.label)
        .when(d.trailing, |el| el.child(icon()))
}
