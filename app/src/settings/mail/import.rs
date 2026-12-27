use std::path::PathBuf;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement, PathPromptOptions, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled, Task, Text, Window, div,
};
use thelemail_core::account::EXPORT_TOOL_URL;
use thelemail_core::import::{
    self, Failure, FileStatus, ImportItem, ImportSnapshot, MAX_ATTACHMENTS, MAX_EML_BYTES,
};
use thelemail_i18n::m;
use thelemail_ui::a11y::KeyRingExt as _;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::drop::drop_overlay;
use thelemail_ui::face::{Face, FaceHoverExt as _};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::progress::ProgressBar;
use thelemail_ui::rich::Spans;
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::settings::{SettingsCard, SettingsNote, SettingsRow};
use thelemail_ui::spinner::Spinner;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS, RADIUS_CONTROL};

use crate::services::Services;
use crate::settings::account::open_url;
use crate::settings::page::page;

const DROP_GROUP: &str = "settings-import-drop";
const LIST_MAX: f32 = 360.0;
const MIB: f64 = 1024.0 * 1024.0;

pub struct Import {
    account_id: String,
    snapshot: ImportSnapshot,
    unavailable: bool,
    drop_focus: FocusHandle,
    _watch: Task<()>,
}

pub fn new(account_id: String, cx: &mut App) -> Entity<Import> {
    cx.new(|cx| Import::new(account_id, cx))
}

fn is_eml(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("eml"))
}

fn size_label(bytes: u64) -> String {
    if bytes < 1024 {
        m::settings_import_size_b(bytes)
    } else if bytes < 1024 * 1024 {
        m::settings_import_size_kb(format!("{:.0}", bytes as f64 / 1024.0))
    } else {
        m::settings_import_size_mb(format!("{:.1}", bytes as f64 / MIB))
    }
}

fn status_label(status: FileStatus) -> &'static str {
    match status {
        FileStatus::Queued => m::settings_import_status_queued(),
        FileStatus::Importing => m::settings_import_status_importing(),
        FileStatus::Imported => m::settings_import_status_imported(),
        FileStatus::Duplicate => m::settings_import_status_duplicate(),
        FileStatus::Failed => m::settings_import_status_failed(),
    }
}

fn failure_text(item: &ImportItem) -> Option<String> {
    Some(match item.failure.as_ref()? {
        Failure::TooLarge => m::import_error_too_large(
            format!("{:.1}", item.size as f64 / MIB),
            MAX_EML_BYTES / (1024 * 1024),
        ),
        Failure::TooManyAttachments(count) => {
            m::import_error_too_many_attachments(count, MAX_ATTACHMENTS)
        }
        Failure::Parse => m::import_error_parse_failed().to_owned(),
        Failure::QuotaExceeded => m::import_error_quota_exceeded().to_owned(),
        Failure::SubscriptionRequired => m::import_error_subscription_required().to_owned(),
        Failure::FileUnavailable => m::import_error_file_unavailable().to_owned(),
        Failure::KeyUnverified => m::account_key_unverified().to_owned(),
        Failure::KeyUnchecked => m::account_key_unchecked().to_owned(),
        Failure::Other => return None,
    })
}

fn line(size: f32, color: ColorToken, theme: Theme) -> gpui_kit::Div {
    div()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
        .text_color(theme.color(color))
}

