mod signature;

use std::rc::Rc;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement,
    PathPromptOptions, Render, SharedString, Styled, Subscription, Task, Text, Window, div,
};
use thelemail_core::CoreEvent;
use thelemail_core::account::draft::Draft;
use thelemail_core::account::profile::{self, AvatarError};
use thelemail_core::account::profile_draft::ProfileDraft;
use thelemail_core::account::{self};
use thelemail_core::addresses;
use thelemail_core::api::me::Me;
use thelemail_core::api::workspaces::{self, MemberRole};
use thelemail_core::compose::identities::{AccountAddress, identity_label, reply_choices};
use thelemail_core::compose::signature_edit;
use thelemail_i18n::m;
use thelemail_ui::avatar::{palette_slot, sender};
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::choice::Switch;
use thelemail_ui::feedback::Link;
use thelemail_ui::field::TextField;
use thelemail_ui::field::{Select, SelectChanged, SelectOption};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::{GROUP_GAP, SettingsCard, SettingsRow};
use thelemail_ui::skeleton::Skeleton;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use self::signature::SignatureEditor;
use super::task;
use crate::bridge::{Hub, HubEvent};
use crate::services::Services;

const AVATAR: f32 = 64.0;
const SAME_AS_SENDING: &str = "";
const AVATAR_MAX_MB: usize = 5;
const FIELD_WIDTH: f32 = 280.0;

pub struct Ctx {
    pub account_id: String,
    pub email: String,
    pub draft: Arc<Draft>,
    pub open_addresses: Rc<dyn Fn(&mut App)>,
}

pub struct Profile {
    ctx: Ctx,
    profile: Arc<ProfileDraft>,
    name: Entity<InputState>,
    reply: Entity<Select>,
    picker: Entity<Select>,
    signature: Entity<SignatureEditor>,
    chosen: Option<String>,
    role: Option<MemberRole>,
    avatar_busy: bool,
    avatar_error: Option<SharedString>,
    signatures_failed: bool,
    _subscriptions: Vec<Subscription>,
    _watch: Task<()>,
}

pub fn new(ctx: Ctx, window: &mut Window, cx: &mut App) -> Entity<Profile> {
    cx.new(|cx| Profile::new(ctx, window, cx))
}

fn role_label(role: &MemberRole) -> Option<&'static str> {
    match role {
        MemberRole::Owner => Some(m::settings_member_role_owner()),
        MemberRole::Admin => Some(m::settings_member_role_admin()),
        MemberRole::Member => Some(m::settings_member_role_member()),
        MemberRole::Other(_) => None,
    }
}

