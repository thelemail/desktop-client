use gpui_kit::{
    Bounds, Corners, HitboxBehavior, Hsla, InteractiveElement, IntoElement, ParentElement,
    PathBuilder, Pixels, Point, Styled, Window, canvas, div, point, transparent_black,
};

use crate::shape::{self, CornerRadii as _};
use crate::tokens::RADIUS_CONTROL;
use crate::zoom::px;

const EXTENT: f32 = 10.251_26;
const EXPONENT: f32 = 3.105_87;
const STEPS: usize = 14;
const DASH: f32 = 3.0;
const RING_OFFSET: f32 = 2.0;

#[derive(Debug, Clone, Copy)]
pub struct Face {
    fill: Hsla,
    edge: Option<Hsla>,
    width: f32,
    corners: Corners<bool>,
    dashed: bool,
    over: Option<(Hsla, Hsla)>,
}

impl Face {
    pub fn new(fill: Hsla) -> Self {
        Self {
            fill,
            edge: None,
            width: 0.0,
            corners: shape::ALL,
            dashed: false,
            over: None,
        }
    }

    pub fn edge(self, color: Hsla) -> Self {
        self.edge_width(color, 1.0)
    }

    pub fn edge_width(mut self, color: Hsla, width: f32) -> Self {
        self.edge = Some(color);
        self.width = width;
        self
    }

    pub fn hover(mut self, fill: Hsla, edge: Hsla) -> Self {
        self.over = Some((fill, edge));
        self
    }

    pub fn corners(mut self, corners: Corners<bool>) -> Self {
        self.corners = corners;
        self
    }

    pub fn dashed(mut self) -> Self {
        self.dashed = true;
        self
    }
}

pub fn corner(extent: f32) -> Vec<(f32, f32)> {
    (0..=STEPS)
        .map(|step| {
            let angle = std::f32::consts::FRAC_PI_2 * step as f32 / STEPS as f32;
            let along = |part: f32| 1.0 - part.max(0.0).powf(2.0 / EXPONENT);
            (extent * along(angle.sin()), extent * along(angle.cos()))
        })
        .collect()
}

fn outline(bounds: Bounds<Pixels>, extent: f32, corners: Corners<bool>) -> Vec<Point<Pixels>> {
    let (left, top) = (f32::from(bounds.left()), f32::from(bounds.top()));
    let (right, bottom) = (f32::from(bounds.right()), f32::from(bounds.bottom()));
    let limit = ((right - left).min(bottom - top) / 2.0).max(0.0);
    let curve = corner(extent.clamp(0.0, limit));
    let mut points = Vec::with_capacity(4 * curve.len());
    let at = |x: f32, y: f32| point(gpui_kit::px(x), gpui_kit::px(y));
    let mut turn = |on: bool, reverse: bool, x: f32, y: f32, sx: f32, sy: f32| {
        if !on {
            points.push(at(x, y));
        } else if reverse {
            points.extend(
                curve
                    .iter()
                    .rev()
                    .map(|&(dx, dy)| at(x + sx * dx, y + sy * dy)),
            );
        } else {
            points.extend(curve.iter().map(|&(dx, dy)| at(x + sx * dx, y + sy * dy)));
        }
    };
    turn(corners.top_left, true, left, top, 1.0, 1.0);
    turn(corners.top_right, false, right, top, -1.0, 1.0);
    turn(corners.bottom_right, true, right, bottom, -1.0, -1.0);
    turn(corners.bottom_left, false, left, bottom, 1.0, -1.0);
    points
}

