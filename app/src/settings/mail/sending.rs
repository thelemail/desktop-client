use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Subscription, Task, Text, Window, div,
};
use thelemail_core::CoreEvent;
use thelemail_core::account;
use thelemail_core::account::draft::{Draft, Edit, Server};
use thelemail_core::account::profile_draft::ProfileDraft;
use thelemail_core::addresses;
use thelemail_core::api::me::Me;
use thelemail_core::compose::identities::{AccountAddress, identity_label, reply_choices};
use thelemail_core::compose::signature_edit;
use thelemail_i18n::m;
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::choice::Switch;
use thelemail_ui::feedback::Link;
use thelemail_ui::field::{Select, SelectChanged, SelectOption};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::skeleton::Skeleton;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

use super::signature::SignatureEditor;
use crate::bridge::{Hub, HubEvent};
use crate::services::Services;
use crate::settings::page::{page, reload, set};
use crate::settings::task;

const SAME_AS_SENDING: &str = "";
const FIELD_WIDTH: f32 = 280.0;

pub struct Ctx {
    pub account_id: String,
    pub draft: Arc<Draft>,
    pub open_addresses: Rc<dyn Fn(&mut App)>,
}

pub struct Sending {
    ctx: Ctx,
    profile: Arc<ProfileDraft>,
    reply: Entity<Select>,
    picker: Entity<Select>,
    signature: Entity<SignatureEditor>,
    chosen: Option<String>,
    signatures_failed: bool,
    _subscriptions: Vec<Subscription>,
    _watch: Task<()>,
}

pub fn new(ctx: Ctx, window: &mut Window, cx: &mut App) -> Entity<Sending> {
    cx.new(|cx| Sending::new(ctx, window, cx))
}

fn toggle(
    id: &'static str,
    title: &'static str,
    description: Option<&'static str>,
    on: bool,
    draft: &Arc<Draft>,
    edit: fn(bool) -> Edit,
    theme: Theme,
) -> SettingsRow {
    let draft = draft.clone();
    let row = SettingsRow::new(id).title(title);
    let row = match description {
        Some(text) => row.description(text),
        None => row,
    };
    row.control(
        Switch::new(id)
            .checked(on)
            .accessibility_label(title)
            .theme(theme)
            .on_change(move |on, _, cx| set(&draft, edit(on), cx)),
    )
    .theme(theme)
}

fn checks(draft: &Arc<Draft>, theme: Theme) -> AnyElement {
    let card = SettingsCard::new("sending-card")
        .title(m::settings_sending_before_title())
        .theme(theme);
    let card = match draft.server() {
        Server::Pending => card.child(
            LoadState::loading("sending-loading", m::common_loading())
                .rows(3)
                .theme(theme),
        ),
        Server::Failed => {
            let retry = draft.clone();
            card.child(
                LoadState::error("sending-failed", m::settings_load_failed())
                    .on_retry(move |_, _, cx| reload(&retry, cx))
                    .theme(theme),
            )
        }
        Server::Loaded(values) => {
            let composing = values.composing;
            card.child(toggle(
                "sending-external",
                m::settings_sending_confirm_external(),
                Some(m::settings_sending_confirm_external_desc()),
                composing.confirm_external,
                draft,
                Edit::ConfirmExternal,
                theme,
            ))
            .child(toggle(
                "sending-subject",
                m::settings_sending_warn_subject(),
                None,
                composing.confirm_subject,
                draft,
                Edit::ConfirmSubject,
                theme,
            ))
            .child(toggle(
                "sending-unencrypted",
                m::settings_sending_warn_unencrypted(),
                Some(m::settings_sending_warn_unencrypted_desc()),
                composing.confirm_unencrypted,
                draft,
                Edit::ConfirmUnencrypted,
                theme,
            ))
        }
    };
    card.into_any_element()
}

