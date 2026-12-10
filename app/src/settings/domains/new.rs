use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Subscription, Text, Window, div,
};
use thelemail_core::domains::errors::{create_error, create_message};
use thelemail_core::domains::input::domain_from_input;
use thelemail_core::domains::store;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::field::{FieldLabel, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::load_state::LoadState;
use thelemail_ui::settings::{GROUP_GAP, SettingsCard, SettingsNote, UpgradeNudge};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::{Ctx, can_add_domains, load, server_now, text, watch};
use crate::router::SettingsSection;
use crate::services::Services;
use crate::settings::task;

pub struct NewDomain {
    ctx: Ctx,
    name: Entity<InputState>,
    submitting: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, window: &mut Window, cx: &mut App) -> Entity<NewDomain> {
    cx.new(|cx| NewDomain::new(ctx, window, cx))
}

impl NewDomain {
    fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("example.com"));
        let subscriptions = vec![
            watch(ctx.account_id.clone(), window, cx),
            cx.subscribe_in(
                &name,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(cx),
                    InputEvent::Change => {
                        this.error = None;
                        cx.notify();
                    }
                    _ => {}
                },
            ),
        ];
        load(cx, &ctx.account_id);
        Self {
            ctx,
            name,
            submitting: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(clean) = domain_from_input(&self.typed(cx)) else {
            return;
        };
        if self.submitting {
            return;
        }
        self.submitting = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move { store::create(&core, &account_id, &clean).await },
            |this, result, cx| match result {
                Ok(made) => {
                    (this.ctx.replace)(SettingsSection::Domain(made.domain.id), cx);
                }
                Err(err) => {
                    tracing::warn!("domains: create failed: {err:?}");
                    this.submitting = false;
                    this.error = Some(create_message(&create_error(&err), server_now(cx)));
                    cx.notify();
                }
            },
        )
        .detach();
    }

    fn form(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let typed = self.typed(cx);
        let valid = domain_from_input(&typed).is_some();
        let status = match (&self.error, typed.is_empty() || valid) {
            (Some(error), _) => Status::new("domain-new-status")
                .tone(Tone::Bad)
                .text(error.clone()),
            (None, false) => Status::new("domain-new-status")
                .tone(Tone::Bad)
                .rich(&m::settings_domains_new_invalid()),
            (None, true) => Status::new("domain-new-status"),
        };
        let open = self.ctx.open.clone();
        let submit = cx.weak_entity();
        let pane = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .px(px(18.0))
            .py(px(18.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(FieldLabel::new(m::settings_domains_new_name()).theme(theme))
                    .child(
                        TextField::new("domain-new-name", &self.name)
                            .mono()
                            .invalid(self.error.is_some() || !(typed.is_empty() || valid))
                            .label(m::settings_domains_new_name())
                            .theme(theme),
                    )
                    .child(status.theme(theme)),
            )
            .child(
                SettingsNote::new("domain-new-note", IconName::CircleInfo)
                    .theme(theme)
                    .child(Text::new(
                        "dns-note".into(),
                        m::settings_domains_new_dns_note().into(),
                    )),
            );
        let foot = div()
            .flex()
            .items_center()
            .px(px(18.0))
            .py(px(14.0))
            .child(
                Button::new("domain-new-cancel")
                    .variant(Variant::Ghost)
                    .icon(IconName::ArrowLeft)
                    .label(m::common_cancel())
                    .theme(theme)
                    .on_click(move |_, _, cx| open(SettingsSection::Domains, cx)),
            )
            .child(div().flex_1())
            .child(
                Button::new("domain-new-continue")
                    .primary()
                    .label(m::common_continue())
                    .busy(self.submitting)
                    .busy_label(m::settings_domains_new_adding())
                    .trailing(IconName::ArrowRight)
                    .disabled(!valid || self.submitting)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = submit.update(cx, |this, cx| this.submit(cx));
                    }),
            );
        SettingsCard::new("domain-new-card")
            .title(m::settings_domains_new_title())
            .theme(theme)
            .child(pane)
            .child(foot)
            .into_any_element()
    }
}

impl Render for NewDomain {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let upgrade = self.ctx.upgrade.clone();
        let body = match can_add_domains(cx, &self.ctx.account_id) {
            None => LoadState::loading("domain-new-loading", m::common_loading())
                .rows(2)
                .theme(theme)
                .into_any_element(),
            Some(false) => UpgradeNudge::new(
                "domain-new-upgrade",
                m::settings_domains_nudge_title(),
                m::settings_domains_nudge_desc(),
            )
            .theme(theme)
            .on_click(move |_, _, cx| upgrade(cx))
            .into_any_element(),
            Some(true) => self.form(theme, cx),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP * 0.5))
            .child(text(13.5, ColorToken::FgMuted, theme).child(Text::new(
                "domain-new-desc".into(),
                m::settings_domains_new_desc().into(),
            )))
            .child(body)
    }
}