impl Import {
    fn new(account_id: String, cx: &mut Context<Self>) -> Self {
        let core = cx.global::<Services>().core().clone();
        let mut changes = import::watch(&core, &account_id);
        let snapshot = changes.borrow().clone();
        let watch = cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                let next = changes.borrow().clone();
                if this
                    .update(cx, |this, cx| {
                        this.snapshot = next;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            unavailable: !snapshot.loaded,
            account_id,
            snapshot,
            drop_focus: cx.focus_handle(),
            _watch: watch,
        }
    }

    fn start(&self, cx: &App) {
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { import::run(&core, &account_id).await });
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| is_eml(p)).collect();
        if paths.is_empty() {
            return;
        }
        let read = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .filter_map(|path| {
                    let name = path.file_name()?.to_string_lossy().into_owned();
                    match std::fs::read(&path) {
                        Ok(bytes) => Some((name, bytes)),
                        Err(err) => {
                            tracing::warn!("import: file not read: {err}");
                            None
                        }
                    }
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let files = read.await;
            let _ = this.update(cx, |this, cx| {
                let core = cx.global::<Services>().core().clone();
                match import::add_files(&core, &this.account_id, files) {
                    Ok(_) => {
                        this.unavailable = false;
                        this.start(cx);
                    }
                    Err(err) => {
                        tracing::warn!("import: files not queued: {err}");
                        this.unavailable = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(m::settings_import_drop().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.add_paths(paths, cx));
        })
        .detach();
    }

    fn clear(&self, cx: &App) {
        let core = cx.global::<Services>().core().clone();
        import::clear_finished(&core, &self.account_id);
    }

    fn drop_zone(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let click = cx.weak_entity();
        let drop = cx.weak_entity();
        div()
            .id("settings-import-zone")
            .group(DROP_GROUP)
            .role(Role::Button)
            .aria_label(m::settings_import_drop())
            .aria_description(m::settings_import_drop_desc())
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .px(px(20.0))
            .py(px(26.0))
            .face_hover(
                Face::new(theme.color(ColorToken::BgSunken))
                    .edge(theme.color(ColorToken::BorderStrong))
                    .dashed(),
                theme.color(ColorToken::BgSunken),
                theme.color(ColorToken::Primary),
            )
            .key_ring(
                &self.drop_focus.clone().tab_index(0),
                RADIUS_CONTROL,
                &theme,
            )
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                let _ = click.update(cx, |this, cx| this.pick(window, cx));
            })
            .on_drop::<ExternalPaths>(move |paths, _, cx| {
                let paths = paths.paths().to_vec();
                let _ = drop.update(cx, |this, cx| this.add_paths(paths, cx));
            })
            .child(
                Icon::hidden(IconName::Upload)
                    .size(20.0)
                    .color(theme.color(ColorToken::FgMuted)),
            )
            .child(
                line(13.5, ColorToken::FgStrong, theme)
                    .font_weight(FontWeight::MEDIUM)
                    .child(m::settings_import_drop()),
            )
            .child(line(12.5, ColorToken::FgMuted, theme).child(m::settings_import_drop_desc()))
            .child(drop_overlay(DROP_GROUP, m::settings_import_drop(), theme))
            .into_any_element()
    }

    fn summary(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = &self.snapshot;
        if s.items.is_empty() {
            return None;
        }
        let mut parts = vec![m::settings_import_done(s.imported() as u64)];
        if s.duplicates() > 0 {
            parts.push(m::settings_import_duplicates(s.duplicates() as u64));
        }
        if s.failed() > 0 {
            parts.push(m::settings_import_failed(s.failed() as u64));
        }
        if s.pending() > 0 {
            parts.push(m::settings_import_pending(s.pending() as u64));
        }
        let total = s.items.len();
        let fraction = s.finished() as f32 / total as f32;
        let this = cx.weak_entity();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when(s.running, |el| {
                            el.child(Spinner::new(
                                "settings-import-spin",
                                13.0,
                                theme.color(ColorToken::FgMuted),
                            ))
                        })
                        .child(line(13.0, ColorToken::Fg, theme).flex_1().min_w_0().child(
                            Text::new("settings-import-summary".into(), parts.join(" · ").into()),
                        ))
                        .when(!s.running && s.finished() > 0, |el| {
                            el.child(
                                Button::new("settings-import-clear")
                                    .variant(Variant::Ghost)
                                    .size(Size::Sm)
                                    .label(m::settings_import_clear())
                                    .theme(theme)
                                    .on_click(move |_, _, cx| {
                                        let _ = this.update(cx, |this, cx| this.clear(cx));
                                    }),
                            )
                        }),
                )
                .when(s.running || s.pending() > 0, |el| {
                    el.child(ProgressBar::new("settings-import-progress", fraction).theme(theme))
                })
                .into_any_element(),
        )
    }

    fn row(&self, index: usize, item: &ImportItem, theme: Theme) -> AnyElement {
        let mut meta = vec![size_label(item.size), status_label(item.status).to_owned()];
        if let Some(error) = failure_text(item) {
            meta.push(error);
        }
        let (icon, color) = match item.status {
            FileStatus::Imported => (IconName::Selected, ColorToken::Success700),
            FileStatus::Duplicate => (IconName::Copy, ColorToken::FgMuted),
            FileStatus::Failed => (IconName::Error, ColorToken::Danger700),
            FileStatus::Importing => (IconName::Sync, ColorToken::Primary),
            FileStatus::Queued => (IconName::Snoozed, ColorToken::FgFaint),
        };
        div()
            .id(SharedString::from(format!("settings-import-item-{index}")))
            .flex()
            .items_center()
            .gap(px(10.0))
            .py(px(7.0))
            .when(index > 0, |el| {
                el.border_t_1()
                    .border_color(theme.color(ColorToken::BorderRow))
            })
            .child(Icon::hidden(icon).size(14.0).color(theme.color(color)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        line(13.0, ColorToken::FgStrong, theme)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(Text::new("name".into(), item.name.clone().into())),
                    )
                    .child(
                        line(12.0, ColorToken::FgMuted, theme)
                            .when(item.status == FileStatus::Failed, |el| {
                                el.text_color(theme.color(ColorToken::Danger700))
                            })
                            .child(Text::new("meta".into(), meta.join(" · ").into())),
                    ),
            )
            .into_any_element()
    }
}