pub fn paint_ring(bounds: Bounds<Pixels>, grow: f32, width: f32, color: Hsla, window: &mut Window) {
    let zoom = crate::zoom::factor();
    let bounds = snap(bounds, window.scale_factor());
    let extent = (EXTENT + grow) * zoom;
    let width = gpui_kit::px(width * zoom);
    let inner = Bounds::from_corners(
        point(bounds.left() + width, bounds.top() + width),
        point(bounds.right() - width, bounds.bottom() - width),
    );
    let mut path = PathBuilder::fill();
    path.add_polygon(&outline(bounds, extent, shape::ALL), true);
    path.add_polygon(&outline(inner, extent - f32::from(width), shape::ALL), true);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn snap(bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let round = |v: Pixels| gpui_kit::px((f32::from(v) * scale).round() / scale);
    Bounds::from_corners(
        point(round(bounds.left()), round(bounds.top())),
        point(round(bounds.right()), round(bounds.bottom())),
    )
}

fn paint(face: Face) -> impl IntoElement {
    let inset = px(-face.width);
    div()
        .absolute()
        .top(inset)
        .left(inset)
        .right(inset)
        .bottom(inset)
        .child(
            canvas(
                move |bounds, window, _| {
                    face.over
                        .map(|over| (over, window.insert_hitbox(bounds, HitboxBehavior::Normal)))
                },
                move |bounds, over, window, _| {
                    let (fill, edge) = match over {
                        Some(((fill, edge), hitbox)) if hitbox.is_hovered(window) => {
                            (fill, Some(edge))
                        }
                        _ => (face.fill, face.edge),
                    };
                    let zoom = crate::zoom::factor();
                    let bounds = snap(bounds, window.scale_factor());
                    let extent = EXTENT * zoom;
                    let width = face.width * zoom;
                    let inner = Bounds::from_corners(
                        point(
                            bounds.left() + gpui_kit::px(width),
                            bounds.top() + gpui_kit::px(width),
                        ),
                        point(
                            bounds.right() - gpui_kit::px(width),
                            bounds.bottom() - gpui_kit::px(width),
                        ),
                    );
                    let whole = outline(bounds, extent, face.corners);
                    let hole = outline(inner, extent - width, face.corners);
                    let edge = edge.filter(|edge| edge.a > 0.0 && width > 0.0);
                    if fill.a > 0.0 {
                        let mut path = PathBuilder::fill();
                        path.add_polygon(if edge.is_some() { &hole } else { &whole }, true);
                        if let Ok(path) = path.build() {
                            window.paint_path(path, fill);
                        }
                    }
                    if let Some(edge) = edge {
                        if face.dashed {
                            let half = gpui_kit::px(width / 2.0);
                            let middle = Bounds::from_corners(
                                point(bounds.left() + half, bounds.top() + half),
                                point(bounds.right() - half, bounds.bottom() - half),
                            );
                            let dash = gpui_kit::px(DASH * width.max(zoom));
                            let mut path =
                                PathBuilder::stroke(gpui_kit::px(width)).dash_array(&[dash, dash]);
                            path.add_polygon(
                                &outline(middle, extent - width / 2.0, face.corners),
                                true,
                            );
                            if let Ok(path) = path.build() {
                                window.paint_path(path, edge);
                            }
                            return;
                        }
                        let mut path = PathBuilder::fill();
                        path.add_polygon(&whole, true);
                        path.add_polygon(&hole, true);
                        if let Ok(path) = path.build() {
                            window.paint_path(path, edge);
                        }
                    }
                },
            )
            .size_full(),
        )
}

pub fn ring(border: f32, width: f32, color: Hsla) -> impl IntoElement {
    ring_at(border, RING_OFFSET, width, color)
}

pub fn ring_at(border: f32, offset: f32, width: f32, color: Hsla) -> impl IntoElement {
    let grow = offset + width;
    outlined(border + grow, grow, width, color)
}

pub fn inner_ring(width: f32, color: Hsla) -> impl IntoElement {
    outlined(0.0, 0.0, width, color)
}

fn outlined(reach: f32, grow: f32, width: f32, color: Hsla) -> impl IntoElement {
    let reach = px(-reach);
    div()
        .absolute()
        .top(reach)
        .left(reach)
        .right(reach)
        .bottom(reach)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| paint_ring(bounds, grow, width, color, window),
            )
            .size_full(),
        )
}

pub trait FaceExt: Styled + ParentElement + Sized {
    fn face(self, face: Face) -> Self {
        let shaped = self.corners(shape::pick(px(RADIUS_CONTROL), face.corners));
        let shaped = if face.width > 0.0 {
            shaped
                .border(px(face.width))
                .border_color(transparent_black())
        } else {
            shaped
        };
        shaped.child(paint(face))
    }
}

impl<E: Styled + ParentElement> FaceExt for E {}

pub trait FaceHoverExt: FaceExt + InteractiveElement {
    fn face_hover(self, face: Face, fill: Hsla, edge: Hsla) -> Self {
        self.hover(|style| style).face(face.hover(fill, edge))
    }

    fn quiet(self, fill: Hsla) -> Self {
        self.face_hover(Face::new(transparent_black()), fill, transparent_black())
    }
}

impl<E: FaceExt + InteractiveElement> FaceHoverExt for E {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_corner_matches_the_brand_measurements() {
        let curve = corner(EXTENT);
        assert_eq!(curve.first(), Some(&(EXTENT, 0.0)));
        let last = curve.last().unwrap();
        assert!(last.0.abs() < 1e-3 && (last.1 - EXTENT).abs() < 1e-3);
        let middle = curve[STEPS / 2];
        assert!((middle.0 - 2.05).abs() < 0.01 && (middle.1 - 2.05).abs() < 0.01);
    }

    #[test]
    fn small_shapes_cap_the_corner() {
        let bounds = Bounds::from_corners(
            point(gpui_kit::px(0.0), gpui_kit::px(0.0)),
            point(gpui_kit::px(12.0), gpui_kit::px(12.0)),
        );
        for at in outline(bounds, EXTENT, shape::ALL) {
            assert!((0.0..=12.0).contains(&f32::from(at.x)));
            assert!((0.0..=12.0).contains(&f32::from(at.y)));
        }
    }

    #[test]
    fn a_joined_side_stays_square() {
        let bounds = Bounds::from_corners(
            point(gpui_kit::px(0.0), gpui_kit::px(0.0)),
            point(gpui_kit::px(40.0), gpui_kit::px(40.0)),
        );
        let corners = Corners {
            top_right: false,
            bottom_right: false,
            ..shape::ALL
        };
        let points = outline(bounds, EXTENT, corners);
        assert_eq!(points.len(), 2 * (STEPS + 1) + 2);
        assert!(points.contains(&point(gpui_kit::px(40.0), gpui_kit::px(0.0))));
    }
}
