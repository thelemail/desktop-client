mod check;
mod dirfail;
mod mark;
mod tofu;

use gpui_kit::{Div, Hsla, Styled, div, px};
use thelemail_core::trust::{CheckState, TrustTier};
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS};

pub use dirfail::DirectoryFailDialog;
pub use mark::{MARK_HEIGHT, Pending, TrustMark};
pub use tofu::TofuDialog;

pub fn tier_icon(tier: TrustTier) -> IconName {
    match tier {
        TrustTier::Official | TrustTier::Delegated => IconName::BadgeCheck,
        TrustTier::Verified => IconName::ShieldCheck,
        TrustTier::Encrypted => IconName::Lock,
        TrustTier::Authenticated => IconName::CircleCheck,
        TrustTier::None => IconName::CircleDashed,
        TrustTier::Attention => IconName::Key,
        TrustTier::Failed => IconName::ShieldExclamation,
    }
}

pub struct Look {
    pub bg: Option<Hsla>,
    pub fg: Hsla,
    pub border: Hsla,
}

pub fn mark_look(tier: TrustTier, theme: &Theme) -> Look {
    let c = |t| theme.color(t);
    let edge = |t, a: f32| c(t).opacity(a);
    match tier {
        TrustTier::Official => Look {
            bg: Some(c(ColorToken::Brass100)),
            fg: c(ColorToken::Brass700),
            border: edge(ColorToken::Brass600, 0.42),
        },
        TrustTier::Verified => Look {
            bg: Some(c(ColorToken::Success700)),
            fg: c(ColorToken::PrimaryFg),
            border: c(ColorToken::Success700),
        },
        TrustTier::Encrypted => Look {
            bg: Some(c(ColorToken::Success100)),
            fg: c(ColorToken::Success700),
            border: edge(ColorToken::Success500, 0.22),
        },
        TrustTier::Delegated => Look {
            bg: Some(c(ColorToken::Success100)),
            fg: c(ColorToken::Success700),
            border: edge(ColorToken::Success500, 0.30),
        },
        TrustTier::Authenticated => Look {
            bg: None,
            fg: c(ColorToken::Success700),
            border: edge(ColorToken::Success500, 0.38),
        },
        TrustTier::None => Look {
            bg: None,
            fg: c(ColorToken::FgFaint),
            border: c(ColorToken::Border),
        },
        TrustTier::Attention => Look {
            bg: Some(c(ColorToken::Warning100)),
            fg: c(ColorToken::Warning700),
            border: edge(ColorToken::Warning500, 0.26),
        },
        TrustTier::Failed => Look {
            bg: Some(c(ColorToken::Danger100)),
            fg: c(ColorToken::Danger700),
            border: edge(ColorToken::Danger500, 0.26),
        },
    }
}

pub fn head_look(tier: TrustTier, theme: &Theme) -> Look {
    let c = |t| theme.color(t);
    match tier {
        TrustTier::Official => Look {
            bg: Some(c(ColorToken::Brass700)),
            fg: c(ColorToken::PrimaryFg),
            border: c(ColorToken::Brass700),
        },
        TrustTier::Delegated => Look {
            bg: None,
            fg: c(ColorToken::Fg),
            border: gpui_kit::transparent_black(),
        },
        TrustTier::Encrypted | TrustTier::Attention | TrustTier::Failed => {
            let look = mark_look(tier, theme);
            Look {
                border: look.bg.unwrap_or(look.border),
                ..look
            }
        }
        _ => mark_look(tier, theme),
    }
}

pub fn check_glyph(state: CheckState) -> IconName {
    match state {
        CheckState::Pass => IconName::Check,
        CheckState::Fail => IconName::Xmark,
        CheckState::Absent => IconName::Minus,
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
        .track_focus(&focus)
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
