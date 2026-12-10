use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled, Subscription, Text, Window, div,
};
use thelemail_core::addresses::manage::{self, AddressView};
use thelemail_core::addresses::model::{
    AddressHealth, AddressKind, AddressRow, lede_for, primary_block, primary_block_note,
};
use thelemail_i18n::m;
use thelemail_ui::badge::Badge;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::field::TextField;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::{GROUP_GAP, SettingsCard, SettingsNote, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, RADIUS_SURFACE};
use thelemail_ui::zoom::px;

use super::delegations::{self, Delegations};
use super::forwarding::{self, Forwarding};
use super::{Ctx, chip, current, launch_alias, load, mono, person_avatar, row_badges, text, watch};
use crate::router::SettingsSection;
use crate::services::Services;
use crate::settings::task;

const FIELD_WIDTH: f32 = 220.0;
const HERO_CHIP: f32 = 44.0;
const PERSON: f32 = 28.0;

pub struct Detail {
    ctx: Ctx,
    address_id: String,
    name: Entity<InputState>,
    seeded: Option<String>,
    saving: bool,
    name_error: Option<SharedString>,
    promoting: bool,
    promote_error: Option<SharedString>,
    removing: bool,
    removal_busy: bool,
    removal_error: Option<SharedString>,
    delegations: Option<Entity<Delegations>>,
    forwarding: Option<Entity<Forwarding>>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, address_id: String, window: &mut Window, cx: &mut App) -> Entity<Detail> {
    cx.new(|cx| Detail::new(ctx, address_id, window, cx))
}

fn current_name(view: &AddressView, row: &AddressRow) -> String {
    let alias = row.shared_alias_id.as_deref().and_then(|id| view.alias(id));
    alias
        .map(|a| a.name.clone())
        .or_else(|| {
            view.source
                .iter()
                .find(|a| a.id == row.id)
                .and_then(|a| a.name.clone())
        })
        .unwrap_or_default()
}

