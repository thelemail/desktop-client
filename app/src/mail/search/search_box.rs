use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{Enter, Escape, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, ElementId, Entity, EventEmitter, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Text, Window, accesskit, div,
};
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::mailbox::MailRow;
use thelemail_core::search::{self, Preview, Progress, ProgressState};
use thelemail_i18n::dates::format_row_time;
use thelemail_i18n::m;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::choice::{Chip, ChipSize};
use thelemail_ui::field::SearchField;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::motion::{MENU, Moving as _};
use thelemail_ui::overlay::{Align, Layer, Place, Placement, anchored_passive, bounds_of};
use thelemail_ui::progress::ProgressBar;
use thelemail_ui::state::Latest;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{
    ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL, RADIUS_CONTROL_COMPACT, ShadowToken,
};

use super::logic::{self, Choice, Pools};
use crate::services::Services;

const DEBOUNCE: Duration = Duration::from_millis(180);
const MENU_OFFSET: f32 = 6.0;
const MENU_MAX_HEIGHT: f32 = 460.0;
const ROW_ICON: f32 = 14.0;
const PROGRESS_BUSY: Duration = Duration::from_secs(1);
const PROGRESS_IDLE: Duration = Duration::from_secs(5);
const PROGRESS_LINE: f32 = 2.0;

pub enum SearchEvent {
    Commit(String),
    Open(Box<MailRow>),
    Escape,
}

pub struct SearchBox {
    account_id: String,
    input: Entity<InputState>,
    field: Rc<Cell<Bounds<Pixels>>>,
    enabled: bool,
    focused: bool,
    dismissed: bool,
    highlight: Option<usize>,
    draft: String,
    preview: Preview,
    previewing: bool,
    committed: String,
    latest: Latest,
    pending: Option<Task<()>>,
    label: SharedString,
    progress: Option<Progress>,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for SearchBox {}

pub fn new(
    account_id: String,
    input: Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SearchBox> {
    cx.new(|cx| {
        let subscriptions = vec![cx.subscribe_in(&input, window, SearchBox::on_input)];
        SearchBox {
            account_id,
            input,
            field: Rc::default(),
            enabled: true,
            focused: false,
            dismissed: false,
            highlight: None,
            draft: String::new(),
            preview: Preview::default(),
            previewing: false,
            committed: String::new(),
            latest: Latest::new(),
            pending: None,
            label: m::mail_search_placeholder().into(),
            progress: None,
            _poll: poll(cx),
            _subscriptions: subscriptions,
        }
    })
}

fn poll(cx: &mut Context<SearchBox>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            let Ok(account) = this.read_with(cx, |this, _| this.account_id.clone()) else {
                return;
            };
            let (core, runtime) = cx.update(|cx| {
                let services = cx.global::<Services>();
                (services.core().clone(), services.runtime().clone())
            });
            let (tx, rx) = async_channel::bounded(1);
            runtime.spawn_blocking(move || {
                let _ = tx.send_blocking(search::progress(&core, &account).ok().flatten());
            });
            let progress = rx.recv().await.ok().flatten();
            let busy = progress.is_some();
            if this
                .update(cx, |this, cx| {
                    if this.progress != progress {
                        this.progress = progress;
                        cx.notify();
                    }
                })
                .is_err()
            {
                return;
            }
            let wait = if busy { PROGRESS_BUSY } else { PROGRESS_IDLE };
            cx.background_executor().timer(wait).await;
        }
    })
}

fn progress_text(p: &Progress) -> String {
    let done = p.done.to_string();
    let total = p.total.to_string();
    match p.state {
        ProgressState::Previews => m::mail_search_progress_previews(&done, &total),
        ProgressState::Reading => m::mail_search_progress_reading(&done, &total),
        ProgressState::Attention => m::mail_search_progress_attention(&done, &total),
        ProgressState::Model => m::mail_search_progress_model(
            (p.done / 1_000_000).to_string(),
            p.total.div_ceil(1_000_000).to_string(),
        ),
        ProgressState::Preparing => m::mail_search_progress_preparing().to_owned(),
        ProgressState::Meaning => m::mail_search_progress_meaning(&done, &total),
    }
}

