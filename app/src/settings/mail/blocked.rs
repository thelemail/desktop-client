use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::CoreEvent;
use thelemail_core::api::ApiError;
use thelemail_core::mailbox::block::{
    self, BlockError, BlockedEntry, is_full_address, normalize_address,
};
use thelemail_core::realtime::Entity as HintEntity;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::field::TextField;
use thelemail_ui::icons::IconName;
use thelemail_ui::load_state::LoadState;
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::settings::{SettingsCard, SettingsNote, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

use crate::bridge::{Hub, HubEvent};
use crate::services::Services;
use crate::settings::page::page;
use crate::settings::security::{date_style, fmt_date};
use crate::settings::task;

pub struct Blocked {
    account_id: String,
    entries: Option<Vec<BlockedEntry>>,
    loading: bool,
    load_failed: bool,
    adding: bool,
    input: Entity<InputState>,
    add_error: Option<&'static str>,
    add_busy: bool,
    confirm: Option<BlockedEntry>,
    unblock_busy: bool,
    unblock_error: Option<&'static str>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(account_id: String, window: &mut Window, cx: &mut App) -> Entity<Blocked> {
    cx.new(|cx| Blocked::new(account_id, window, cx))
}

fn block_error(err: &BlockError) -> &'static str {
    match err {
        BlockError::Locked | BlockError::Api(ApiError::SessionLost) => {
            m::mailbox_block_unlock_required()
        }
        BlockError::Unconfirmed(_) | BlockError::SealFailed => m::mailbox_block_seal_failed(),
        BlockError::Api(_) => m::settings_blocked_block_failed(),
    }
}