impl Detail {
    fn new(ctx: Ctx, address_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = cx
            .global::<Services>()
            .core()
            .account()
            .profile(&ctx.account_id)
            .data()
            .map(|me| me.full_name.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| m::settings_address_display_name().to_owned());
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscriptions = vec![
            watch(ctx.account_id.clone(), window, cx),
            cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        load(cx, &ctx.account_id);
        Self {
            ctx,
            address_id,
            name,
            seeded: None,
            saving: false,
            name_error: None,
            promoting: false,
            promote_error: None,
            removing: false,
            removal_busy: false,
            removal_error: None,
            delegations: None,
            forwarding: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn is_for(&self, address_id: &str) -> bool {
        self.address_id == address_id
    }

    fn seed(&mut self, view: &AddressView, row: &AddressRow, window: &mut Window, cx: &mut App) {
        if self.seeded.as_deref() == Some(row.id.as_str()) {
            return;
        }
        self.seeded = Some(row.id.clone());
        let name = current_name(view, row);
        self.name
            .update(cx, |state, cx| state.set_value(name, window, cx));
    }

    fn draft(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn save_name(&mut self, row: AddressRow, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.name_error = None;
        cx.notify();
        let name = self.draft(cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move { manage::rename(&core, &account_id, &row, &name).await },
            |this, result, cx| {
                this.saving = false;
                if let Err(err) = result {
                    tracing::warn!("address: rename failed: {err:?}");
                    this.name_error = Some(m::settings_address_save_name_failed().into());
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn promote(&mut self, cx: &mut Context<Self>) {
        if self.promoting {
            return;
        }
        self.promoting = true;
        self.promote_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        let id = self.address_id.clone();
        task::run(
            cx,
            async move { manage::make_primary(&core, &account_id, &id).await },
            |this, result, cx| {
                this.promoting = false;
                if let Err(err) = result {
                    tracing::warn!("address: make primary failed: {err:?}");
                    this.promote_error = Some(m::settings_address_promote_failed().into());
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn confirm_removal(&mut self, row: AddressRow, cx: &mut Context<Self>) {
        if self.removal_busy {
            return;
        }
        self.removal_busy = true;
        self.removal_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move { manage::remove(&core, &account_id, &row).await },
            |this, result, cx| {
                this.removal_busy = false;
                match result {
                    Ok(()) => {
                        this.removing = false;
                        (this.ctx.open)(SettingsSection::Addresses, cx);
                    }
                    Err(err) => {
                        tracing::warn!("address: remove failed: {err:?}");
                        this.removal_error = Some(m::settings_address_remove_failed().into());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn hero(&self, view: &AddressView, row: &AddressRow, theme: Theme) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(chip(row.kind, HERO_CHIP, theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                text(18.0, ColorToken::FgStrong, theme)
                                    .id("address-hero-title")
                                    .role(Role::Heading)
                                    .aria_level(2)
                                    .aria_label(SharedString::from(row.title.clone()))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(row.title.clone()),
                            )
                            .children(row_badges(row, true, theme)),
                    )
                    .child(text(13.0, ColorToken::FgMuted, theme).child(Text::new(
                        "address-hero-lede".into(),
                        lede_for(&view.context, row).into(),
                    ))),
            )
            .into_any_element()
    }

    fn alert(
        id: &'static str,
        icon: IconName,
        title: &'static str,
        body: String,
        action: Option<AnyElement>,
        theme: Theme,
    ) -> AnyElement {
        div()
            .id(id)
            .flex()
            .items_start()
            .gap(px(10.0))
            .px(px(16.0))
            .py(px(12.0))
            .rounded(px(RADIUS_SURFACE))
            .bg(theme.color(ColorToken::Warning100))
            .child(
                div().pt(px(2.0)).child(
                    Icon::hidden(icon)
                        .size(15.0)
                        .color(theme.color(ColorToken::Warning700)),
                ),
            )
            .child(
                text(13.0, ColorToken::Warning700, theme)
                    .flex_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Text::new("title".into(), title.into())),
                    )
                    .child(Text::new("body".into(), body.into())),
            )
            .children(action)
            .into_any_element()
    }

    fn alerts(&self, view: &AddressView, row: &AddressRow, theme: Theme) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if row.health == AddressHealth::Suspended {
            let action = row
                .custom_domain_id
                .clone()
                .filter(|id| view.manage && view.domain(id).is_some())
                .map(|id| {
                    let open = self.ctx.open.clone();
                    Button::new("address-suspended-action")
                        .tonal()
                        .size(Size::Sm)
                        .label(m::settings_address_suspended_action())
                        .theme(theme)
                        .on_click(move |_, _, cx| open(SettingsSection::Domain(id.clone()), cx))
                        .into_any_element()
                });
            out.push(Self::alert(
                "address-suspended",
                IconName::CircleExclamation,
                m::settings_address_suspended_title(),
                m::settings_address_suspended_body(&row.domain),
                action,
                theme,
            ));
        }
        if row.rotation_required {
            let action = row
                .shared_alias_id
                .clone()
                .filter(|_| row.can_manage_people)
                .map(|alias| {
                    let ctx = self.ctx.clone();
                    Button::new("address-rotate-action")
                        .tonal()
                        .size(Size::Sm)
                        .label(m::settings_address_manage_people())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            launch_alias(&ctx, Some(alias.clone()), window, cx)
                        })
                        .into_any_element()
                });
            out.push(Self::alert(
                "address-rotate",
                IconName::Key,
                m::settings_address_rotate_title(),
                m::settings_address_rotate_body().to_owned(),
                action,
                theme,
            ));
        }
        out
    }

    fn identity(
        &self,
        view: &AddressView,
        row: &AddressRow,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !row.can_rename && !row.is_own_personal {
            let note = if row.kind == AddressKind::Shared {
                m::settings_address_shared_member_note().to_owned()
            } else {
                let name = row
                    .people
                    .first()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| m::settings_address_another_member_lower().to_owned());
                m::settings_address_belongs_to(name)
            };
            return SettingsNote::new("address-not-mine", IconName::CircleInfo)
                .theme(theme)
                .child(Text::new("note".into(), note.into()))
                .into_any_element();
        }
        let mut card = SettingsCard::new("address-identity")
            .title(m::settings_address_identity())
            .theme(theme);
        if row.can_rename {
            let dirty = self.draft(cx) != current_name(view, row).trim();
            let this = cx.weak_entity();
            let target = row.clone();
            card = card.child(
                SettingsRow::new("address-name")
                    .title(m::settings_address_display_name())
                    .description(if row.kind == AddressKind::Shared {
                        m::settings_address_display_name_shared_desc()
                    } else {
                        m::settings_address_display_name_desc()
                    })
                    .control(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div().w(px(FIELD_WIDTH)).child(
                                    TextField::new("address-name-field", &self.name)
                                        .label(m::settings_address_display_name())
                                        .theme(theme),
                                ),
                            )
                            .child(
                                Button::new("address-name-save")
                                    .variant(if dirty {
                                        Variant::Primary
                                    } else {
                                        Variant::Neutral
                                    })
                                    .size(Size::Sm)
                                    .label(if self.saving {
                                        m::settings_address_saving()
                                    } else {
                                        m::common_save()
                                    })
                                    .disabled(!dirty || self.saving)
                                    .theme(theme)
                                    .on_click(move |_, _, cx| {
                                        let target = target.clone();
                                        let _ =
                                            this.update(cx, |this, cx| this.save_name(target, cx));
                                    }),
                            ),
                    )
                    .theme(theme),
            );
            if let Some(error) = self.name_error.clone() {
                card = card.child(
                    text(12.5, ColorToken::Danger700, theme)
                        .px(px(18.0))
                        .pb(px(12.0))
                        .child(Text::new("name-error".into(), error)),
                );
            }
        }
        if row.is_own_personal {
            let note = primary_block_note(primary_block(row), &row.domain);
            let description = match note {
                Some(note) => format!("{} {note}", m::settings_address_primary_desc()),
                None => m::settings_address_primary_desc().to_owned(),
            };
            let control = if row.is_primary {
                Badge::new("address-primary-badge", m::settings_address_primary())
                    .tone(thelemail_ui::badge::BadgeTone::Brand)
                    .theme(theme)
                    .into_any_element()
            } else {
                let this = cx.weak_entity();
                Button::new("address-make-primary")
                    .tonal()
                    .size(Size::Sm)
                    .icon(IconName::Star)
                    .label(m::settings_address_make_primary())
                    .disabled(!row.can_promote || self.promoting)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.promote(cx));
                    })
                    .into_any_element()
            };
            card = card.child(
                SettingsRow::new("address-primary")
                    .title(m::settings_address_primary_title())
                    .description(description)
                    .control(control)
                    .theme(theme),
            );
            if let Some(error) = self.promote_error.clone() {
                card = card.child(
                    text(12.5, ColorToken::Danger700, theme)
                        .px(px(18.0))
                        .pb(px(12.0))
                        .child(Text::new("promote-error".into(), error)),
                );
            }
        }
        card.into_any_element()
    }

    fn people(&self, row: &AddressRow, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if row.kind != AddressKind::Shared {
            return None;
        }
        let change = row
            .shared_alias_id
            .clone()
            .filter(|_| row.can_manage_people)
            .map(|alias| {
                let ctx = self.ctx.clone();
                Button::new("address-change-people")
                    .tonal()
                    .size(Size::Sm)
                    .icon(IconName::Users)
                    .label(m::settings_address_change_people())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        launch_alias(&ctx, Some(alias.clone()), window, cx)
                    })
            });
        let badge = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .when(!row.used_by.is_empty(), |el| {
                el.child(text(12.0, ColorToken::FgFaint, theme).child(Text::new(
                    "address-used-people".into(),
                    m::settings_address_used_people(row.people.len() as u64).into(),
                )))
            })
            .children(change);
        let people: Vec<AnyElement> = row
            .people
            .iter()
            .map(|p| {
                let you = p.account_id == self.ctx.account_id;
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(18.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(theme.color(ColorToken::BorderSoft))
                    .child(person_avatar(
                        cx,
                        &self.ctx.account_id,
                        "address-person",
                        p,
                        PERSON,
                        theme,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        text(13.5, ColorToken::FgStrong, theme)
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(Text::new(
                                                SharedString::from(format!(
                                                    "person-{}-name",
                                                    p.account_id
                                                ))
                                                .into(),
                                                p.name.clone().into(),
                                            )),
                                    )
                                    .when(you, |el| {
                                        el.child(
                                            text(11.5, ColorToken::FgFaint, theme).child(
                                                Text::new(
                                                    SharedString::from(format!(
                                                        "person-{}-you",
                                                        p.account_id
                                                    ))
                                                    .into(),
                                                    m::settings_address_you_tag().into(),
                                                ),
                                            ),
                                        )
                                    }),
                            )
                            .child(mono(12.0, ColorToken::FgMuted, theme).child(Text::new(
                                SharedString::from(format!("person-{}-email", p.account_id)).into(),
                                p.email.clone().into(),
                            ))),
                    )
                    .child(
                        text(12.0, ColorToken::FgFaint, theme)
                            .flex_none()
                            .child(Text::new(
                                SharedString::from(format!("person-{}-role", p.account_id)).into(),
                                m::settings_address_person_role().into(),
                            )),
                    )
                    .into_any_element()
            })
            .collect();
        Some(
            SettingsCard::new("address-people")
                .title(m::settings_address_people())
                .badge(badge)
                .theme(theme)
                .children(people)
                .child(
                    SettingsNote::new("address-people-note", IconName::CircleInfo)
                        .theme(theme)
                        .child(Text::new(
                            "note".into(),
                            m::settings_address_people_note().into(),
                        )),
                )
                .into_any_element(),
        )
    }

    fn danger(&self, row: &AddressRow, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !row.can_remove {
            return None;
        }
        let title = if row.kind == AddressKind::Shared {
            m::settings_address_remove_shared().to_owned()
        } else if row.is_mine {
            m::settings_address_remove_card().to_owned()
        } else {
            let name = row
                .people
                .first()
                .map(|p| p.name.clone())
                .unwrap_or_else(|| m::settings_address_this_member().to_owned());
            m::settings_address_remove_member_alias(name)
        };
        let this = cx.weak_entity();
        Some(
            SettingsCard::new("address-danger")
                .title(m::settings_address_remove_card())
                .theme(theme)
                .child(
                    SettingsRow::new("address-remove")
                        .title(title)
                        .description(m::settings_address_remove_desc())
                        .control(
                            Button::new("address-remove-button")
                                .variant(Variant::Danger)
                                .size(Size::Sm)
                                .icon(IconName::TrashCan)
                                .label(m::settings_address_remove())
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        this.removing = true;
                                        this.removal_error = None;
                                        cx.notify();
                                    });
                                }),
                        )
                        .theme(theme),
                )
                .into_any_element(),
        )
    }

    fn removal(
        &self,
        row: &AddressRow,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.removing {
            return None;
        }
        let confirm = cx.weak_entity();
        let close = cx.weak_entity();
        let target = row.clone();
        let body = m::settings_address_remove_confirm_body(&row.email);
        Some(
            ConfirmDialog::new(
                "address-detail-remove",
                m::settings_address_remove_title(),
                m::settings_address_remove(),
            )
            .open(true)
            .danger()
            .icon(IconName::TrashCan)
            .subtitle(row.email.clone())
            .busy(self.removal_busy)
            .error(self.removal_error.clone())
            .theme(theme)
            .child(Spans::new(&body).text("body", &theme))
            .when(
                row.kind == AddressKind::Shared && !row.people.is_empty(),
                |dialog| {
                    dialog.child(div().pt(px(8.0)).child(Text::new(
                        "people".into(),
                        m::settings_address_remove_confirm_people(row.people.len() as u64).into(),
                    )))
                },
            )
            .on_confirm(move |_, cx| {
                let target = target.clone();
                let _ = confirm.update(cx, |this, cx| this.confirm_removal(target, cx));
            })
            .on_close(move |_, cx| {
                let _ = close.update(cx, |this, cx| {
                    if !this.removal_busy {
                        this.removing = false;
                        cx.notify();
                    }
                });
            })
            .into_any_element(),
        )
    }
}

