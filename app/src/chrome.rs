use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Stateful, Styled, TitlebarOptions, Window, WindowControlArea, div, point,
};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

pub const MACOS: bool = cfg!(target_os = "macos");
pub const WINDOWS: bool = cfg!(target_os = "windows");

pub const LIGHTS_X: f32 = 18.0;
pub const LIGHTS_Y: f32 = 20.0;
pub const LIGHTS_CLEAR: f32 = 72.0;
pub const STRIP_HEIGHT: f32 = 40.0;

const CAPTION_WIDTH: f32 = 46.0;
const GLYPH: f32 = 10.0;
const CLOSE_HOVER: u32 = 0xc42b1c;

pub fn titlebar() -> TitlebarOptions {
    TitlebarOptions {
        title: Some("Thelemail".into()),
        appears_transparent: true,
        traffic_light_position: Some(point(px(LIGHTS_X), px(LIGHTS_Y))),
    }
}

pub fn leading() -> f32 {
    if MACOS { LIGHTS_CLEAR } else { 0.0 }
}

struct Press(bool);

pub fn drag(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let id = id.into();
    let press = window.use_keyed_state(id.clone(), cx, |_, _| Press(false));
    let down = press.clone();
    let up = press.clone();
    let out = press.clone();
    div()
        .id(id)
        .window_control_area(WindowControlArea::Drag)
        .when(!WINDOWS, |el| {
            el.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                if event.click_count >= 2 {
                    down.update(cx, |p, _| p.0 = false);
                    if MACOS {
                        window.titlebar_double_click();
                    } else {
                        window.zoom_window();
                    }
                } else {
                    down.update(cx, |p, _| p.0 = true);
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                up.update(cx, |p, _| p.0 = false);
            })
            .on_mouse_down_out(move |_, _, cx| {
                out.update(cx, |p, _| p.0 = false);
            })
            .on_mouse_move(move |event, window, cx| {
                let held = event.pressed_button == Some(MouseButton::Left);
                let moving = press.update(cx, |p, _| std::mem::replace(&mut p.0, false) && held);
                if moving {
                    window.start_window_move();
                }
            })
        })
}

pub fn strip(window: &mut Window, cx: &mut App, theme: Theme) -> AnyElement {
    drag("chrome-strip", window, cx)
        .flex_none()
        .h(px(STRIP_HEIGHT))
        .w_full()
        .flex()
        .justify_end()
        .children(controls(window, theme))
        .into_any_element()
}

pub fn controls(window: &Window, theme: Theme) -> Option<AnyElement> {
    WINDOWS.then(|| {
        let maximized = window.is_maximized();
        div()
            .flex_none()
            .h_full()
            .flex()
            .occlude()
            .child(caption(
                "caption-min",
                WindowControlArea::Min,
                theme,
                |fg| div().w(px(GLYPH)).h(px(1.0)).bg(fg),
            ))
            .child(caption(
                "caption-max",
                WindowControlArea::Max,
                theme,
                move |fg| {
                    if maximized {
                        div()
                            .relative()
                            .size(px(GLYPH))
                            .child(
                                div()
                                    .absolute()
                                    .top(px(0.0))
                                    .right(px(0.0))
                                    .size(px(GLYPH - 2.0))
                                    .border_1()
                                    .border_color(fg),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(0.0))
                                    .left(px(0.0))
                                    .size(px(GLYPH - 2.0))
                                    .border_1()
                                    .border_color(fg)
                                    .bg(theme.color(ColorToken::Bg)),
                            )
                    } else {
                        div().size(px(GLYPH)).border_1().border_color(fg)
                    }
                },
            ))
            .child(
                div()
                    .id("caption-close")
                    .h_full()
                    .w(px(CAPTION_WIDTH))
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Close)
                    .hover(|s| s.bg(gpui_kit::rgb(CLOSE_HOVER)))
                    .child(
                        Icon::hidden(IconName::Xmark)
                            .size(GLYPH + 2.0)
                            .color(theme.color(ColorToken::FgMuted)),
                    ),
            )
            .into_any_element()
    })
}

fn caption(
    id: &'static str,
    area: WindowControlArea,
    theme: Theme,
    glyph: impl FnOnce(gpui_kit::Hsla) -> Div,
) -> Stateful<Div> {
    div()
        .id(id)
        .h_full()
        .w(px(CAPTION_WIDTH))
        .flex()
        .items_center()
        .justify_center()
        .window_control_area(area)
        .hover(|s| s.bg(theme.color(ColorToken::SurfaceMuted)))
        .child(glyph(theme.color(ColorToken::FgMuted)))
}