impl Blocked {
    fn new(account_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("name@example.com"));
        let hub = cx.global::<Hub>().0.clone();
        let subscriptions = vec![
            cx.subscribe_in(
                &input,
                window,
                |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.add(window, cx),
                    InputEvent::Change if this.add_error.is_some() => {
                        this.add_error = None;
                        cx.notify();
                    }
                    _ => {}
                },
            ),
            cx.subscribe(&hub, |this: &mut Self, _, event, cx| {
                if let HubEvent::Core(CoreEvent::Hint(hint)) = event
                    && hint.account_id == this.account_id
                    && hint.kind.entity == HintEntity::BlockedSender
                {
                    this.load(cx);
                }
            }),
        ];
        let mut this = Self {
            account_id,
            entries: None,
            loading: false,
            load_failed: false,
            adding: false,
            input,
            add_error: None,
            add_busy: false,
            confirm: None,
            unblock_busy: false,
            unblock_error: None,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run(
            cx,
            async move { block::blocked(&core, &account_id).await },
            |this, result, cx| {
                this.loading = false;
                match result {
                    Ok(entries) => {
                        this.entries = Some(entries);
                        this.load_failed = false;
                    }
                    Err(err) => {
                        tracing::warn!("blocked: load failed: {err:?}");
                        this.load_failed = true;
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn start_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = true;
        self.add_error = None;
        self.input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn cancel_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.add_busy {
            return;
        }
        self.adding = false;
        self.add_error = None;
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.add_busy {
            return;
        }
        let address = normalize_address(self.input.read(cx).value().as_ref());
        if !is_full_address(&address) {
            self.add_error = Some(m::settings_blocked_invalid_address());
            cx.notify();
            return;
        }
        self.add_busy = true;
        self.add_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let blocked = address.clone();
        task::run_in(
            window,
            cx,
            async move { block::block_sender(&core, &account_id, &blocked).await },
            move |this, result, window, cx| {
                this.add_busy = false;
                match result {
                    Ok(sender) => {
                        this.entries.get_or_insert_default().insert(
                            0,
                            BlockedEntry {
                                id: sender.id,
                                created_at: sender.created_at,
                                address: Some(address),
                            },
                        );
                        this.adding = false;
                        this.input.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                    Err(err) => {
                        tracing::warn!("blocked: add failed: {err:?}");
                        this.add_error = Some(block_error(&err));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn unblock(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.confirm.clone() else {
            return;
        };
        if self.unblock_busy {
            return;
        }
        self.unblock_busy = true;
        self.unblock_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let id = entry.id.clone();
        task::run(
            cx,
            async move { block::unblock(&core, &account_id, &id).await },
            move |this, result, cx| {
                this.unblock_busy = false;
                match result {
                    Ok(()) => {
                        if let Some(entries) = this.entries.as_mut() {
                            entries.retain(|e| e.id != entry.id);
                        }
                        this.confirm = None;
                    }
                    Err(err) => {
                        tracing::warn!("blocked: unblock failed: {err:?}");
                        this.unblock_error = Some(m::settings_blocked_unblock_failed());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn row(&self, entry: &BlockedEntry, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let style = date_style(&self.account_id, cx);
        let this = cx.weak_entity();
        let open = entry.clone();
        let title = match &entry.address {
            Some(address) => div().child(Text::new("title".into(), address.clone().into())),
            None => div()
                .italic()
                .text_color(theme.color(ColorToken::FgMuted))
                .child(Text::new(
                    "title".into(),
                    m::settings_blocked_address_encrypted().into(),
                )),
        };
        SettingsRow::new(SharedString::from(format!("blocked-{}", entry.id)))
            .icon(IconName::BlockPerson)
            .title_content(title)
            .description(m::settings_blocked_on(fmt_date(
                Some(&entry.created_at),
                &style,
            )))
            .control(
                Button::new(SharedString::from(format!("blocked-unblock-{}", entry.id)))
                    .variant(Variant::Ghost)
                    .size(Size::Sm)
                    .icon(IconName::Trash)
                    .accessibility_label(m::settings_blocked_unblock())
                    .tooltip(m::settings_blocked_unblock())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let open = open.clone();
                        let _ = this.update(cx, |this, cx| {
                            this.confirm = Some(open);
                            this.unblock_error = None;
                            cx.notify();
                        });
                    }),
            )
            .theme(theme)
            .into_any_element()
    }

    fn add_row(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        if !self.adding {
            return SettingsRow::new("blocked-add")
                .control(
                    Button::new("blocked-add-open")
                        .tonal()
                        .size(Size::Sm)
                        .icon(IconName::Add)
                        .label(m::settings_blocked_add())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = this.update(cx, |this, cx| this.start_adding(window, cx));
                        }),
                )
                .theme(theme)
                .into_any_element();
        }
        let submit = this.clone();
        let cancel = this.clone();
        let escape = this.clone();
        div()
            .id("blocked-add-form")
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(16.0))
            .py(px(12.0))
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "escape" {
                    let _ = escape.update(cx, |this, cx| this.cancel_adding(window, cx));
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().flex_1().min_w_0().child(
                            TextField::new("blocked-add-field", &self.input)
                                .label(m::settings_blocked_add_aria())
                                .invalid(self.add_error.is_some())
                                .disabled(self.add_busy)
                                .theme(theme),
                        ),
                    )
                    .child(
                        Button::new("blocked-add-submit")
                            .size(Size::Sm)
                            .label(m::settings_blocked_block())
                            .busy(self.add_busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = submit.update(cx, |this, cx| this.add(window, cx));
                            }),
                    )
                    .child(
                        Button::new("blocked-add-cancel")
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .label(m::common_cancel())
                            .disabled(self.add_busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ =
                                    cancel.update(cx, |this, cx| this.cancel_adding(window, cx));
                            }),
                    ),
            )
            .when_some(self.add_error, |el, error| {
                el.child(
                    div()
                        .font_family(FONT_SANS.name)
                        .text_size(px(12.5 * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::Danger700))
                        .child(Text::new("blocked-add-error".into(), error.into())),
                )
            })
            .into_any_element()
    }

    fn dialog(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entry = self.confirm.as_ref()?;
        let confirm = cx.weak_entity();
        let close = cx.weak_entity();
        Some(
            ConfirmDialog::new(
                "blocked-unblock-dialog",
                m::settings_blocked_unblock_title(),
                m::settings_blocked_unblock(),
            )
            .open(true)
            .icon(IconName::BlockPerson)
            .subtitle(
                entry
                    .address
                    .clone()
                    .unwrap_or_else(|| m::settings_blocked_sealed_address().to_owned()),
            )
            .busy(self.unblock_busy)
            .error(self.unblock_error)
            .theme(theme)
            .child(div().child(Text::new(
                "blocked-unblock-body".into(),
                m::settings_blocked_unblock_body().into(),
            )))
            .on_confirm(move |_, cx| {
                let _ = confirm.update(cx, |this, cx| this.unblock(cx));
            })
            .on_close(move |_, cx| {
                let _ = close.update(cx, |this, cx| {
                    if !this.unblock_busy {
                        this.confirm = None;
                        cx.notify();
                    }
                });
            })
            .into_any_element(),
        )
    }
}

impl Render for Blocked {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.weak_entity();
        let mut card = SettingsCard::new("blocked-card")
            .title(m::settings_blocked_title())
            .theme(theme);
        match self.entries.clone() {
            None if self.load_failed => {
                card = card.child(
                    LoadState::error("blocked-failed", m::settings_blocked_load_failed())
                        .retrying(self.loading)
                        .on_retry(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| this.load(cx));
                        })
                        .theme(theme),
                );
            }
            None => {
                card = card.child(
                    LoadState::loading("blocked-loading", m::common_loading())
                        .rows(2)
                        .theme(theme),
                );
            }
            Some(entries) => {
                card = card.badge(
                    div()
                        .font_family(FONT_SANS.name)
                        .text_size(px(12.5 * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "blocked-count".into(),
                            m::settings_blocked_count(entries.len() as u64).into(),
                        )),
                );
                if entries.iter().any(|e| e.address.is_none()) {
                    card = card.child(
                        div().px(px(12.0)).py(px(8.0)).child(
                            SettingsNote::new("blocked-sealed", IconName::Secure)
                                .theme(theme)
                                .child(Text::new(
                                    "blocked-sealed-text".into(),
                                    m::settings_blocked_sealed_note().into(),
                                )),
                        ),
                    );
                }
                if self.load_failed {
                    let retry = this.clone();
                    card = card.child(
                        LoadState::error(
                            "blocked-refresh-failed",
                            m::settings_blocked_load_failed(),
                        )
                        .retrying(self.loading)
                        .on_retry(move |_, _, cx| {
                            let _ = retry.update(cx, |this, cx| this.load(cx));
                        })
                        .theme(theme),
                    );
                }
                if entries.is_empty() {
                    card = card.child(
                        EmptyState::new("blocked-empty", m::settings_blocked_empty())
                            .icon(IconName::BlockPerson)
                            .description(m::settings_blocked_empty_desc())
                            .compact()
                            .theme(theme),
                    );
                }
                for entry in &entries {
                    card = card.child(self.row(entry, theme, cx));
                }
                card = card.child(self.add_row(theme, cx));
            }
        }
        let dialog = self.dialog(theme, cx);
        div()
            .child(page(
                m::settings_blocked_desc(),
                vec![card.into_any_element()],
                theme,
            ))
            .children(dialog)
    }
}