impl Render for Detail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let view = current(cx, &self.ctx.account_id);
        let row = view.as_ref().and_then(|v| v.row(&self.address_id));
        let (Some(view), Some(row)) = (view, row) else {
            let loaded = current(cx, &self.ctx.account_id).is_some();
            return div()
                .child(if loaded {
                    text(13.0, ColorToken::FgMuted, theme)
                        .child(Text::new(
                            "address-unavailable".into(),
                            m::settings_address_unavailable().into(),
                        ))
                        .into_any_element()
                } else {
                    LoadState::loading("address-loading", m::common_loading())
                        .rows(3)
                        .theme(theme)
                        .into_any_element()
                })
                .into_any_element();
        };
        self.seed(&view, &row, window, cx);
        let hero = self.hero(&view, &row, theme);
        let alerts = self.alerts(&view, &row, theme);
        let identity = self.identity(&view, &row, theme, cx);
        let people = self.people(&row, theme, cx);
        let own_domain = row.custom_domain_id.is_some();
        if row.can_delegate && self.delegations.is_none() {
            self.delegations = Some(delegations::new(
                self.ctx.clone(),
                self.address_id.clone(),
                window,
                cx,
            ));
        }
        if row.can_forward && self.forwarding.is_none() {
            self.forwarding = Some(forwarding::new(
                self.ctx.clone(),
                self.address_id.clone(),
                window,
                cx,
            ));
        }
        let signing = self.delegations.clone().filter(|_| row.can_delegate);
        let forwards = self.forwarding.clone().filter(|_| row.can_forward);
        let danger = self.danger(&row, theme, cx);
        let removal = self.removal(&row, theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP * 0.5))
            .child(hero)
            .children(alerts)
            .child(identity)
            .children(people)
            .when(!own_domain, |el| {
                el.child(
                    SettingsNote::new("address-own-domain-only", IconName::CircleInfo)
                        .theme(theme)
                        .child(Text::new(
                            "note".into(),
                            m::settings_address_own_domain_only(&row.domain).into(),
                        )),
                )
            })
            .children(signing)
            .children(forwards)
            .children(danger)
            .children(removal)
            .into_any_element()
    }
}