impl Sending {
    fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let runtime = services.runtime().clone();
        let profile = {
            let _guard = runtime.enter();
            ProfileDraft::for_core(&core, ctx.account_id.clone(), &ctx.draft)
        };
        let reply = cx.new(|cx| {
            Select::new("profile-reply", Vec::new(), cx).label(m::settings_profile_reply_address())
        });
        let picker = cx.new(|cx| {
            Select::new("profile-signature-for", Vec::new(), cx)
                .label(m::settings_profile_signature_identity())
        });
        let signature =
            cx.new(|cx| SignatureEditor::new(ctx.account_id.clone(), profile.clone(), window, cx));
        let hub = cx.global::<Hub>().0.clone();
        let subscriptions = vec![
            cx.subscribe(&reply, |this, _, event: &SelectChanged, cx| {
                let value =
                    (event.value.as_ref() != SAME_AS_SENDING).then(|| event.value.to_string());
                let _guard = cx.global::<Services>().runtime().enter();
                this.profile.set_reply(value);
                cx.notify();
            }),
            cx.subscribe_in(
                &picker,
                window,
                |this, _, event: &SelectChanged, window, cx| {
                    this.chosen = Some(event.value.to_string());
                    this.refresh(window, cx);
                },
            ),
            cx.subscribe_in(&hub, window, |this, _, event, window, cx| {
                let HubEvent::Core(event) = event else {
                    return;
                };
                match event {
                    CoreEvent::ProfileChanged { account_id }
                    | CoreEvent::AddressesChanged { account_id }
                        if *account_id == this.ctx.account_id =>
                    {
                        this.refresh(window, cx)
                    }
                    _ => {}
                }
            }),
        ];
        let mut changes = profile.subscribe();
        let watch = cx.spawn_in(window, async move |this, cx| {
            while changes.changed().await.is_ok() {
                if this
                    .update_in(cx, |this, window, cx| this.refresh(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut this = Self {
            ctx,
            profile,
            reply,
            picker,
            signature,
            chosen: None,
            signatures_failed: false,
            _subscriptions: subscriptions,
            _watch: watch,
        };
        this.load(cx);
        this.refresh(window, cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        cx.global::<Services>().runtime().spawn(async move {
            tokio::join!(
                account::load_profile(&core, &account_id),
                addresses::load(&core, &account_id),
            );
        });
        self.load_signatures(cx);
    }

    fn load_signatures(&mut self, cx: &mut Context<Self>) {
        self.signatures_failed = false;
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        let profile = self.profile.clone();
        task::run(
            cx,
            async move {
                let loaded = signature_edit::load(&core, &account_id).await;
                match loaded {
                    Ok(list) => {
                        profile.sync_signatures(list);
                        true
                    }
                    Err(err) => {
                        tracing::warn!("profile: loading signatures failed: {err:?}");
                        false
                    }
                }
            },
            |this, ok, cx| {
                this.signatures_failed = !ok;
                cx.notify();
            },
        )
        .detach();
    }

    fn me(&self, cx: &App) -> Option<Me> {
        cx.global::<Services>()
            .core()
            .account()
            .profile(&self.ctx.account_id)
            .data()
            .cloned()
    }

    fn addresses(&self, cx: &App) -> Option<Vec<AccountAddress>> {
        cx.global::<Services>()
            .core()
            .addresses()
            .get(&self.ctx.account_id)
            .data()
            .cloned()
    }

    fn signature_address(&self, addresses: &[AccountAddress]) -> Option<AccountAddress> {
        self.chosen
            .as_deref()
            .and_then(|id| addresses.iter().find(|a| a.id == id))
            .or_else(|| addresses.iter().find(|a| a.is_primary))
            .or_else(|| addresses.first())
            .cloned()
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(me) = self.me(cx) {
            self.profile.sync_me(&me);
        }
        let addresses = self.addresses(cx).unwrap_or_default();
        let current = self.profile.reply();
        let mut options = vec![SelectOption::new(
            SAME_AS_SENDING,
            m::settings_profile_reply_same(),
        )];
        options.extend(
            reply_choices(&addresses, current.as_deref())
                .into_iter()
                .map(|a| {
                    SelectOption::new(a.id.clone(), identity_label(a.name.as_deref(), &a.email))
                }),
        );
        let selected = current.unwrap_or_default();
        self.reply.update(cx, |select, cx| {
            select.set_options(options, cx);
            select.set_selected_value(&selected, cx);
        });
        let target = self.signature_address(&addresses);
        let picks = addresses
            .iter()
            .map(|a| SelectOption::new(a.id.clone(), identity_label(a.name.as_deref(), &a.email)))
            .collect();
        let chosen = target.as_ref().map(|a| a.id.clone()).unwrap_or_default();
        self.picker.update(cx, |select, cx| {
            select.set_options(picks, cx);
            select.set_selected_value(&chosen, cx);
        });
        let signer = target.as_ref().and_then(|a| {
            if a.shared {
                a.name.clone()
            } else {
                a.name.clone().or_else(|| self.profile.name())
            }
        });
        self.signature.update(cx, |editor, cx| {
            editor.sync(target.as_ref(), signer, window, cx)
        });
        cx.notify();
    }

    fn sending(&self, addresses: Option<&[AccountAddress]>, theme: Theme) -> AnyElement {
        let Some(addresses) = addresses else {
            return Skeleton::new("profile-sending-wait")
                .w(px(180.0))
                .h(14.0)
                .into_any_element();
        };
        let primary = addresses.iter().find(|a| !a.shared && a.is_primary);
        match primary {
            Some(a) => {
                let open = self.ctx.open_addresses.clone();
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.0))
                    .min_w_0()
                    .child(
                        div()
                            .font_family(FONT_SANS.name)
                            .text_size(px(13.0 * FONT_SANS.size_adjust))
                            .text_color(theme.color(ColorToken::Fg))
                            .child(Text::new(
                                "profile-sending-identity".into(),
                                identity_label(a.name.as_deref(), &a.email).into(),
                            )),
                    )
                    .child(
                        Link::new(
                            "profile-sending-change",
                            m::settings_profile_sending_identity_change(),
                        )
                        .size(13.0)
                        .theme(theme)
                        .on_click(move |_, _, cx| open(cx)),
                    )
                    .into_any_element()
            }
            None => div()
                .font_family(FONT_SANS.name)
                .text_size(px(13.0 * FONT_SANS.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(Text::new(
                    "profile-sending-empty".into(),
                    m::settings_profile_sending_identity_empty().into(),
                ))
                .into_any_element(),
        }
    }

    fn signature_card(
        &self,
        addresses: Option<&[AccountAddress]>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = addresses.and_then(|a| self.signature_address(a));
        let picker = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .font_family(FONT_SANS.name)
            .text_size(px(12.5 * FONT_SANS.size_adjust))
            .text_color(theme.color(ColorToken::FgMuted))
            .child(Text::new(
                "profile-signature-for-label".into(),
                m::settings_profile_signature_for().into(),
            ))
            .when(addresses.is_some_and(|a| !a.is_empty()), |el| {
                el.child(div().w(px(240.0)).child(self.picker.clone()))
            });
        let card = SettingsCard::new("profile-signature-card")
            .title(m::settings_profile_signature())
            .badge(picker)
            .theme(theme);
        if self.signatures_failed {
            let this = cx.weak_entity();
            return card
                .child(
                    LoadState::error("profile-signature-failed", m::settings_load_failed())
                        .on_retry(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| this.load_signatures(cx));
                        })
                        .theme(theme),
                )
                .into_any_element();
        }
        if addresses.is_none() || !self.profile.signatures_loaded() {
            return card
                .child(
                    LoadState::loading("profile-signature-loading", m::common_loading())
                        .rows(4)
                        .theme(theme),
                )
                .into_any_element();
        }
        let Some(target) = target else {
            return card
                .child(
                    div()
                        .py(px(16.0))
                        .font_family(FONT_SANS.name)
                        .text_size(px(13.0 * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "profile-signature-empty".into(),
                            m::settings_profile_signature_empty().into(),
                        )),
                )
                .into_any_element();
        };
        let editor = self.signature.read(cx);
        let locked = editor.locked();
        let enabled = editor.draft().enabled;
        let append = editor.draft().append_on_reply;
        let shown = target
            .name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| target.email.clone());
        let note = |id: &'static str, icon: IconName, rich: &thelemail_i18n::Rich| {
            div()
                .flex()
                .items_start()
                .gap(px(6.0))
                .font_family(FONT_SANS.name)
                .text_size(px(12.5 * FONT_SANS.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(
                    div()
                        .pt(px(2.0))
                        .child(Icon::hidden(icon).size(13.0).color(ColorToken::FgMuted)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Spans::new(rich).text(id, &theme)),
                )
        };
        let hint = if target.shared {
            m::settings_profile_signature_hint_shared(&target.email)
        } else {
            m::settings_profile_signature_hint(&target.email)
        };
        let enable = self.signature.downgrade();
        let replies = self.signature.downgrade();
        card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .py(px(16.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(note(
                            "profile-signature-editing",
                            IconName::Profile,
                            &m::settings_profile_signature_editing(&shown),
                        ))
                        .when(target.shared, |el| {
                            el.child(
                                Badge::new(
                                    "profile-signature-shared",
                                    m::settings_profile_shared(),
                                )
                                .tone(BadgeTone::Brand)
                                .theme(theme),
                            )
                        }),
                )
                .child(self.signature.clone())
                .child(note("profile-signature-hint", IconName::Info, &hint)),
        )
        .child(
            SettingsRow::new("profile-signature-default")
                .title(m::settings_profile_signature_default())
                .description(m::settings_profile_signature_default_desc())
                .control(
                    Switch::new("profile-signature-default-switch")
                        .checked(enabled)
                        .disabled(locked)
                        .accessibility_label(m::settings_profile_signature_default())
                        .theme(theme)
                        .on_change(move |on, _, cx| {
                            let _ = enable.update(cx, |editor, cx| editor.set_enabled(on, cx));
                        }),
                )
                .theme(theme),
        )
        .child(
            SettingsRow::new("profile-signature-replies")
                .title(m::settings_profile_signature_replies())
                .description(m::settings_profile_signature_replies_desc())
                .control(
                    Switch::new("profile-signature-replies-switch")
                        .checked(append)
                        .disabled(locked || !enabled)
                        .accessibility_label(m::settings_profile_signature_replies())
                        .theme(theme)
                        .on_change(move |on, _, cx| {
                            let _ = replies.update(cx, |editor, cx| editor.set_append(on, cx));
                        }),
                )
                .theme(theme),
        )
        .into_any_element()
    }
}

impl Render for Sending {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let addresses = self.addresses(cx);
        let identity = SettingsCard::new("sending-identity-card")
            .title(m::settings_sending_identity_title())
            .theme(theme)
            .child(
                SettingsRow::new("profile-sending")
                    .title(m::settings_profile_sending_identity())
                    .description(m::settings_profile_sending_identity_desc())
                    .control(self.sending(addresses.as_deref(), theme))
                    .theme(theme),
            )
            .child(
                SettingsRow::new("profile-reply")
                    .title(m::settings_profile_reply_address())
                    .description(m::settings_profile_reply_address_desc())
                    .control(div().w(px(FIELD_WIDTH)).child(self.reply.clone()))
                    .theme(theme),
            );
        let signature = self.signature_card(addresses.as_deref(), theme, cx);
        page(
            m::settings_sending_desc(),
            vec![
                identity.into_any_element(),
                signature,
                checks(&self.ctx.draft, theme),
            ],
            theme,
        )
    }
}
