use gpui_kit::{
    Bounds, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Point, Styled, canvas, div,
    point, px,
};

pub const SMOOTHING: f32 = 0.6;
const ARC_STEPS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    pub extent: f32,
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    arc: f32,
    radius: f32,
}

impl Profile {
    pub fn new(radius: f32, smoothing: f32, limit: f32) -> Self {
        let radius = radius.max(0.0).min(limit.max(0.0));
        let smoothing = smoothing
            .clamp(0.0, 1.0)
            .min(if radius > 0.0 {
                limit / radius - 1.0
            } else {
                0.0
            })
            .max(0.0);
        let extent = (1.0 + smoothing) * radius;
        let measure = 90.0 * (1.0 - smoothing);
        let arc = (measure / 2.0).to_radians().sin() * radius * std::f32::consts::SQRT_2;
        let alpha = (90.0 - measure) / 2.0;
        let reach = radius * (alpha / 2.0).to_radians().tan();
        let beta = (45.0 * smoothing).to_radians();
        let c = reach * beta.cos();
        let d = c * beta.tan();
        let b = (extent - arc - c - d) / 3.0;
        Self {
            extent,
            a: 2.0 * b,
            b,
            c,
            d,
            arc,
            radius,
        }
    }

    pub fn outline(&self) -> Vec<(f32, f32)> {
        let Self {
            extent: p,
            a,
            b,
            c,
            d,
            arc,
            radius: r,
        } = *self;
        let mut out = Vec::with_capacity(ARC_STEPS + 8);
        out.push((p, 0.0));
        cubic(&mut out, (p - a, 0.0), (p - a - b, 0.0), (p - a - b - c, d));
        let from = (d - r).atan2(p - a - b - c - r);
        let to = (d + arc - r).atan2(d - r);
        for step in 1..ARC_STEPS {
            let t = from + (to - from) * step as f32 / ARC_STEPS as f32;
            out.push((r + r * t.cos(), r + r * t.sin()));
        }
        out.push((d, d + arc));
        cubic(
            &mut out,
            (0.0, d + arc + c),
            (0.0, d + arc + b + c),
            (0.0, p),
        );
        out
    }
}

const CUBIC_STEPS: usize = 10;

fn cubic(out: &mut Vec<(f32, f32)>, c1: (f32, f32), c2: (f32, f32), end: (f32, f32)) {
    let start = *out.last().unwrap_or(&(0.0, 0.0));
    for step in 1..=CUBIC_STEPS {
        let t = step as f32 / CUBIC_STEPS as f32;
        let u = 1.0 - t;
        let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        out.push((
            w[0] * start.0 + w[1] * c1.0 + w[2] * c2.0 + w[3] * end.0,
            w[0] * start.1 + w[1] * c1.1 + w[2] * c2.1 + w[3] * end.1,
        ));
    }
}

fn corner_points(bounds: Bounds<Pixels>, profile: &Profile) -> [Vec<Point<Pixels>>; 4] {
    let outline = profile.outline();
    let left = f32::from(bounds.left());
    let right = f32::from(bounds.right());
    let top = f32::from(bounds.top());
    let bottom = f32::from(bounds.bottom());
    let map = |corner: (f32, f32), sx: f32, sy: f32| {
        let mut pts = vec![point(px(corner.0), px(corner.1))];
        pts.extend(
            outline
                .iter()
                .map(|&(dx, dy)| point(px(corner.0 + sx * dx), px(corner.1 + sy * dy))),
        );
        pts
    };
    [
        map((left, top), 1.0, 1.0),
        map((right, top), -1.0, 1.0),
        map((right, bottom), -1.0, -1.0),
        map((left, bottom), 1.0, -1.0),
    ]
}

const EDGE: f32 = 1.0;

fn outline_loop(bounds: Bounds<Pixels>, profile: &Profile) -> Vec<Point<Pixels>> {
    let [top_left, top_right, bottom_right, bottom_left] = corner_points(bounds, profile);
    let mut out = Vec::new();
    out.extend(top_right.into_iter().skip(1));
    out.extend(bottom_right.into_iter().skip(1).rev());
    out.extend(bottom_left.into_iter().skip(1));
    out.extend(top_left.into_iter().skip(1).rev());
    out
}

pub fn mask(radius: f32, outside: Hsla, edge: Hsla) -> impl IntoElement {
    div().absolute().top_0().left_0().size_full().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let limit = f32::from(bounds.size.width.min(bounds.size.height)) / 2.0;
                let profile = Profile::new(radius, SMOOTHING, limit);
                if profile.extent <= 0.0 {
                    return;
                }
                let mut fill = PathBuilder::fill();
                for corner in corner_points(bounds, &profile) {
                    fill.add_polygon(&corner, true);
                }
                if let Ok(fill) = fill.build() {
                    window.paint_path(fill, outside);
                }
                let half = px(EDGE / 2.0);
                let inner = Bounds::from_corners(
                    point(bounds.left() + half, bounds.top() + half),
                    point(bounds.right() - half, bounds.bottom() - half),
                );
                let shrunk = Profile::new(radius - EDGE / 2.0, SMOOTHING, limit - EDGE / 2.0);
                let mut stroke = PathBuilder::stroke(px(EDGE));
                stroke.add_polygon(&outline_loop(inner, &shrunk), true);
                if let Ok(stroke) = stroke.build() {
                    window.paint_path(stroke, edge);
                }
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn zero_smoothing_is_a_circular_corner() {
        let profile = Profile::new(10.0, 0.0, 100.0);
        assert!(close(profile.extent, 10.0));
        for (x, y) in profile.outline() {
            let from_center = ((x - 10.0).powi(2) + (y - 10.0).powi(2)).sqrt();
            assert!(close(from_center, 10.0), "{x},{y}");
        }
    }

    #[test]
    fn smoothed_corner_runs_from_one_edge_to_the_other() {
        let profile = Profile::new(8.0, SMOOTHING, 100.0);
        let outline = profile.outline();
        assert!(close(profile.extent, 12.8));
        assert_eq!(outline.first(), Some(&(12.8, 0.0)));
        let last = outline.last().unwrap();
        assert!(close(last.0, 0.0) && close(last.1, 12.8));
        for pair in outline.windows(2) {
            assert!(pair[1].0 <= pair[0].0 + 1e-3 && pair[1].1 >= pair[0].1 - 1e-3);
        }
    }

    #[test]
    fn small_boxes_cap_the_corner() {
        let profile = Profile::new(8.0, SMOOTHING, 10.0);
        assert!(profile.extent <= 10.0 + 1e-3);
        let tiny = Profile::new(8.0, SMOOTHING, 4.0);
        assert!(close(tiny.extent, 4.0));
    }
}