fn export_card(theme: Theme) -> AnyElement {
    SettingsCard::new("import-export")
        .title(m::settings_account_export_title())
        .theme(theme)
        .child(
            SettingsRow::new("import-export-row")
                .title(m::settings_account_export_row())
                .description(m::settings_account_export_desc())
                .control(
                    Button::new("import-export-button")
                        .variant(Variant::Neutral)
                        .size(Size::Sm)
                        .label(m::settings_account_export_button())
                        .trailing(IconName::External)
                        .theme(theme)
                        .on_click(|_, _, _| open_url(EXPORT_TOOL_URL)),
                )
                .theme(theme),
        )
        .into_any_element()
}

impl Render for Import {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let s = self.snapshot.clone();
        let mut card = SettingsCard::new("settings-import-card")
            .title(m::settings_import_title())
            .theme(theme);
        let mut body = div().flex().flex_col().gap(px(14.0)).py(px(14.0));
        if s.locked || self.unavailable {
            body = body.child(
                SettingsNote::new("settings-import-locked", IconName::Secure)
                    .warn()
                    .theme(theme)
                    .child(Text::new(
                        "settings-import-locked-text".into(),
                        m::settings_import_locked().into(),
                    )),
            );
        }
        if !s.running && s.pending() > 0 && !self.unavailable {
            let this = cx.weak_entity();
            body =
                body.child(
                    SettingsNote::new("settings-import-resumable", IconName::Info)
                        .theme(theme)
                        .child(
                            Spans::new(&m::settings_import_resumable(s.pending() as u64))
                                .interactive("settings-import-resume", &theme, move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| this.start(cx));
                                }),
                        ),
                );
        }
        body = body.child(self.drop_zone(theme, cx));
        if let Some(summary) = self.summary(theme, cx) {
            body = body.child(summary);
        }
        if !s.items.is_empty() {
            body = body.child(
                ScrollArea::vertical("settings-import-list")
                    .max_h(px(LIST_MAX))
                    .theme(theme)
                    .children(
                        s.items
                            .iter()
                            .enumerate()
                            .map(|(i, item)| self.row(i, item, theme)),
                    ),
            );
        }
        card = card.child(body);
        page(
            m::settings_import_desc(),
            vec![card.into_any_element(), export_card(theme)],
            theme,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_use_the_web_units() {
        assert_eq!(size_label(900), m::settings_import_size_b(900));
        assert_eq!(size_label(1536), m::settings_import_size_kb("2"));
        assert_eq!(
            size_label(5 * 1024 * 1024 + 1),
            m::settings_import_size_mb("5.0")
        );
    }

    #[test]
    fn only_eml_files_are_taken() {
        assert!(is_eml(std::path::Path::new("/tmp/a.EML")));
        assert!(!is_eml(std::path::Path::new("/tmp/a.eml.txt")));
        assert!(!is_eml(std::path::Path::new("/tmp/eml")));
    }
}
