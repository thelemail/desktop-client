mod change;
mod look;

use crate::face::{Face, FaceExt as _};
use crate::zoom::px;
use std::rc::Rc;

use crate::a11y::{KeyRingExt as _, keyed_focus};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, CursorStyle, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    transparent_black,
};

pub use change::{Content, Mark, Shown, change};
pub use look::{BadgeStatus, BadgeTone, look, mark};

use crate::icons::IconName;
use crate::text::{bundled_weight, tabular};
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

impl Content {
    fn toned(tone: BadgeTone, theme: &Theme) -> Self {
        let (bg, fg) = look(tone);
        Self {
            label: SharedString::default(),
            mark: None,
            state: tone as usize,
            words: true,
            bg: bg.resolve(theme),
            edge: transparent_black(),
            fg: fg.resolve(theme),
            icon: mark(tone).resolve(theme),
            width: 0.0,
        }
    }

    pub fn pending(label: impl Into<SharedString>, theme: &Theme) -> Self {
        Self {
            label: label.into(),
            mark: Some(Mark::Spinner),
            ..Self::toned(BadgeTone::Info, theme)
        }
    }

    pub fn status(status: BadgeStatus, label: impl Into<SharedString>, theme: &Theme) -> Self {
        Self {
            label: label.into(),
            mark: Some(Mark::Icon(status.icon())),
            ..Self::toned(status.tone(), theme)
        }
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
        let m = metrics(self.size, self.count);
        let shown = change(
            &self.id,
            Content {
                label: self.label.clone(),
                mark: if self.pending {
                    Some(Mark::Spinner)
                } else {
                    self.icon.map(Mark::Icon)
                },
                words: self.size == BadgeSize::Status,
                ..Content::toned(self.tone, &theme)
            },
            window,
            cx,
        );
        let clickable = self.on_click.clone();
        div()
            .id(self.id)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .opacity(shown.opacity())
            .gap(px(GAP))
            .min_h(px(m.height))
            .px(px(m.pad))
            .face(Face::new(shown.bg()))
            .when(self.count, |el| el.min_w(px(m.height)))
            .font_family(FONT_SANS.name)
            .font_weight(bundled_weight(m.weight))
            .text_size(px(m.font * FONT_SANS.size_adjust))
            .line_height(px(m.line))
            .whitespace_nowrap()
            .when(self.count, |el| el.font_features(tabular()))
            .children(shown.mark(m.icon))
            .child(shown.words())
            .when(clickable.is_none(), |el| {
                el.role(Role::Label).aria_value(self.label.clone())
            })
            .when_some(clickable, |el, handler| {
                el.role(Role::Link)
                    .aria_label(self.label.clone())
                    .key_ring(&focus.tab_index(0), RADIUS_CONTROL, &theme)
                    .cursor(CursorStyle::PointingHand)
                    .on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}
