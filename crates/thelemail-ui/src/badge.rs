mod look;

use crate::face::{Face, FaceExt as _};
use crate::zoom::px;
use std::rc::Rc;
use std::sync::Arc;

use crate::a11y::{KeyRingExt as _, keyed_focus};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, CursorStyle, ElementId, FontFeatures, FontWeight, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div,
};

pub use look::{BadgeStatus, BadgeTone, look, mark};

use crate::icons::{IconName, glyph};
use crate::spinner::Spinner;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{FONT_SANS, LABEL_H, RADIUS_CONTROL, STATUS_H};

const GAP: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BadgeSize {
    Sm,
    #[default]
    Md,
    Status,
}

struct Metrics {
    height: f32,
    pad: f32,
    font: f32,
    weight: f32,
    line: f32,
    icon: f32,
}

const fn metrics(size: BadgeSize, count: bool) -> Metrics {
    let label = Metrics {
        height: LABEL_H,
        pad: 9.0,
        font: 12.0,
        weight: 550.0,
        line: 16.0,
        icon: 12.0,
    };
    match (size, count) {
        (BadgeSize::Status, _) => Metrics {
            height: STATUS_H,
            pad: 8.0,
            font: 12.5,
            weight: 560.0,
            line: 18.0,
            icon: 15.0,
        },
        (_, true) => Metrics { pad: 6.0, ..label },
        (BadgeSize::Sm, false) => Metrics { pad: 7.0, ..label },
        (BadgeSize::Md, false) => label,
    }
}

fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

type Activate = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Badge {
    id: ElementId,
    label: SharedString,
    tone: BadgeTone,
    size: BadgeSize,
    icon: Option<IconName>,
    pending: bool,
    count: bool,
    theme: Option<Theme>,
    on_click: Option<Activate>,
}

impl Badge {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            tone: BadgeTone::default(),
            size: BadgeSize::default(),
            icon: None,
            pending: false,
            count: false,
            theme: None,
            on_click: None,
        }
    }

    pub fn count(id: impl Into<ElementId>, count: usize) -> Self {
        Self {
            count: true,
            ..Self::new(id, count.to_string())
        }
    }

    pub fn pending(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            tone: BadgeTone::Info,
            size: BadgeSize::Status,
            pending: true,
            ..Self::new(id, label)
        }
    }

    pub fn tone(mut self, tone: BadgeTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn status(mut self, status: BadgeStatus) -> Self {
        self.tone = status.tone();
        self.icon = Some(status.icon());
        self.size = BadgeSize::Status;
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn size(mut self, size: BadgeSize) -> Self {
        self.size = size;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Badge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let focus = keyed_focus(
            ElementId::NamedChild(self.id.clone().into(), "focus".into()),
            window,
            cx,
        );
        let (bg, fg) = look(self.tone);
        let fg = fg.resolve(&theme);
        let m = metrics(self.size, self.count);
        let mark = mark(self.tone).resolve(&theme);
        let spinner = self.pending.then(|| {
            Spinner::new(
                ElementId::NamedChild(self.id.clone().into(), "spinner".into()),
                m.icon,
                mark,
            )
        });
        let clickable = self.on_click.clone();
        div()
            .id(self.id)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(GAP))
            .min_h(px(m.height))
            .px(px(m.pad))
            .when(self.count, |el| el.min_w(px(m.height)))
            .face(Face::new(bg.resolve(&theme)))
            .text_color(fg)
            .font_family(FONT_SANS.name)
            .font_weight(FontWeight(m.weight))
            .text_size(px(m.font * FONT_SANS.size_adjust))
            .line_height(px(m.line))
            .whitespace_nowrap()
            .when(self.count, |el| el.font_features(tabular()))
            .children(spinner)
            .children(self.icon.map(|icon| glyph(icon, px(m.icon), mark)))
            .child(self.label.clone())
            .when(clickable.is_none(), |el| {
                el.role(Role::Label).aria_value(self.label.clone())
            })
            .when_some(clickable, |el, handler| {
                el.role(Role::Link)
                    .aria_label(self.label.clone())
                    .track_focus(&focus.tab_index(0))
                    .key_ring(RADIUS_CONTROL, &theme)
                    .cursor(CursorStyle::PointingHand)
                    .on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}