impl SearchBox {
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            self.reset_preview();
            cx.notify();
        }
    }

    pub fn set_label(&mut self, label: SharedString) {
        self.label = label;
    }

    pub fn show(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |state, cx| state.set_value(text.to_owned(), window, cx));
        self.draft = text.to_owned();
        self.committed = text.trim().to_owned();
        self.dismissed = true;
        self.highlight = None;
        self.reset_preview();
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |state, cx| state.focus(window, cx));
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.committed.clear();
        self.set_text("", window, cx);
        self.dismissed = false;
    }

    fn on_input(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let text = self.input.read(cx).value().to_string();
                self.changed(text, cx);
            }
            InputEvent::Focus => {
                self.focused = true;
                self.dismissed = false;
                cx.notify();
            }
            InputEvent::Blur => {
                self.focused = false;
                self.highlight = None;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {}
        }
    }

    fn reset_preview(&mut self) {
        self.latest.invalidate();
        self.pending = None;
        self.preview = Preview::default();
        self.previewing = false;
    }

    fn changed(&mut self, text: String, cx: &mut Context<Self>) {
        self.draft = text;
        self.dismissed = false;
        self.highlight = None;
        self.reset_preview();
        if !self.enabled || self.draft.trim().is_empty() {
            cx.notify();
            return;
        }
        self.previewing = true;
        let token = self.latest.begin();
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let runtime = services.runtime().clone();
        let account = self.account_id.clone();
        let text = self.draft.clone();
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let (tx, rx) = async_channel::bounded(1);
            runtime.spawn_blocking(move || {
                let _ = tx.send_blocking(search::preview(&core, &account, &text));
            });
            let Ok(result) = rx.recv().await else {
                return;
            };
            this.update(cx, |this, cx| {
                if !this.latest.is_current(token) {
                    return;
                }
                this.previewing = false;
                match result {
                    Ok(preview) => this.preview = preview,
                    Err(err) => {
                        tracing::warn!("search: preview failed: {err}");
                        this.preview = Preview::default();
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |state, cx| state.set_value(text.to_owned(), window, cx));
        self.changed(text.to_owned(), cx);
    }

    fn pools(&self, cx: &App) -> (Vec<String>, Vec<String>) {
        let core = cx.global::<Services>().core();
        let paths = |kind| {
            core.collections()
                .entries(&self.account_id, kind)
                .unwrap_or_default()
                .into_iter()
                .filter(|e| !e.node.sealed)
                .map(|e| e.path)
                .collect::<Vec<_>>()
        };
        (paths(CollectionKind::Folder), paths(CollectionKind::Label))
    }

    fn choices(&self, cx: &App) -> Vec<Choice> {
        if !self.enabled {
            return Vec::new();
        }
        let (folders, labels) = self.pools(cx);
        logic::choices(
            &self.draft,
            &Pools {
                history: &[],
                folders: &folders,
                labels: &labels,
                completions: &self.preview.completions,
                preview: &self.preview,
            },
        )
    }

    fn open(&self, cx: &App) -> bool {
        self.enabled
            && self.focused
            && !self.dismissed
            && (self.progress.is_some() || !self.choices(cx).is_empty())
    }

    fn on_step(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.choices(cx).len();
        if count == 0 || !self.focused {
            return;
        }
        cx.stop_propagation();
        self.dismissed = false;
        self.highlight = Some(match (self.highlight, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(i), true) => (i + 1) % count,
            (Some(i), false) => (i + count - 1) % count,
        });
        cx.notify();
    }

    fn on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        let choices = self.choices(cx);
        if self.open(cx)
            && let Some(choice) = self.highlight.and_then(|i| choices.get(i)).cloned()
        {
            self.choose(choice, window, cx);
            return;
        }
        if !self.draft.trim().is_empty() || !self.committed.is_empty() {
            self.commit(self.draft.clone(), cx);
        }
    }

    fn on_escape(&mut self, cx: &mut Context<Self>) {
        if self.open(cx) {
            cx.stop_propagation();
            self.dismissed = true;
            self.highlight = None;
            cx.notify();
            return;
        }
        cx.emit(SearchEvent::Escape);
    }

    fn commit(&mut self, text: String, cx: &mut Context<Self>) {
        self.dismissed = true;
        self.highlight = None;
        self.reset_preview();
        self.committed = text.trim().to_owned();
        cx.emit(SearchEvent::Commit(self.committed.clone()));
        cx.notify();
    }

    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choice::Match(i) => {
                if let Some((row, _)) = self.preview.rows.get(i) {
                    self.dismissed = true;
                    self.highlight = None;
                    cx.emit(SearchEvent::Open(Box::new(row.clone())));
                }
            }
            Choice::Operator(op) => {
                let next = logic::apply_operator(&self.draft, op);
                self.set_text(&next, window, cx);
            }
            Choice::History(text) => {
                self.set_text(&text, window, cx);
                self.commit(text, cx);
            }
            Choice::Word(word) => {
                let next = logic::replace_last(&self.draft, &format!("{word} "));
                self.set_text(&next, window, cx);
            }
            Choice::Person { address, .. } => {
                let next = logic::replace_last(&self.draft, &format!("from:{address} "));
                self.set_text(&next, window, cx);
            }
            Choice::Collection { label, path } => {
                let next = logic::collection_token(&self.draft, label, &path);
                self.set_text(&next, window, cx);
            }
            Choice::All => self.commit(self.draft.clone(), cx),
        }
        self.focus(window, cx);
    }

    fn menu(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = ElementId::Name("mail-search-suggest".into());
        let look = MENU.sample(id.clone(), true, window, cx);
        let choices = self.choices(cx);
        let typed = self.draft.trim().to_owned();
        let looking = !typed.is_empty() && self.previewing && self.preview.rows.is_empty();
        let nothing = !typed.is_empty()
            && !self.previewing
            && self.preview.rows.is_empty()
            && logic::operator_suggestions(&self.draft).is_empty();
        let field = self.field.get();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, choice) in choices.into_iter().enumerate() {
            if choice == Choice::All {
                let note = if looking {
                    Some(m::mail_search_looking())
                } else if nothing {
                    Some(m::mail_search_no_preview())
                } else {
                    None
                };
                if let Some(note) = note {
                    rows.push(
                        div()
                            .id("mail-search-note")
                            .role(Role::Status)
                            .px(px(10.0))
                            .py(px(6.0))
                            .text_size(px(12.5 * FONT_SANS.size_adjust))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(Text::new("text".into(), note.into()))
                            .a11y_state(false, false)
                            .live(accesskit::Live::Polite)
                            .into_any_element(),
                    );
                }
            }
            rows.push(self.row(i, choice, &typed, theme, cx));
        }
        if let Some(p) = self.progress {
            let text = progress_text(&p);
            let separated = !rows.is_empty();
            rows.push(
                div()
                    .id("mail-search-progress")
                    .role(Role::Status)
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .px(px(8.0))
                    .pt(px(9.0))
                    .pb(px(5.0))
                    .when(separated, |el| {
                        el.mt(px(4.0))
                            .border_t_1()
                            .border_color(theme.color(ColorToken::BorderSoft))
                    })
                    .text_size(px(12.0 * FONT_SANS.size_adjust))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(Text::new("text".into(), text.clone().into()))
                    .child(
                        ProgressBar::new("mail-search-progress-bar", p.fraction)
                            .label(text)
                            .theme(theme),
                    )
                    .a11y_state(false, false)
                    .live(accesskit::Live::Polite)
                    .into_any_element(),
            );
        }
        let panel = div()
            .id("mail-search-suggest-panel")
            .role(Role::ListBox)
            .aria_label(self.label.clone())
            .w(field.size.width)
            .max_h(px(MENU_MAX_HEIGHT))
            .flex()
            .flex_col()
            .face(
                Face::new(theme.color(ColorToken::Surface))
                    .edge(theme.color(ColorToken::BorderSoft)),
            )
            .shadow(theme.shadow(ShadowToken::Lg))
            .look(&look)
            .child(
                div()
                    .id("mail-search-suggest-rows")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(5.0))
                    .children(rows),
            );
        anchored_passive(
            &id,
            Layer::Popover,
            0,
            Place::Side {
                trigger: field,
                placement: Placement::Bottom,
                align: Align::Start,
                offset: px(MENU_OFFSET),
            },
            panel,
            window,
            cx,
        )
    }

    fn row(
        &self,
        i: usize,
        choice: Choice,
        typed: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.highlight == Some(i);
        let hover = cx.entity().downgrade();
        let pick = cx.entity().downgrade();
        let picked = choice.clone();
        let text = |s: String, strong: bool| {
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .font_family(FONT_SANS.name)
                .text_size(px(13.5 * FONT_SANS.size_adjust))
                .when(strong, |el| el.font_weight(FontWeight::SEMIBOLD))
                .text_color(theme.color(if strong {
                    ColorToken::FgStrong
                } else {
                    ColorToken::Fg
                }))
                .child(s)
        };
        let side = |s: String| {
            div()
                .flex_none()
                .ml_auto()
                .text_size(px(12.0 * FONT_SANS.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
                .whitespace_nowrap()
                .child(s)
        };
        let icon = |name| Icon::hidden(name).size(ROW_ICON).color(ColorToken::FgMuted);
        let label: String;
        let body: AnyElement = match choice {
            Choice::History(h) => {
                label = h.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .w_full()
                    .child(icon(IconName::History))
                    .child(text(h, false))
                    .child(side(m::mail_search_group_history().into()))
                    .into_any_element()
            }
            Choice::Collection { label: tag, path } => {
                label = path.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .w_full()
                    .child(icon(if tag {
                        IconName::Label
                    } else {
                        IconName::Folder
                    }))
                    .child(text(path, false))
                    .child(side(
                        if tag {
                            m::mail_search_group_label()
                        } else {
                            m::mail_search_group_folder()
                        }
                        .into(),
                    ))
                    .into_any_element()
            }
            Choice::Person { name, address } => {
                label = if name.is_empty() {
                    address.clone()
                } else {
                    format!("{name}, {address}")
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .w_full()
                    .child(icon(IconName::Profile))
                    .child(text(
                        if name.is_empty() {
                            address.clone()
                        } else {
                            name.clone()
                        },
                        false,
                    ))
                    .when(!name.is_empty(), |el| {
                        el.child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .font_family(FONT_MONO.name)
                                .text_size(px(12.0 * FONT_MONO.size_adjust))
                                .text_color(theme.color(ColorToken::FgMuted))
                                .child(address),
                        )
                    })
                    .into_any_element()
            }
            Choice::Word(w) => {
                label = w.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .w_full()
                    .child(icon(IconName::Search))
                    .child(text(w, false))
                    .into_any_element()
            }
            Choice::Match(ix) => {
                let (row, _) = &self.preview.rows[ix];
                let now = jiff::Timestamp::now().as_millisecond();
                let style = cx
                    .global::<Services>()
                    .core()
                    .account()
                    .date_style(&self.account_id);
                let when = format_row_time(row.epoch, now, &style);
                label = format!("{}, {}, {when}", row.from, row.subject);
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .w_full()
                    .child(
                        div()
                            .flex_none()
                            .w(px(140.0))
                            .child(text(row.from.clone(), true)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(text(row.subject.clone(), false)),
                    )
                    .child(side(when))
                    .into_any_element()
            }
            Choice::Operator(op) => {
                label = op.to_string();
                Chip::new(("mail-search-op", i), op)
                    .size(ChipSize::Sm)
                    .theme(theme)
                    .into_any_element()
            }
            Choice::All => {
                label = m::mail_search_show_all(typed);
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .w_full()
                    .child(icon(IconName::Search))
                    .child(text(m::mail_search_show_all(typed), false))
                    .child(div().ml_auto().child(icon(IconName::Enter)))
                    .into_any_element()
            }
        };
        div()
            .id(("mail-search-option", i))
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(active)
            .when(active, |el| el.aria_active_descendant())
            .flex()
            .items_center()
            .w_full()
            .px(px(9.0))
            .py(px(7.0))
            .rounded(px(RADIUS_CONTROL_COMPACT))
            .cursor_pointer()
            .when(active, |el| el.bg(theme.color(ColorToken::Pine100)))
            .on_hover(move |over, _, cx| {
                if *over {
                    hover
                        .update(cx, |this, cx| {
                            this.highlight = Some(i);
                            cx.notify();
                        })
                        .ok();
                }
            })
            .on_mouse_down(gpui_kit::MouseButton::Left, move |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                let choice = picked.clone();
                pick.update(cx, |this, cx| this.choose(choice, window, cx))
                    .ok();
            })
            .child(body)
            .into_any_element()
    }
}

impl Render for SearchBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let menu = self.open(cx).then(|| self.menu(theme, window, cx));
        let clearable = !self.draft.is_empty() || !self.committed.is_empty();
        let this = cx.entity().downgrade();
        let field = SearchField::new("mail-search", &self.input)
            .shortcut("/")
            .label(self.label.clone())
            .theme(theme)
            .when(clearable, |field| {
                field.clear(m::mail_search_clear(), move |window, cx| {
                    this.update(cx, |this, cx| {
                        this.clear(window, cx);
                        this.focus(window, cx);
                        cx.emit(SearchEvent::Commit(String::new()));
                    })
                    .ok();
                })
            });
        let open = menu.is_some();
        div()
            .id("mail-search-box")
            .role(Role::ComboBox)
            .aria_label(self.label.clone())
            .aria_expanded(open)
            .relative()
            .w_full()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.on_step(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.on_step(true, cx)))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| this.on_enter(window, cx)))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| this.on_escape(cx)))
            .child(field)
            .children(self.progress.map(|p| {
                let color = match p.state {
                    ProgressState::Attention => ColorToken::Brass500,
                    _ => ColorToken::Primary,
                };
                div()
                    .id("mail-search-progress-track")
                    .absolute()
                    .inset_0()
                    .rounded(px(RADIUS_CONTROL))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .bottom_0()
                            .h(px(PROGRESS_LINE))
                            .w(gpui_kit::relative(p.fraction))
                            .bg(theme.color(color)),
                    )
            }))
            .child(bounds_of(self.field.clone()))
            .children(menu)
    }
}
