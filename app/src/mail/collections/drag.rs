use std::time::Duration;
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::zoom::px;

use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, DragMoveEvent, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement,
    Styled, Window, div,
};
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::collections::tree::{Zone, resolve_drop};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::mail_chip::collection_color;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS, ShadowToken};
use thelemail_ui::tree_row::DropMark;

use super::{CollectionsPane, Row, Sec};

const EDGE: f32 = 0.25;
const EXPAND_AFTER: Duration = Duration::from_millis(700);
const GHOST_PAD_X: f32 = 10.0;
const GHOST_PAD_Y: f32 = 6.0;
const GHOST_MAX: f32 = 240.0;

#[derive(Debug, Clone)]
pub struct CollectionDrag {
    id: String,
    kind: CollectionKind,
    sec: Sec,
    name: SharedString,
    color: Option<String>,
}

pub(super) struct Dragging {
    pub id: String,
    pub kind: CollectionKind,
    pub sec: Sec,
    pub over: Option<(String, Zone)>,
    pub hover: Option<(String, u64)>,
    hover_seq: u64,
}

pub fn mark(zone: Zone) -> DropMark {
    match zone {
        Zone::Before => DropMark::Before,
        Zone::After => DropMark::After,
        Zone::Inside => DropMark::Inside,
    }
}

fn zone_at(bounds: Bounds<Pixels>, at: Point<Pixels>) -> Zone {
    let height = f32::from(bounds.size.height).max(1.0);
    let rel = (f32::from(at.y) - f32::from(bounds.origin.y)) / height;
    if rel < EDGE {
        Zone::Before
    } else if rel > 1.0 - EDGE {
        Zone::After
    } else {
        Zone::Inside
    }
}

struct Ghost {
    name: SharedString,
    kind: CollectionKind,
    color: Option<String>,
    theme: Theme,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let lead: AnyElement = match self.kind {
            CollectionKind::Label => div()
                .size(px(9.0))
                .rounded_full()
                .flex_none()
                .bg(theme.color(collection_color(self.color.as_deref())))
                .into_any_element(),
            _ => Icon::hidden(IconName::Folder)
                .size(14.0)
                .color(
                    self.color
                        .as_deref()
                        .map_or(ColorToken::FgMuted, |c| collection_color(Some(c))),
                )
                .into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .max_w(px(GHOST_MAX))
            .px(px(GHOST_PAD_X))
            .py(px(GHOST_PAD_Y))
            .face(
                Face::new(theme.color(ColorToken::Surface))
                    .edge(theme.color(ColorToken::BorderSoft)),
            )
            .shadow(theme.shadow(ShadowToken::Md))
            .font_family(FONT_SANS.name)
            .text_size(px(13.0 * FONT_SANS.size_adjust))
            .font_weight(FontWeight(500.0))
            .text_color(theme.color(ColorToken::FgStrong))
            .child(lead)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(self.name.clone()),
            )
    }
}

impl CollectionsPane {
    pub(super) fn can_drag(&self, row: &Row) -> bool {
        !row.flat && !row.filtering
    }

    pub(super) fn drop_mark(&self, sec: Sec, id: &str) -> Option<DropMark> {
        let drag = self.drag.as_ref()?;
        if drag.sec != sec {
            return None;
        }
        drag.over
            .as_ref()
            .filter(|(over, _)| over == id)
            .map(|(_, zone)| mark(*zone))
    }

