use gpui_kit::base::Align;
use gpui_kit::{
    AnyElement, Context, ElementId, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    WeakEntity, div,
};
use thelemail_core::ocr_text;
use thelemail_i18n::m;
use thelemail_search::attachments::{OCR_LANGS, OcrScan};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::choice::{Checkbox, Mark};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::Popover;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

use super::Reader;
use crate::services::Services;

const WIDTH: f32 = 300.0;

const NAMES: [(&str, &str); 5] = [
    ("eng", "English"),
    ("por", "Português"),
    ("rus", "Русский"),
    ("fra", "Français"),
    ("deu", "Deutsch"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Note {
    Idle,
    Pick,
    Started,
    Gone,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ScanPanel {
    picked: Vec<&'static str>,
    note: Note,
    open: bool,
}

impl ScanPanel {
    pub(super) fn of(scan: &OcrScan) -> Self {
        Self {
            picked: picked_of(scan.langs.as_deref()),
            note: Note::Idle,
            open: false,
        }
    }
}

pub(super) fn picked_of(langs: Option<&str>) -> Vec<&'static str> {
    let Some(langs) = langs else {
        return OCR_LANGS.to_vec();
    };
    let chosen: Vec<&str> = langs.split('+').collect();
    let picked: Vec<&'static str> = OCR_LANGS
        .iter()
        .copied()
        .filter(|l| chosen.contains(l))
        .collect();
    if picked.is_empty() {
        OCR_LANGS.to_vec()
    } else {
        picked
    }
}

pub(super) fn toggled(picked: &[&'static str], lang: &'static str) -> Vec<&'static str> {
    OCR_LANGS
        .iter()
        .copied()
        .filter(|l| (*l == lang) != picked.contains(l))
        .collect()
}

fn note_text(note: Note) -> (&'static str, Tone) {
    match note {
        Note::Idle => ("", Tone::Hint),
        Note::Pick => (m::desktop_scan_languages_pick(), Tone::Bad),
        Note::Started => (m::desktop_scan_languages_started(), Tone::Ok),
        Note::Gone => (m::desktop_scan_languages_gone(), Tone::Bad),
        Note::Failed => (m::desktop_scan_languages_failed(), Tone::Bad),
    }
}

impl Reader {
    pub(super) fn scan_panel_for(
        &self,
        message_id: &str,
        attachment_id: &str,
        cx: &Context<Self>,
    ) -> Option<ScanPanel> {
        let core = cx.global::<Services>().core().clone();
        ocr_text::scan_languages(&core, &self.account_id, message_id, attachment_id)
            .map(|scan| ScanPanel::of(&scan))
    }

    fn scan_panel(&mut self) -> Option<&mut ScanPanel> {
        self.viewer.as_mut().and_then(|v| v.scan.as_mut())
    }

    fn set_scan_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if let Some(panel) = self.scan_panel() {
            panel.open = open;
            if open {
                panel.note = Note::Idle;
            }
            cx.notify();
        }
    }

    fn toggle_scan_lang(&mut self, lang: &'static str, cx: &mut Context<Self>) {
        if let Some(panel) = self.scan_panel() {
            panel.picked = toggled(&panel.picked, lang);
            panel.note = Note::Idle;
            cx.notify();
        }
    }

    fn read_scan_again(&mut self, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_ref() else {
            return;
        };
        let (message, attachment) = (viewer.message_id.clone(), viewer.attachment_id());
        let Some(picked) = viewer.scan.as_ref().map(|p| p.picked.clone()) else {
            return;
        };
        let note = if picked.is_empty() {
            Note::Pick
        } else {
            let services = cx.global::<Services>();
            let core = services.core().clone();
            let _guard = services.runtime().enter();
            match ocr_text::narrow(&core, &self.account_id, &message, &attachment, &picked) {
                Ok(true) => Note::Started,
                Ok(false) => Note::Gone,
                Err(err) => {
                    tracing::warn!("search: reading a scan again failed: {err}");
                    Note::Failed
                }
            }
        };
        if let Some(panel) = self.scan_panel() {
            panel.note = note;
            cx.notify();
        }
    }
}

pub(super) fn control(
    panel: &ScanPanel,
    key: &str,
    theme: Theme,
    this: WeakEntity<Reader>,
) -> AnyElement {
    let id = |name: &str| ElementId::Name(SharedString::from(format!("{name}-{key}")));
    let change = this.clone();
    let picked = panel.picked.clone();
    let (note, tone) = note_text(panel.note);
    let trigger_id = id("att-viewer-scan-langs");
    let content = {
        let this = this.clone();
        let check_id = key.to_owned();
        let status_id = id("att-viewer-scan-note");
        let action_id = id("att-viewer-scan-read");
        move |_| {
            let checks = NAMES.iter().map(|(code, name)| {
                let this = this.clone();
                let code: &'static str = code;
                Checkbox::new(ElementId::Name(SharedString::from(format!(
                    "att-viewer-scan-{code}-{check_id}"
                ))))
                .checked(picked.contains(&code))
                .label(*name)
                .theme(theme)
                .on_change(move |_: Mark, _, cx| {
                    this.update(cx, |r, cx| r.toggle_scan_lang(code, cx)).ok();
                })
            });
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .font_family(FONT_SANS.name)
                        .text_size(px(14.0 * FONT_SANS.size_adjust))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.color(ColorToken::FgStrong))
                        .child(m::desktop_scan_languages_title()),
                )
                .child(
                    div()
                        .min_w_0()
                        .font_family(FONT_SANS.name)
                        .text_size(px(12.5 * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(m::desktop_scan_languages_desc()),
                )
                .child(div().flex().flex_col().gap(px(6.0)).children(checks))
                .child(Status::new(status_id).tone(tone).text(note).theme(theme))
                .child(
                    Button::new(action_id)
                        .primary()
                        .size(Size::Sm)
                        .block()
                        .label(m::desktop_scan_languages_action())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |r, cx| r.read_scan_again(cx)).ok();
                        }),
                )
        }
    };
    Popover::new(id("att-viewer-scan-popover"))
        .label(m::desktop_scan_languages())
        .width(WIDTH)
        .align(Align::End)
        .open(panel.open, move |open, _, cx| {
            change.update(cx, |r, cx| r.set_scan_open(open, cx)).ok();
        })
        .theme(theme)
        .trigger(move |open, toggle, focus| {
            Button::new(trigger_id)
                .ghost()
                .size(Size::IconSm)
                .icon(IconName::Language)
                .tooltip(m::desktop_scan_languages())
                .accessibility_label(m::desktop_scan_languages())
                .expanded(open)
                .track_focus(&focus)
                .theme(theme)
                .on_click(move |_, window, cx| toggle(window, cx))
        })
        .content(content)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_subset_is_restored_in_pack_order() {
        assert_eq!(picked_of(None), OCR_LANGS.to_vec());
        assert_eq!(picked_of(Some("deu+eng")), vec!["eng", "deu"]);
        assert_eq!(picked_of(Some("xx")), OCR_LANGS.to_vec());
    }

    #[test]
    fn toggling_keeps_pack_order() {
        let picked = toggled(&["eng", "deu"], "rus");
        assert_eq!(picked, vec!["eng", "rus", "deu"]);
        assert_eq!(toggled(&picked, "eng"), vec!["rus", "deu"]);
        assert!(toggled(&["deu"], "deu").is_empty());
    }
}
