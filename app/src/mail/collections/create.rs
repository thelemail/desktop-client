use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, Styled,
    Subscription, Window, div,
};
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::collections::ops;
use thelemail_core::collections::rules::{MAX_COLLECTION_DEPTH, NameProblem, name_problem};
use thelemail_core::collections::tree::without_sealed;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::ColorSwatches;
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::field::{FieldSize, Select, SelectChanged, SelectOption, TextField};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::zoom::px;

use super::dialogs::{entries, nodes};
use super::text::{error_text, name_text, swatches};
use crate::services::Services;

const TOP: &str = "";

#[derive(Debug, Clone)]
pub enum CreateEvent {
    Created { id: String, parent: Option<String> },
}

pub struct CreateForm {
    account_id: String,
    kind: CollectionKind,
    name: Entity<InputState>,
    parent: Entity<Select>,
    has_parents: bool,
    color: Option<String>,
    tried: bool,
    edited: bool,
    busy: bool,
    focused: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<CreateEvent> for CreateForm {}

impl CreateForm {
    pub fn new(
        account_id: String,
        kind: CollectionKind,
        parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let label = Self::label_for(&kind);
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(label));
        let core = cx.global::<Services>().core().clone();
        let mut options = vec![SelectOption::new(TOP, m::mail_collection_no_parent())];
        options.extend(
            without_sealed(entries(&core, &account_id, &kind))
                .into_iter()
                .filter(|e| e.depth + 1 < MAX_COLLECTION_DEPTH)
                .map(|e| SelectOption::new(e.node.id, e.path)),
        );
        let has_parents = options.len() > 1;
        let chosen = parent.unwrap_or_default();
        let parent = cx.new(|cx| {
            let mut select = Select::new("collection-create-parent", options, cx)
                .size(FieldSize::Sm)
                .label(m::mail_collection_parent());
            select.set_selected_value(&chosen, cx);
            select
        });
        let subs = vec![
            cx.subscribe_in(
                &name,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        this.edited = true;
                        cx.notify();
                    }
                    _ => {}
                },
            ),
            cx.subscribe(&parent, |_, _, _: &SelectChanged, cx| cx.notify()),
        ];
        Self {
            account_id,
            color: (kind == CollectionKind::Label).then(|| "pine".to_owned()),
            kind,
            name,
            parent,
            has_parents,
            tried: false,
            edited: false,
            busy: false,
            focused: false,
            error: None,
            _subs: subs,
        }
    }

    fn label_for(kind: &CollectionKind) -> &'static str {
        match kind {
            CollectionKind::Label => m::mail_collection_label_name(),
            _ => m::mail_collection_folder_name(),
        }
    }

    fn parent_id(&self, cx: &App) -> Option<String> {
        self.parent
            .read(cx)
            .selected_value()
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string())
    }

    fn problem(&self, cx: &App) -> Option<NameProblem> {
        let core = cx.global::<Services>().core().clone();
        name_problem(
            &nodes(&core, &self.account_id, &self.kind),
            &self.kind,
            self.parent_id(cx).as_deref(),
            self.name.read(cx).value().as_ref(),
            None,
        )
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tried = true;
        if self.problem(cx).is_some() || self.busy {
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account = self.account_id.clone();
        let kind = self.kind.clone();
        let parent = self.parent_id(cx);
        let name = self.name.read(cx).value().to_string();
        let color = self.color.clone();
        let sent_parent = parent.clone();
        let job = cx.global::<Services>().runtime().spawn(async move {
            ops::create(&core, &account, kind, sent_parent, &name, color).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = job.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(id) => cx.emit(CreateEvent::Created { id, parent }),
                    Err(err) => {
                        this.error = Some(error_text(
                            &err,
                            &this.kind,
                            match this.kind {
                                CollectionKind::Label => m::mail_collection_label_create_failed(),
                                _ => m::mail_collection_folder_create_failed(),
                            },
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for CreateForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        if !self.focused {
            self.focused = true;
            let name = self.name.clone();
            window.defer(cx, move |window, cx| {
                name.update(cx, |input, cx| input.focus(window, cx));
            });
        }
        let label = Self::label_for(&self.kind);
        let problem = self.problem(cx);
        let message = problem
            .filter(|_| self.edited || self.tried)
            .map(|p| name_text(&self.kind, p));
        let pick = cx.entity().downgrade();
        let submit = pick.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        TextField::new("collection-create-name", &self.name)
                            .size(FieldSize::Sm)
                            .label(label)
                            .invalid(message.is_some())
                            .disabled(self.busy)
                            .theme(theme),
                    )
                    .child(
                        Status::new("collection-create-status")
                            .tone(Tone::Bad)
                            .text(message.or_else(|| self.error.clone()).unwrap_or_default())
                            .theme(theme),
                    ),
            )
            .when(self.has_parents, |el| el.child(self.parent.clone()))
            .child(
                ColorSwatches::new("collection-create-color", swatches(&self.kind))
                    .value(self.color.clone())
                    .label(m::mail_collection_color())
                    .disabled(self.busy)
                    .theme(theme)
                    .on_change(move |value, _, cx| {
                        let _ = pick.update(cx, |this, cx| {
                            this.color = value.map(|v| v.to_string());
                            cx.notify();
                        });
                    }),
            )
            .child(
                div().flex().child(
                    Button::new("collection-create-submit")
                        .variant(Variant::Primary)
                        .size(Size::Sm)
                        .label(match self.kind {
                            CollectionKind::Label => m::mail_collection_create_label(),
                            _ => m::mail_collection_create_folder(),
                        })
                        .busy(self.busy)
                        .disabled(self.tried && problem.is_some())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = submit.update(cx, |this, cx| this.submit(window, cx));
                        }),
                ),
            )
    }
}