impl Profile {
    fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let runtime = services.runtime().clone();
        let profile = {
            let _guard = runtime.enter();
            ProfileDraft::for_core(&core, ctx.account_id.clone(), &ctx.draft)
        };
        let name = cx.new(|cx| InputState::new(window, cx));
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
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = this.name.read(cx).value().to_string();
                    if this.profile.name().as_deref() != Some(value.as_str()) {
                        let _guard = cx.global::<Services>().runtime().enter();
                        this.profile.set_name(value);
                    }
                }
            }),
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
            name,
            reply,
            picker,
            signature,
            chosen: None,
            role: None,
            avatar_busy: false,
            avatar_error: None,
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
        cx.global::<Services>().runtime().spawn({
            let core = core.clone();
            let account_id = account_id.clone();
            async move {
                tokio::join!(
                    account::load_profile(&core, &account_id),
                    addresses::load(&core, &account_id),
                );
            }
        });
        self.load_signatures(cx);
        let api_core = core.clone();
        let role_account = account_id.clone();
        task::run(
            cx,
            async move { workspaces::my_role(api_core.api(), &role_account).await },
            |this, role, cx| {
                match role {
                    Ok(role) => this.role = role,
                    Err(err) => tracing::warn!("profile: workspace role failed: {err:?}"),
                }
                cx.notify();
            },
        )
        .detach();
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
            let name = self.profile.name().unwrap_or_default();
            let focused = self.name.read(cx).focus_handle(cx).is_focused(window);
            if !focused && self.name.read(cx).value().as_ref() != name {
                self.name
                    .update(cx, |state, cx| state.set_value(name, window, cx));
            }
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

    fn pick_avatar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.avatar_busy {
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(m::desktop_profile_choose_photo().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = cx
                .background_executor()
                .spawn(async move { std::fs::read(&path) })
                .await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(bytes) => this.upload_avatar(bytes, cx),
                Err(err) => {
                    tracing::warn!("profile: reading the photo failed: {err}");
                    this.avatar_error = Some(m::settings_profile_avatar_upload_failed().into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn upload_avatar(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.avatar_busy = true;
        self.avatar_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move { profile::set_avatar(&core, &account_id, bytes).await },
            |this, result, cx| {
                this.avatar_busy = false;
                this.avatar_error = match result {
                    Ok(()) => None,
                    Err(AvatarError::TooLarge) => {
                        Some(m::desktop_profile_avatar_size(AVATAR_MAX_MB).into())
                    }
                    Err(AvatarError::Unsupported) => Some(m::settings_profile_avatar_type().into()),
                    Err(AvatarError::Api(err)) => {
                        tracing::warn!("profile: avatar upload failed: {err:?}");
                        Some(m::settings_profile_avatar_upload_failed().into())
                    }
                };
                cx.notify();
            },
        )
        .detach();
    }

    fn remove_avatar(&mut self, cx: &mut Context<Self>) {
        if self.avatar_busy {
            return;
        }
        self.avatar_busy = true;
        self.avatar_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move { profile::remove_avatar(&core, &account_id).await },
            |this, result, cx| {
                this.avatar_busy = false;
                if let Err(err) = result {
                    tracing::warn!("profile: removing the avatar failed: {err:?}");
                    this.avatar_error = Some(m::settings_profile_avatar_remove_failed().into());
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn header(&self, me: Option<&Me>, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let email = me
            .map(|me| me.email.clone())
            .unwrap_or_else(|| self.ctx.email.clone());
        let name = self.profile.name().unwrap_or_default();
        let shown = if name.trim().is_empty() {
            email.clone()
        } else {
            name.trim().to_owned()
        };
        let mut who = sender(&name, &email, None);
        who.slot = palette_slot(&self.ctx.account_id);
        let avatar_path = me.and_then(|me| me.avatar_path.clone());
        let avatar = crate::avatars::own_avatar(
            cx,
            "profile-avatar",
            &self.ctx.account_id,
            avatar_path.as_deref(),
            &who,
        )
        .size(AVATAR)
        .tones(ColorToken::Pine100, ColorToken::Pine700)
        .theme(theme);
        let this = cx.weak_entity();
        let change = {
            let this = this.clone();
            Button::new("profile-avatar-change")
                .tonal()
                .size(Size::IconXs)
                .icon(IconName::Camera)
                .tooltip(m::settings_profile_change_photo())
                .busy(self.avatar_busy)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.pick_avatar(window, cx));
                })
        };
        let remove = avatar_path.is_some().then(|| {
            let this = this.clone();
            Button::new("profile-avatar-remove")
                .ghost()
                .size(Size::IconXs)
                .icon(IconName::TrashCan)
                .tooltip(m::settings_profile_remove_avatar())
                .disabled(self.avatar_busy)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.remove_avatar(cx));
                })
        });
        let text = |size: f32, color: ColorToken| {
            div()
                .min_w_0()
                .font_family(FONT_SANS.name)
                .text_size(px(size * FONT_SANS.size_adjust))
                .text_color(theme.color(color))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
        };
        div()
            .flex()
            .items_center()
            .gap(px(16.0))
            .px(px(20.0))
            .py(px(18.0))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(px(AVATAR))
                    .child(avatar)
                    .child(
                        div()
                            .absolute()
                            .right(px(-4.0))
                            .bottom(px(-4.0))
                            .child(change),
                    )
                    .when_some(remove, |el, remove| {
                        el.child(div().absolute().right(px(-4.0)).top(px(-4.0)).child(remove))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(
                        text(16.0, ColorToken::Fg)
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(Text::new("profile-shown".into(), shown.into())),
                    )
                    .child(
                        text(13.0, ColorToken::FgMuted)
                            .child(Text::new("profile-email".into(), email.into())),
                    )
                    .when_some(self.role.as_ref().and_then(role_label), |el, role| {
                        el.child(
                            div().flex().pt(px(4.0)).child(
                                Badge::new("profile-role", role)
                                    .tone(BadgeTone::Brand)
                                    .theme(theme),
                            ),
                        )
                    })
                    .child(
                        text(12.5, ColorToken::Danger700)
                            .h(px(18.0))
                            .when_some(self.avatar_error.clone(), |el, error| {
                                el.child(Text::new("profile-avatar-error".into(), error))
                            }),
                    ),
            )
            .into_any_element()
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
                        .px(px(20.0))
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
                .px(px(20.0))
                .py(px(16.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(note(
                            "profile-signature-editing",
                            IconName::User,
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
                .child(note("profile-signature-hint", IconName::CircleInfo, &hint)),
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

impl Render for Profile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let me = self.me(cx);
        let addresses = self.addresses(cx);
        let header = self.header(me.as_ref(), theme, cx);
        let identity = SettingsCard::new("profile-card")
            .theme(theme)
            .child(header)
            .child(
                SettingsRow::new("profile-name")
                    .title(m::settings_profile_display_name())
                    .description(m::settings_profile_display_name_desc())
                    .control(
                        div().w(px(FIELD_WIDTH)).child(
                            TextField::new("profile-name-field", &self.name)
                                .label(m::settings_profile_display_name())
                                .disabled(me.is_none())
                                .theme(theme),
                        ),
                    )
                    .theme(theme),
            )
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
        div()
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP))
            .child(
                div()
                    .font_family(FONT_SANS.name)
                    .text_size(px(13.5 * FONT_SANS.size_adjust))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(Text::new(
                        "profile-desc".into(),
                        m::settings_profile_desc().into(),
                    )),
            )
            .child(identity)
            .child(signature)
    }
}
