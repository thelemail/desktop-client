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
use thelemail_core::api::me::Me;
use thelemail_core::api::workspaces::{self, MemberRole};
use thelemail_i18n::m;
use thelemail_ui::avatar::{palette_slot, sender};
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::field::TextField;
use thelemail_ui::icons::IconName;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use super::page::page;
use super::task;
use crate::bridge::{Hub, HubEvent};
use crate::services::Services;

const AVATAR: f32 = 64.0;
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
    role: Option<MemberRole>,
    avatar_busy: bool,
    avatar_error: Option<SharedString>,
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
            cx.subscribe_in(&hub, window, |this, _, event, window, cx| {
                let HubEvent::Core(event) = event else {
                    return;
                };
                match event {
                    CoreEvent::ProfileChanged { account_id }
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
            role: None,
            avatar_busy: false,
            avatar_error: None,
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
            async move { account::load_profile(&core, &account_id).await }
        });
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

    fn me(&self, cx: &App) -> Option<Me> {
        cx.global::<Services>()
            .core()
            .account()
            .profile(&self.ctx.account_id)
            .data()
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
                .icon(IconName::Trash)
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
}

impl Render for Profile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let me = self.me(cx);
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
            );
        let open = self.ctx.open_addresses.clone();
        let addresses = SettingsCard::new("profile-addresses-card")
            .title(m::settings_nav_addresses())
            .theme(theme)
            .child(
                SettingsRow::new("profile-addresses")
                    .title(m::settings_profile_addresses())
                    .description(m::settings_profile_addresses_desc())
                    .control(
                        Button::new("profile-addresses-manage")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .label(m::settings_manage())
                            .trailing(IconName::Next)
                            .theme(theme)
                            .on_click(move |_, _, cx| open(cx)),
                    )
                    .theme(theme),
            );
        page(
            m::settings_profile_desc(),
            vec![identity.into_any_element(), addresses.into_any_element()],
            theme,
        )
    }
}
