use gpui_kit::{Context, IntoElement, ParentElement, Render, Styled, Text, Window, div};
use thelemail_i18n::m;
use thelemail_ui::auth::AuthCard;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_PILL};
use thelemail_ui::zoom::px;

use super::parts::{self, Badge, Sev, body, listing};

const RELEASES: &str = "https://thelemail.com/export-tool";

const DOWNLOADS: [(&str, IconName, &str); 3] = [
    ("macOS", IconName::Apple, "macos"),
    ("Windows", IconName::Display, "windows"),
    ("Linux", IconName::Terminal, "linux"),
];

pub struct Export {
    slot: u8,
    _watch: gpui_kit::Subscription,
}

impl Export {
    pub fn new(slot: u8, cx: &mut Context<Self>) -> Self {
        Self {
            slot,
            _watch: super::watch(slot, cx),
        }
    }
}

fn open(path: &str) {
    let url = format!("{RELEASES}/{path}");
    if let Err(err) = thelemail_core::shell::open_external(&url) {
        tracing::warn!("lifecycle: could not open {url}: {err}");
    }
}

impl Render for Export {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let id = super::account_id(self.slot, cx).unwrap_or_default();
        let domain = super::email_domain(&id, cx);
        let gets = listing(
            "lc-export-gets",
            Some(m::lc_export_get_heading().into()),
            vec![
                (
                    IconName::Envelope,
                    parts::rich("mbox", &m::lc_export_get_mbox(), theme),
                ),
                (
                    IconName::Key,
                    parts::rich("keys", &m::lc_export_get_keys(), theme),
                ),
                (
                    IconName::Gear,
                    parts::rich("settings", &m::lc_export_get_settings(&domain), theme),
                ),
            ],
            theme,
        );
        let downloads = div()
            .flex()
            .gap(px(10.0))
            .children(DOWNLOADS.map(|(os, icon, path)| {
                div().flex_1().child(
                    Button::new(path)
                        .variant(Variant::Neutral)
                        .size(Size::Lg)
                        .block()
                        .icon(icon)
                        .label(os)
                        .theme(theme)
                        .on_click(move |_, _, _| open(path)),
                )
            }));
        let step = |n: usize, marker: gpui_kit::AnyElement, text: &'static str| {
            div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(div().flex_none().pt(px(1.0)).child(marker))
                .child(
                    body(13.0, ColorToken::Fg, theme)
                        .flex_1()
                        .child(Text::new(("step", n).into(), text.into())),
                )
        };
        let icon = |icon: IconName| {
            Icon::hidden(icon)
                .size(15.0)
                .color(theme.color(ColorToken::Pine600))
                .into_any_element()
        };
        let number = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(15.0))
            .rounded(px(RADIUS_PILL))
            .bg(theme.color(ColorToken::Pine100))
            .font_family(FONT_MONO.name)
            .text_size(px(10.0 * FONT_MONO.size_adjust))
            .text_color(theme.color(ColorToken::Pine700))
            .child("2")
            .into_any_element();
        let steps = div()
            .flex()
            .flex_col()
            .gap(px(9.0))
            .child(step(
                1,
                icon(IconName::Download),
                m::lc_export_step_download(),
            ))
            .child(step(2, number, m::lc_export_step_sign_in()))
            .child(step(
                3,
                icon(IconName::HardDrive),
                m::lc_export_step_folder(),
            ));
        let card = AuthCard::new("lc-export", m::lc_export_title())
            .eyebrow(m::lc_export_eyebrow())
            .lede(m::lc_export_intro())
            .theme(theme)
            .child(gets)
            .child(parts::reassure(
                IconName::ShieldCheck,
                m::lc_export_reassure(),
                theme,
            ))
            .child(downloads)
            .child(steps)
            .child(parts::legal(m::lc_export_note(), theme));
        parts::frame(
            theme,
            Some(Badge {
                label: m::lc_badge_export(),
                sev: Sev::Plain,
            }),
            Some(self.slot),
            card,
            cx,
        )
    }
}
