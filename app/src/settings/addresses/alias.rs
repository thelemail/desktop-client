use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FontWeight, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::addresses::manage::{
    self, AddressView, AliasCreated, AliasDomain, AliasError, AliasStep, Person,
};
use thelemail_core::addresses::model::{is_valid_local_part, usable_domains};
use thelemail_core::api::addresses::SharedAlias;
use thelemail_core::api::workspaces::Member;
use thelemail_core::domains::inbound_live;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::choice::{Checkbox, Mark, OptionTiles, Tile};
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::field::{FieldLabel, Select, SelectChanged, SelectOption, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::{current, mono, text};
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, done_screen, error_line, pane, shell};
use crate::settings::task;

const SINGLE: &str = "single";
const SHARED: &str = "shared";

pub struct AliasCeremony {
    account_id: String,
    members_of: Option<String>,
    preset_domain: Option<String>,
    step: usize,
    name: Entity<InputState>,
    local: Entity<InputState>,
    domain: Entity<Select>,
    picked_domain: Option<String>,
    shared_picked: bool,
    picked: Option<Vec<String>>,
    submitting: bool,
    error: Option<String>,
    progress: Option<String>,
    created: Option<AliasCreated>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for AliasCeremony {}

fn domain_options(view: &AddressView, preset: Option<&str>) -> Vec<AliasDomain> {
    let mut out: Vec<AliasDomain> = usable_domains(&view.settings.domains)
        .into_iter()
        .filter(|d| preset.is_none_or(|id| d.id == id))
        .map(|d| AliasDomain::Custom {
            id: d.id.clone(),
            domain: d.domain.clone(),
        })
        .collect();
    if view.shared_slot_free && preset.is_none() {
        out.extend(
            view.settings
                .platform_list
                .iter()
                .map(|d| AliasDomain::Platform { domain: d.clone() }),
        );
    }
    out
}

fn member_name(member: &Member) -> String {
    if !member.full_name.trim().is_empty() {
        member.full_name.trim().to_owned()
    } else if !member.email.is_empty() {
        member.email.clone()
    } else {
        m::settings_ceremony_alias_member_fallback().to_owned()
    }
}

fn step_text(step: &AliasStep) -> String {
    match step {
        AliasStep::Verifying(email) => m::settings_ceremony_alias_progress_verifying(email),
        AliasStep::Checking => m::settings_ceremony_alias_progress_checking().to_owned(),
        AliasStep::CreatingKey => m::settings_ceremony_alias_progress_creating_key().to_owned(),
        AliasStep::Saving => m::settings_ceremony_alias_progress_saving().to_owned(),
    }
}

fn error_text(err: &AliasError, shared: bool) -> String {
    match err {
        AliasError::Verification(code) => m::settings_ceremony_alias_err_verify_key(code),
        AliasError::Locked => m::settings_ceremony_alias_err_unlock().to_owned(),
        AliasError::Paused => m::desktop_policy_keys_paused().to_owned(),
        AliasError::Key => m::settings_ceremony_alias_err_create_key().to_owned(),
        AliasError::Taken => m::settings_ceremony_alias_err_taken().to_owned(),
        AliasError::NoPeople if shared => m::settings_ceremony_alias_err_pick_one().to_owned(),
        AliasError::NoPeople => m::settings_ceremony_alias_err_pick_owner().to_owned(),
        AliasError::NoWorkspace | AliasError::Api(_) => {
            m::settings_ceremony_alias_err_save().to_owned()
        }
    }
}

struct Plan {
    view: AddressView,
    alias: Option<SharedAlias>,
    options: Vec<AliasDomain>,
    selected: Option<AliasDomain>,
    shared: bool,
    full: String,
    receiving: bool,
    local_ok: bool,
    name_ok: bool,
    picked: Vec<String>,
    adding: Vec<String>,
    removing: Vec<String>,
    changed: bool,
}

impl AliasCeremony {
    pub fn new(
        account_id: String,
        members_of: Option<String>,
        preset_domain: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(m::settings_ceremony_alias_display_name_placeholder())
        });
        let local = cx.new(|cx| InputState::new(window, cx).placeholder("support"));
        let domain = cx.new(|cx| {
            Select::new("alias-domain", Vec::new(), cx).label(m::settings_ceremony_domain_aria())
        });
        let redraw =
            |_: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            };
        let subscriptions = vec![
            cx.subscribe(&name, redraw),
            cx.subscribe(&local, redraw),
            cx.subscribe(&domain, |this, _, event: &SelectChanged, cx| {
                this.picked_domain = Some(event.value.to_string());
                cx.notify();
            }),
        ];
        let mut this = Self {
            account_id,
            shared_picked: members_of.is_some(),
            members_of,
            preset_domain,
            step: 0,
            name,
            local,
            domain,
            picked_domain: None,
            picked: None,
            submitting: false,
            error: None,
            progress: None,
            created: None,
            _subscriptions: subscriptions,
        };
        this.sync_domains(cx);
        this
    }

    fn members_mode(&self) -> bool {
        self.members_of.is_some()
    }

    fn steps(&self) -> Vec<&'static str> {
        if self.members_mode() {
            vec![
                m::settings_ceremony_alias_step_people(),
                m::settings_ceremony_alias_step_done(),
            ]
        } else {
            vec![
                m::settings_ceremony_alias_step_address(),
                m::settings_ceremony_alias_step_people(),
                m::settings_ceremony_alias_step_done(),
            ]
        }
    }

    fn people_step(&self) -> usize {
        usize::from(!self.members_mode())
    }

    fn done_step(&self) -> usize {
        self.steps().len() - 1
    }

    fn sync_domains(&mut self, cx: &mut Context<Self>) {
        let Some(view) = current(cx, &self.account_id) else {
            return;
        };
        let domains = domain_options(&view, self.preset_domain.as_deref());
        let first = domains
            .first()
            .map(|d| d.name().to_owned())
            .unwrap_or_default();
        let options = domains
            .iter()
            .map(|d| SelectOption::new(d.name().to_owned(), d.name().to_owned()))
            .collect();
        self.domain.update(cx, |select, cx| {
            select.set_options(options, cx);
            select.set_selected_value(&first, cx);
        });
    }

    fn plan(&self, cx: &mut Context<Self>) -> Option<Plan> {
        let view = current(cx, &self.account_id)?;
        let alias = self
            .members_of
            .as_deref()
            .and_then(|id| view.alias(id))
            .cloned();
        let options = domain_options(&view, self.preset_domain.as_deref());
        let selected = self
            .picked_domain
            .as_deref()
            .and_then(|p| options.iter().find(|d| d.name() == p))
            .or_else(|| options.first())
            .cloned();
        let on_platform = matches!(selected, Some(AliasDomain::Platform { .. }));
        let shared = self.shared_picked || on_platform;
        let address_domain = match (&alias, &selected) {
            (Some(alias), _) => alias
                .custom_domain_id
                .as_deref()
                .and_then(|id| view.domain(id)),
            (None, Some(AliasDomain::Custom { id, .. })) => view.domain(id),
            _ => None,
        };
        let receiving = address_domain.is_none_or(inbound_live);
        let local = self.local.read(cx).value().to_string();
        let name = self.name.read(cx).value().to_string();
        let full = match (&self.created, &alias) {
            (Some(created), _) => created.email.clone(),
            (None, Some(alias)) => alias.email.clone(),
            _ => format!(
                "{}@{}",
                if local.trim().is_empty() {
                    "name"
                } else {
                    local.trim()
                },
                selected.as_ref().map_or("example.com", |d| d.name())
            ),
        };
        let before: Vec<String> = alias
            .as_ref()
            .map(|a| a.members.iter().map(|m| m.account_id.clone()).collect())
            .unwrap_or_default();
        let picked = self.picked.clone().unwrap_or_else(|| match &alias {
            Some(_) => before.clone(),
            None if !view.settings.members.is_empty() => vec![self.account_id.clone()],
            None => Vec::new(),
        });
        let adding: Vec<String> = picked
            .iter()
            .filter(|id| !before.contains(id))
            .cloned()
            .collect();
        let removing: Vec<String> = before
            .iter()
            .filter(|id| !picked.contains(id))
            .cloned()
            .collect();
        let changed = !self.members_mode() || !adding.is_empty() || !removing.is_empty();
        Some(Plan {
            alias,
            selected,
            shared,
            full,
            receiving,
            local_ok: is_valid_local_part(&local),
            name_ok: !name.trim().is_empty(),
            options,
            picked,
            adding,
            removing,
            changed,
            view,
        })
    }

    fn toggle(
        &mut self,
        account_id: String,
        plan_picked: Vec<String>,
        single: bool,
        cx: &mut Context<Self>,
    ) {
        let mut picked = plan_picked;
        if single {
            picked = vec![account_id];
        } else if picked.contains(&account_id) {
            picked.retain(|id| *id != account_id);
        } else {
            picked.push(account_id);
        }
        self.picked = Some(picked);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.submitting {
            cx.emit(CeremonyEvent::Closed);
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.plan(cx) else {
            return;
        };
        if self.submitting {
            return;
        }
        self.submitting = true;
        self.error = None;
        self.progress = None;
        cx.notify();
        let people: Vec<Person> = plan
            .picked
            .iter()
            .filter_map(|id| {
                plan.view
                    .settings
                    .members
                    .iter()
                    .find(|m| &m.account_id == id)
            })
            .map(|m| Person {
                account_id: m.account_id.clone(),
                email: m.email.clone(),
            })
            .collect();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let name = self.name.read(cx).value().to_string();
        let local = self.local.read(cx).value().to_string();
        let shared = plan.shared;
        let alias = plan.alias.clone();
        if self.members_mode() && alias.is_none() {
            self.submitting = false;
            return;
        }
        let domain = plan.selected.clone();
        let assignee = plan.picked.first().cloned();
        let (tx, rx) = async_channel::unbounded::<AliasStep>();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    this.progress = Some(step_text(&step));
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        task::run_in(
            window,
            cx,
            async move {
                let progress = move |step: AliasStep| {
                    let _ = tx.try_send(step);
                };
                match (shared, alias, domain) {
                    (true, Some(alias), _) => {
                        manage::change_people(&core, &account_id, &alias, &people, &progress).await
                    }
                    (true, None, Some(domain)) => {
                        manage::create_shared_alias(
                            &core,
                            &account_id,
                            &name,
                            &local,
                            &domain,
                            &people,
                            &progress,
                        )
                        .await
                    }
                    (false, _, Some(AliasDomain::Custom { id, .. })) => match assignee {
                        Some(assignee) => {
                            manage::create_personal_alias(
                                &core,
                                &account_id,
                                &name,
                                &local,
                                &id,
                                &assignee,
                            )
                            .await
                        }
                        None => Err(AliasError::NoPeople),
                    },
                    _ => Err(AliasError::NoWorkspace),
                }
            },
            move |this, result, _, cx| {
                this.submitting = false;
                this.progress = None;
                match result {
                    Ok(created) => {
                        this.created = Some(created);
                        this.step = this.done_step();
                    }
                    Err(err) => {
                        tracing::warn!("alias ceremony: {err}");
                        this.error = Some(error_text(&err, shared));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn lede(text_el: AnyElement) -> AnyElement {
        div().child(text_el).into_any_element()
    }

    fn warn(content: impl IntoElement, theme: Theme) -> AnyElement {
        div()
            .flex()
            .items_start()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(10.0))
            .face(Face::new(theme.color(ColorToken::Warning100)))
            .text_color(theme.color(ColorToken::Warning700))
            .child(
                div().pt(px(2.0)).child(
                    Icon::hidden(IconName::Error)
                        .size(15.0)
                        .color(theme.color(ColorToken::Warning700)),
                ),
            )
            .child(div().flex_1().min_w_0().child(content))
            .into_any_element()
    }

    fn address_step(&self, plan: &Plan, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let usable = usable_domains(&plan.view.settings.domains);
        let lede = if plan.view.shared_slot_free && usable.is_empty() {
            m::settings_ceremony_alias_lede_shared_domain(thelemail_i18n::format_list(
                thelemail_i18n::ListType::Disjunction,
                &plan.view.settings.platform_list,
            ))
        } else {
            m::settings_ceremony_alias_lede_own_domain().to_owned()
        };
        let mut body = pane().child(Self::lede(
            div()
                .child(Text::new("alias-lede".into(), lede.into()))
                .into_any_element(),
        ));
        if plan.options.is_empty() {
            let need = m::settings_ceremony_alias_need_domain();
            return body
                .child(Self::warn(
                    Spans::new(&need).text("alias-need-domain", &theme),
                    theme,
                ))
                .into_any_element();
        }
        let local = self.local.read(cx).value().to_string();
        let on_platform = matches!(plan.selected, Some(AliasDomain::Platform { .. }));
        body = body
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        TextField::new("alias-name", &self.name)
                            .label(m::settings_ceremony_alias_display_name())
                            .theme(theme),
                    )
                    .child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                        "alias-name-hint".into(),
                        m::settings_ceremony_alias_display_name_hint().into(),
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(FieldLabel::new(m::settings_ceremony_alias_address_label()).theme(theme))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div().flex_1().min_w_0().child(
                                    TextField::new("alias-local", &self.local)
                                        .mono()
                                        .invalid(!local.is_empty() && !plan.local_ok)
                                        .label(m::settings_ceremony_alias_address_label())
                                        .theme(theme),
                                ),
                            )
                            .child(text(14.0, ColorToken::FgMuted, theme).child("@"))
                            .child(div().w(px(200.0)).child(self.domain.clone())),
                    )
                    .when(!local.is_empty() && !plan.local_ok, |el| {
                        el.child(error_line(
                            "alias-local-invalid",
                            m::settings_local_part_invalid(),
                            theme,
                        ))
                    }),
            );
        if on_platform {
            let domain = plan
                .selected
                .as_ref()
                .map(|d| d.name().to_owned())
                .unwrap_or_default();
            body = body.child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                "alias-shared-domain-hint".into(),
                m::settings_ceremony_alias_shared_domain_hint(&domain).into(),
            )));
        } else {
            let this = cx.weak_entity();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(FieldLabel::new(m::settings_ceremony_alias_who_uses()).theme(theme))
                    .child(
                        OptionTiles::new(
                            "alias-kind",
                            vec![
                                Tile::new(SINGLE, m::settings_ceremony_alias_kind_single())
                                    .description(m::settings_ceremony_alias_kind_single_desc())
                                    .icon(IconName::Profile),
                                Tile::new(SHARED, m::settings_ceremony_alias_kind_shared())
                                    .description(m::settings_ceremony_alias_kind_shared_desc())
                                    .icon(IconName::Team),
                            ],
                        )
                        .columns(2)
                        .label(m::settings_ceremony_alias_who_uses())
                        .value(Some(if plan.shared { SHARED } else { SINGLE }))
                        .theme(theme)
                        .on_change(move |value, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.shared_picked = value.as_ref() == SHARED;
                                this.picked = None;
                                cx.notify();
                            });
                        }),
                    ),
            );
        }
        let name = self.name.read(cx).value().trim().to_owned();
        body.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(10.0))
                .face(Face::new(theme.color(ColorToken::BgSunken)))
                .child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                    "alias-preview-label".into(),
                    m::settings_ceremony_alias_preview().into(),
                )))
                .when(!name.is_empty(), |el| {
                    el.child(
                        text(13.0, ColorToken::FgStrong, theme)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Text::new("alias-preview-name".into(), name.into())),
                    )
                })
                .child(mono(12.5, ColorToken::Fg, theme).child(Text::new(
                    "alias-preview-address".into(),
                    format!("<{}>", plan.full).into(),
                ))),
        )
        .into_any_element()
    }

    fn people_step_view(&self, plan: &Plan, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let lede = if plan.shared {
            m::settings_ceremony_alias_people_shared(&plan.full)
        } else {
            m::settings_ceremony_alias_people_single(&plan.full)
        };
        let members = &plan.view.settings.members;
        let this = cx.weak_entity();
        let list: AnyElement = if plan.shared {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(members.iter().map(|member| {
                    let on = plan.picked.contains(&member.account_id);
                    let this = this.clone();
                    let id = member.account_id.clone();
                    let picked = plan.picked.clone();
                    div()
                        .px(px(12.0))
                        .py(px(10.0))
                        .face(
                            Face::new(gpui_kit::transparent_black()).edge(theme.color(if on {
                                ColorToken::Pine500
                            } else {
                                ColorToken::Border
                            })),
                        )
                        .child(
                            Checkbox::new(SharedString::from(format!(
                                "alias-member-{}",
                                member.account_id
                            )))
                            .checked(on)
                            .label(member_name(member))
                            .hint(member.email.clone())
                            .disabled(self.submitting)
                            .theme(theme)
                            .on_change(move |_: Mark, _, cx| {
                                let id = id.clone();
                                let picked = picked.clone();
                                let _ =
                                    this.update(cx, |this, cx| this.toggle(id, picked, false, cx));
                            }),
                        )
                        .into_any_element()
                }))
                .into_any_element()
        } else {
            let tiles = members
                .iter()
                .map(|member| {
                    Tile::new(member.account_id.clone(), member_name(member))
                        .description(member.email.clone())
                        .icon(IconName::Profile)
                })
                .collect();
            let picked = plan.picked.clone();
            OptionTiles::new("alias-owner", tiles)
                .columns(1)
                .label(m::settings_ceremony_alias_step_people())
                .value(plan.picked.first().cloned())
                .disabled(self.submitting)
                .theme(theme)
                .on_change(move |value, _, cx| {
                    let picked = picked.clone();
                    let _ = this.update(cx, |this, cx| {
                        this.toggle(value.to_string(), picked, true, cx)
                    });
                })
                .into_any_element()
        };
        let name_of = |id: &String| {
            members
                .iter()
                .find(|m| &m.account_id == id)
                .map(member_name)
                .unwrap_or_else(|| m::settings_ceremony_alias_member_fallback().to_owned())
        };
        let rekey = (plan.shared && plan.changed && self.members_mode()).then(|| {
            let mut parts = vec![m::settings_ceremony_alias_rekey_warning().to_owned()];
            if !plan.adding.is_empty() {
                let names: Vec<String> = plan.adding.iter().map(name_of).collect();
                parts.push(m::settings_ceremony_alias_rekey_adding(names.join(", ")));
            }
            if !plan.removing.is_empty() {
                let names: Vec<String> = plan.removing.iter().map(name_of).collect();
                parts.push(m::settings_ceremony_alias_rekey_removing(names.join(", ")));
            }
            Self::warn(
                Text::new("alias-rekey".into(), parts.join(" ").into()),
                theme,
            )
        });
        pane()
            .child(Spans::new(&lede).text("alias-people-lede", &theme))
            .child(list)
            .children(rekey)
            .children(
                self.error
                    .clone()
                    .map(|e| error_line("alias-error", e, theme)),
            )
            .children(self.progress.clone().map(|p| {
                text(12.5, ColorToken::FgMuted, theme)
                    .child(Text::new("alias-progress".into(), format!("{p}…").into()))
            }))
            .into_any_element()
    }

    fn done_view(&self, plan: &Plan, theme: Theme) -> AnyElement {
        let desc = match (plan.shared, plan.receiving) {
            (true, true) => m::settings_ceremony_alias_done_desc_shared(),
            (true, false) => m::settings_ceremony_alias_done_desc_shared_pending(),
            (false, true) => m::settings_ceremony_alias_done_desc_single(),
            (false, false) => m::settings_ceremony_alias_done_desc_single_pending(),
        };
        let title = if self.members_mode() {
            m::settings_ceremony_alias_done_title_members()
        } else {
            m::settings_ceremony_alias_done_title_create()
        };
        let classic = self
            .created
            .as_ref()
            .is_some_and(|c| c.classic_until_all_post_quantum);
        done_screen(IconName::Team, title, desc, theme)
            .child(
                div()
                    .px(px(12.0))
                    .py(px(6.0))
                    .face(Face::new(theme.color(ColorToken::BgSunken)))
                    .child(mono(13.0, ColorToken::FgStrong, theme).child(Text::new(
                        "alias-done-address".into(),
                        plan.full.clone().into(),
                    ))),
            )
            .when(classic, |el| {
                el.child(
                    text(12.0, ColorToken::FgMuted, theme)
                        .max_w(px(400.0))
                        .child(Text::new(
                            "alias-done-classic".into(),
                            m::settings_ceremony_alias_done_classic().into(),
                        )),
                )
            })
            .into_any_element()
    }

    fn footer(&self, plan: &Plan, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let cancel = {
            let this = this.clone();
            Button::new("alias-cancel")
                .variant(Variant::Neutral)
                .label(m::common_cancel())
                .disabled(self.submitting)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.close(cx));
                })
                .into_any_element()
        };
        if !self.members_mode() && self.step == 0 {
            let next = this.clone();
            return vec![
                cancel,
                Button::new("alias-continue")
                    .primary()
                    .label(m::common_continue())
                    .disabled(!plan.local_ok || !plan.name_ok || plan.selected.is_none())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = next.update(cx, |this, cx| {
                            this.step = 1;
                            this.error = None;
                            cx.notify();
                        });
                    })
                    .into_any_element(),
            ];
        }
        if self.step == self.people_step() {
            let ready = (self.members_mode()
                || (plan.local_ok && plan.name_ok && plan.selected.is_some()))
                && !plan.picked.is_empty()
                && plan.changed
                && (!self.members_mode() || plan.alias.is_some());
            let go = this.clone();
            return vec![
                cancel,
                Button::new("alias-submit")
                    .primary()
                    .icon(if self.members_mode() {
                        IconName::Check
                    } else {
                        IconName::Add
                    })
                    .label(if self.submitting {
                        m::settings_ceremony_alias_saving()
                    } else if self.members_mode() {
                        m::settings_ceremony_alias_save_people()
                    } else {
                        m::settings_ceremony_alias_add_address()
                    })
                    .disabled(!ready || self.submitting)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let _ = go.update(cx, |this, cx| this.submit(window, cx));
                    })
                    .into_any_element(),
            ];
        }
        vec![
            Button::new("alias-done")
                .primary()
                .label(m::common_done())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |_, cx| cx.emit(CeremonyEvent::Completed));
                })
                .into_any_element(),
        ]
    }
}

impl Render for AliasCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let title = if self.members_mode() {
            m::settings_ceremony_alias_title_members()
        } else {
            m::settings_ceremony_alias_title_create()
        };
        let close = cx.weak_entity();
        let mut dialog = shell(
            "alias-ceremony",
            IconName::Team,
            m::settings_ceremony_alias_eyebrow(),
            title,
            Some((self.steps(), self.step)),
            theme,
        )
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        });
        let Some(plan) = self.plan(cx) else {
            return dialog.child(text(13.0, ColorToken::FgMuted, theme).child(Text::new(
                "alias-loading-domains".into(),
                m::settings_ceremony_alias_loading_domains().into(),
            )));
        };
        let body = if self.step == self.done_step() {
            self.done_view(&plan, theme)
        } else if self.step == self.people_step() {
            self.people_step_view(&plan, theme, cx)
        } else {
            self.address_step(&plan, theme, cx)
        };
        dialog = dialog.child(body);
        for item in self.footer(&plan, theme, cx) {
            dialog = dialog.footer(item);
        }
        dialog
    }
}