    pub(super) fn is_dragged(&self, sec: Sec, id: &str) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|d| d.sec == sec && d.id == id)
    }

    pub(super) fn draggable(
        &self,
        sec: Sec,
        rows: &[Row],
        index: usize,
        theme: Theme,
        element: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = &rows[index];
        if !self.can_drag(row) {
            return element;
        }
        let e = &row.entry;
        let payload = CollectionDrag {
            id: e.node.id.clone(),
            kind: e.node.kind.clone(),
            sec,
            name: e.node.name.clone().into(),
            color: e.node.color.clone(),
        };
        let first_child = rows
            .get(index + 1)
            .filter(|next| row.open && next.entry.node.parent_id.as_deref() == Some(&e.node.id))
            .map(|next| next.entry.node.id.clone());
        let target = e.node.id.clone();
        let expandable = row.kids && !row.open;
        let start = cx.entity().downgrade();
        let moving = start.clone();
        let dropping = start.clone();
        div()
            .id(SharedString::from(format!(
                "ctree-drag-{}-{}",
                sec.slug(),
                e.node.id
            )))
            .on_drag(payload, move |payload, _, _, cx| {
                let drag = payload.clone();
                start.update(cx, |this, cx| this.begin_drag(&drag, cx)).ok();
                cx.new(|_| Ghost {
                    name: payload.name.clone(),
                    kind: payload.kind.clone(),
                    color: payload.color.clone(),
                    theme,
                })
            })
            .on_drag_move::<CollectionDrag>(
                move |event: &DragMoveEvent<CollectionDrag>, window, cx| {
                    let at = event.event.position;
                    if !event.bounds.contains(&at) {
                        return;
                    }
                    let mut zone = zone_at(event.bounds, at);
                    let mut over = target.clone();
                    if zone == Zone::After
                        && let Some(child) = first_child.clone()
                    {
                        over = child;
                        zone = Zone::Before;
                    }
                    moving
                        .update(cx, |this, cx| {
                            this.hover_drop(sec, over, zone, expandable, window, cx)
                        })
                        .ok();
                },
            )
            .on_drop::<CollectionDrag>(move |payload, window, cx| {
                let payload = payload.clone();
                dropping
                    .update(cx, |this, cx| this.finish_drop(&payload, window, cx))
                    .ok();
            })
            .child(element)
            .into_any_element()
    }

    fn begin_drag(&mut self, payload: &CollectionDrag, cx: &mut Context<Self>) {
        self.drag = Some(Dragging {
            id: payload.id.clone(),
            kind: payload.kind.clone(),
            sec: payload.sec,
            over: None,
            hover: None,
            hover_seq: 0,
        });
        cx.notify();
    }

    fn hover_drop(
        &mut self,
        sec: Sec,
        over: String,
        zone: Zone,
        expandable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = self.model(cx);
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        if drag.sec != sec {
            return;
        }
        let valid = resolve_drop(model.full(&drag.kind), &drag.id, &over, zone).is_some();
        let next = valid.then(|| (over.clone(), zone));
        let waiting = expandable && zone == Zone::Inside && drag.id != over;
        let same_hover = drag.hover.as_ref().is_some_and(|(id, _)| *id == over);
        if !waiting {
            drag.hover = None;
        } else if !same_hover {
            drag.hover_seq += 1;
            let seq = drag.hover_seq;
            drag.hover = Some((over.clone(), seq));
            let target = over.clone();
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(EXPAND_AFTER).await;
                let _ = this.update(cx, |this, cx| {
                    let still = this
                        .drag
                        .as_ref()
                        .and_then(|d| d.hover.as_ref())
                        .is_some_and(|(id, s)| *id == target && *s == seq);
                    if still {
                        this.set_expanded(&[target], true, cx);
                    }
                });
            })
            .detach();
        }
        if drag.over != next {
            drag.over = next;
            cx.notify();
        }
    }

    fn finish_drop(
        &mut self,
        payload: &CollectionDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        cx.notify();
        let Some((over, zone)) = drag.over else {
            return;
        };
        let model = self.model(cx);
        let all = model.full(&payload.kind);
        let Some(drop) = resolve_drop(all, &payload.id, &over, zone) else {
            return;
        };
        let Some(entry) = all.iter().find(|e| e.node.id == payload.id).cloned() else {
            return;
        };
        self.apply_drop(payload.sec, &entry, drop, window, cx);
    }

    pub(super) fn cancel_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.drag.take().is_none() {
            return false;
        }
        cx.stop_active_drag(window);
        cx.notify();
        true
    }

    pub(super) fn leave_drag(&mut self, sec: Sec, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        if drag.sec == sec && (drag.over.is_some() || drag.hover.is_some()) {
            drag.over = None;
            drag.hover = None;
            cx.notify();
        }
    }

    pub(super) fn sweep_drag(&mut self, cx: &App) {
        if self.drag.is_some() && !cx.has_active_drag() {
            self.drag = None;
        }
    }
}
