use std::rc::Rc;
use std::sync::Arc;
use thelemail_ui::text::TextTokens as _;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Subscription, Text, Window, div,
};
use thelemail_core::CoreEvent;
use thelemail_core::account;
use thelemail_core::account::draft::{Draft, Edit, Server};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::Switch;
use thelemail_ui::icons::IconName;
use thelemail_ui::load_state::LoadState;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;

use super::keys::Keys;
use super::{Ctx, Launch, contact};
use crate::bridge::{Hub, HubEvent};
use crate::services::Services;
use crate::settings::ceremony::HostEvent;
use crate::settings::page::{page, reload, set};

const WAIT_ROWS: usize = 2;

pub struct Privacy {
    ctx: Ctx,
    keys: Entity<Keys>,
    open_blocked: Rc<dyn Fn(&mut App)>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, open_blocked: Rc<dyn Fn(&mut App)>, cx: &mut App) -> Entity<Privacy> {
    cx.new(|cx| Privacy::new(ctx, open_blocked, cx))
}

impl Privacy {
    fn new(ctx: Ctx, open_blocked: Rc<dyn Fn(&mut App)>, cx: &mut Context<Self>) -> Self {
        let keys = cx.new(|cx| Keys::new(ctx.clone(), cx));
        let done = cx.subscribe(&ctx.host, |this: &mut Self, _, event: &HostEvent, cx| {
            let HostEvent::Completed(_) = event;
            this.keys.update(cx, |keys, cx| keys.load(cx));
        });
        let hub = cx.global::<Hub>().0.clone();
        let profile = cx.subscribe(&hub, |this: &mut Self, _, event, cx| {
            if let HubEvent::Core(CoreEvent::ProfileChanged { account_id }) = event
                && *account_id == this.ctx.account_id
            {
                this.keys.update(cx, |_, cx| cx.notify());
            }
        });
        let core = cx.global::<Services>().core().clone();
        let account_id = ctx.account_id.clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { account::load_profile(&core, &account_id).await });
        Self {
            ctx,
            keys,
            open_blocked,
            _subscriptions: vec![done, profile],
        }
    }

    fn blocked(&self, theme: Theme) -> AnyElement {
        let open = self.open_blocked.clone();
        SettingsCard::new("privacy-unwanted")
            .title(m::settings_privacy_unwanted())
            .theme(theme)
            .child(
                SettingsRow::new("blocked-senders")
                    .title(m::settings_nav_blocked())
                    .description(m::settings_privacy_blocked_desc())
                    .control(
                        Button::new("blocked-senders-manage")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .label(m::settings_manage())
                            .trailing(IconName::Next)
                            .theme(theme)
                            .on_click(move |_, _, cx| open(cx)),
                    )
                    .theme(theme),
            )
            .into_any_element()
    }
}

impl Render for Privacy {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let ctx = self.ctx.clone();
        page(
            m::settings_privacy_desc(),
            vec![
                card(&self.ctx.draft, theme).into_any_element(),
                self.blocked(theme),
                self.keys.clone().into_any_element(),
                contact::card(theme, move |window, cx| {
                    ctx.launch(Launch::ImportKey, window, cx)
                })
                .into_any_element(),
            ],
            theme,
        )
    }
}

fn card(draft: &Arc<Draft>, theme: Theme) -> impl IntoElement {
    let card = SettingsCard::new("privacy-card")
        .title(m::settings_security_privacy())
        .theme(theme)
        .child(
            SettingsRow::new("privacy-remote")
                .title(m::settings_security_remote_images())
                .description(m::settings_security_remote_images_desc())
                .control(
                    div()
                        .figures(11.0)
                        .text_color(theme.color(ColorToken::Success700))
                        .child(Text::new(
                            "always-proxied".into(),
                            m::settings_security_always_proxied().into(),
                        )),
                )
                .theme(theme),
        );
    match draft.server() {
        Server::Pending => card.child(
            LoadState::loading("privacy-loading", m::common_loading())
                .rows(WAIT_ROWS)
                .theme(theme),
        ),
        Server::Failed => {
            let retry = draft.clone();
            card.child(
                LoadState::error("privacy-failed", m::settings_load_failed())
                    .on_retry(move |_, _, cx| reload(&retry, cx))
                    .theme(theme),
            )
        }
        Server::Loaded(values) => {
            let strip = draft.clone();
            let spam = draft.clone();
            card.child(
                SettingsRow::new("privacy-strip")
                    .title(m::settings_security_strip_tracking())
                    .description(m::settings_security_strip_tracking_desc())
                    .control(
                        Switch::new("privacy-strip-switch")
                            .checked(values.privacy.strip_tracking_params)
                            .accessibility_label(m::settings_security_strip_tracking())
                            .theme(theme)
                            .on_change(move |on, _, cx| set(&strip, Edit::StripTrack(on), cx)),
                    )
                    .theme(theme),
            )
            .child(
                SettingsRow::new("privacy-spam")
                    .title(m::settings_security_spam_headers())
                    .description(m::settings_security_spam_headers_desc())
                    .control(
                        Switch::new("privacy-spam-switch")
                            .checked(values.share_spam_headers())
                            .accessibility_label(m::settings_security_spam_headers())
                            .theme(theme)
                            .on_change(move |on, _, cx| set(&spam, Edit::ShareSpamHeaders(on), cx)),
                    )
                    .theme(theme),
            )
        }
    }
}
