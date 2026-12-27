use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::{
    AnyElement, Context, IntoElement, ParentElement, Render, SharedString, Styled, WeakEntity,
    Window, div,
};
use serde::Deserialize;
use thelemail_core::api::external_keys::ExternalKeyTrust;
use thelemail_core::directory::codes::{Details, DirectoryCode, Refusal};
use thelemail_core::trust::{RecipientBlock, TrustFacts, derive};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::theme::{ActiveTokens, Theme};

use crate::gallery::{caption, frame, section};
use crate::language::Language;
use crate::mail::trust::{DirectoryFailDialog, Sender, TofuDialog, TrustMark};
use crate::router::GalleryTab;

const TIERS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../fixtures/trust/tiers.json"
));
const BLOCKS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../fixtures/trust/send-block.json"
));
const SIGNER: &str = "6e2f3c81a0b4d7e95c13f02a8b7d4e6f9a0c1b2d";
const NAME: &str = "Ada Calloway";

#[derive(Deserialize)]
struct TierCase {
    locale: String,
    name: String,
    facts: TrustFacts,
}

#[derive(Deserialize)]
struct Tiers {
    cases: Vec<TierCase>,
}

#[derive(Deserialize)]
struct BlockCase {
    locale: String,
    name: String,
    code: Option<String>,
    details: Option<Details>,
    shared: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExternalTrust {
    fingerprint: String,
    #[serde(default)]
    previous_fingerprint: Option<String>,
    #[serde(default)]
    previous_first_seen_at: Option<String>,
}

#[derive(Deserialize)]
struct ExternalCase {
    locale: String,
    name: String,
    trust: ExternalTrust,
}

#[derive(Deserialize)]
struct Blocks {
    directory: Vec<BlockCase>,
    external: Vec<ExternalCase>,
}

pub struct TrustGallery {
    tiers: Vec<(String, TrustFacts)>,
    blocks: Vec<(String, RecipientBlock)>,
    shown: Option<usize>,
    open: bool,
}

fn english<T>(cases: Vec<T>, locale: impl Fn(&T) -> &str) -> Vec<T> {
    cases.into_iter().filter(|c| locale(c) == "en").collect()
}

impl TrustGallery {
    pub fn new() -> Self {
        let tiers: Tiers = serde_json::from_str(TIERS).unwrap_or(Tiers { cases: Vec::new() });
        let blocks: Blocks = serde_json::from_str(BLOCKS).unwrap_or(Blocks {
            directory: Vec::new(),
            external: Vec::new(),
        });
        let mut shown_blocks = Vec::new();
        for case in english(blocks.directory, |c| &c.locale) {
            if !(case.name.ends_with(" full")
                || case.name.ends_with(" shared")
                || case.name == "unverified")
            {
                continue;
            }
            let block = match case.code.as_deref().and_then(DirectoryCode::parse) {
                Some(code) => {
                    let mut refusal = Refusal::new(code, case.details.unwrap_or_default());
                    refusal.shared = case.shared;
                    RecipientBlock::refused(&refusal, "ada@calloway.thelemail.test", SIGNER)
                }
                None => RecipientBlock::unverified("ada@calloway.thelemail.test", SIGNER),
            };
            shown_blocks.push((case.name, block));
        }
        for case in english(blocks.external, |c| &c.locale) {
            let trust = ExternalKeyTrust {
                fingerprint: case.trust.fingerprint,
                previous_fingerprint: case.trust.previous_fingerprint,
                previous_first_seen_at: case.trust.previous_first_seen_at,
                ..ExternalKeyTrust::default()
            };
            shown_blocks.push((
                format!("external {}", case.name),
                RecipientBlock::external("ana@proton.me", &trust),
            ));
        }
        Self {
            tiers: english(tiers.cases, |c| &c.locale)
                .into_iter()
                .map(|c| (c.name, c.facts))
                .collect(),
            blocks: shown_blocks,
            shown: None,
            open: false,
        }
    }

    fn marks(&self, theme: &Theme) -> AnyElement {
        let side = format!("{:?}", theme.appearance);
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(self.tiers.iter().enumerate().map(|(i, (name, facts))| {
                let trust = Rc::new(derive(facts));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(caption(format!("{name} · {}", trust.tier.as_str()), theme))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                TrustMark::chip(
                                    format!("{side}-trust-chip-{i}"),
                                    Sender::Known(trust.clone()),
                                )
                                .theme(*theme)
                                .on_confirm(|pending, _, cx| pending.finish(true, cx)),
                            )
                            .child(
                                TrustMark::chip(
                                    format!("{side}-trust-dot-{i}"),
                                    Sender::Known(trust.clone()),
                                )
                                .compact(true)
                                .theme(*theme)
                                .on_confirm(|pending, _, cx| pending.finish(false, cx)),
                            )
                            .child(
                                TrustMark::fixed(format!("{side}-trust-static-{i}"), trust)
                                    .theme(*theme),
                            ),
                    )
            }))
            .into_any_element()
    }

    fn launchers(&self, theme: &Theme, this: &WeakEntity<Self>) -> AnyElement {
        let side = format!("{:?}", theme.appearance);
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .children(self.blocks.iter().enumerate().map(|(i, (name, _))| {
                let this = this.clone();
                Button::new(SharedString::from(format!("{side}-block-{i}")))
                    .size(Size::Sm)
                    .label(SharedString::from(name.clone()))
                    .theme(*theme)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |g, cx| {
                            g.shown = Some(i);
                            g.open = true;
                            cx.notify();
                        })
                        .ok();
                    })
            }))
            .into_any_element()
    }

    fn dialog(&self, theme: Theme, this: &WeakEntity<Self>) -> Option<AnyElement> {
        let i = self.shown?;
        let (_, block) = self.blocks.get(i)?;
        let close = {
            let this = this.clone();
            move |_: &mut Window, cx: &mut gpui_kit::App| {
                this.update(cx, |g, cx| {
                    g.open = false;
                    cx.notify();
                })
                .ok();
            }
        };
        let id = format!("trust-gallery-dialog-{i}");
        let open = self.open;
        Some(match block {
            RecipientBlock::KeyChange(k) => TofuDialog::key_change(id, NAME, k)
                .open(open)
                .theme(theme)
                .on_send_anyway(close.clone())
                .on_cancel(close)
                .into_any_element(),
            RecipientBlock::ExternalKeyChange(k) => TofuDialog::external(id, "", k)
                .open(open)
                .theme(theme)
                .on_send_anyway(close.clone())
                .on_cancel(close)
                .into_any_element(),
            RecipientBlock::Directory(d) => DirectoryFailDialog::new(id, NAME, d.clone())
                .open(open)
                .theme(theme)
                .on_edit_recipient(close.clone())
                .on_retry(close.clone())
                .on_cancel(close)
                .into_any_element(),
        })
    }
}

impl Render for TrustGallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = *cx.tokens();
        let language = *cx.global::<Language>();
        let this = cx.entity().downgrade();
        let dialog = self.dialog(current, &this);
        frame(GalleryTab::Trust, &current, language, |theme| {
            div()
                .flex()
                .flex_col()
                .gap(px(28.0))
                .child(section("Send blocks", self.launchers(theme, &this), theme))
                .child(section("Trust marks", self.marks(theme), theme))
                .into_any_element()
        })
        .children(dialog)
    }
}
