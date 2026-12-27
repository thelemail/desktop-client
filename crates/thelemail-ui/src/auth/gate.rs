use std::sync::LazyLock;
use std::time::Duration;

use crate::motion::{Bezier, Curve, Spec};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Gate {
    #[default]
    Closed,
    Ajar,
    Half,
    Open,
}

impl Gate {
    pub const ALL: [Self; 4] = [Self::Closed, Self::Ajar, Self::Half, Self::Open];

    pub const fn angle(self) -> f32 {
        match self {
            Self::Closed => 0.0,
            Self::Ajar => 41.0,
            Self::Half => 68.0,
            Self::Open => 103.0,
        }
    }
}

pub type Point = (f32, f32);
pub type Shape = Vec<Point>;

const HINGE_X: f32 = 38.0;
const HORIZON: f32 = 220.0;
const DEPTH: f32 = 165.0;
const MAX_LAG: f32 = 36.0;
const CURVE_STEPS: usize = 16;
const FLOOR: f32 = 267.0;
const SPRING: f32 = 227.0;
const ARCH_LEFT: f32 = 211.0;
const ARCH_RIGHT: f32 = 287.0;
const ARCH_CROWN: f32 = 176.46;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaf {
    West,
    East,
}

impl Leaf {
    pub const ALL: [Self; 2] = [Self::West, Self::East];

    fn place(self, (x, y): Point) -> Point {
        match self {
            Self::West => (ARCH_LEFT + x, y),
            Self::East => (ARCH_RIGHT - x, y),
        }
    }

    fn ink(self) -> &'static [Shape] {
        static WEST: LazyLock<Vec<Shape>> =
            LazyLock::new(|| parse(include_str!("../../assets/riverbank/leaf-west.txt")));
        static EAST: LazyLock<Vec<Shape>> =
            LazyLock::new(|| parse(include_str!("../../assets/riverbank/leaf-east.txt")));
        match self {
            Self::West => &WEST,
            Self::East => &EAST,
        }
    }
}

fn parse(source: &str) -> Vec<Shape> {
    source
        .split('Z')
        .map(|part| {
            part.split(['M', 'L'])
                .filter_map(|pair| {
                    let (x, y) = pair.trim().split_once(' ')?;
                    Some((x.parse().ok()?, y.parse().ok()?))
                })
                .collect::<Shape>()
        })
        .filter(|shape| shape.len() > 2)
        .collect()
}

fn cubic(from: Point, a: Point, b: Point, to: Point, out: &mut Shape) {
    for step in 1..=CURVE_STEPS {
        let t = step as f32 / CURVE_STEPS as f32;
        let u = 1.0 - t;
        let mix = |p0: f32, p1: f32, p2: f32, p3: f32| {
            u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3
        };
        out.push((mix(from.0, a.0, b.0, to.0), mix(from.1, a.1, b.1, to.1)));
    }
}

fn panel() -> &'static Shape {
    static PANEL: LazyLock<Shape> = LazyLock::new(|| {
        let mut shape = vec![(0.0, 263.0), (0.0, 227.0)];
        cubic(
            (0.0, 227.0),
            (0.0, 202.0),
            (18.0, 189.0),
            (38.0, 189.0),
            &mut shape,
        );
        shape.push((38.0, 264.0));
        shape
    });
    &PANEL
}

fn arch() -> &'static Shape {
    static ARCH: LazyLock<Shape> = LazyLock::new(|| {
        let mut shape = vec![(ARCH_LEFT, FLOOR), (ARCH_LEFT, SPRING)];
        cubic(
            (ARCH_LEFT, SPRING),
            (ARCH_LEFT, ARCH_CROWN),
            (ARCH_RIGHT, ARCH_CROWN),
            (ARCH_RIGHT, SPRING),
            &mut shape,
        );
        shape.push((ARCH_RIGHT, FLOOR));
        shape
    });
    &ARCH
}

pub fn swing((x, y): Point, angle: f32) -> Point {
    if angle == 0.0 {
        return (x, y);
    }
    let (sin, cos) = angle.to_radians().sin_cos();
    let scale = DEPTH / (DEPTH + x * sin);
    (
        HINGE_X + (x * cos - HINGE_X) * scale,
        HORIZON + (y - HORIZON) * scale,
    )
}

fn side(a: Point, b: Point, p: Point) -> f32 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}

fn clip(shape: Shape, window: &[Point]) -> Shape {
    let mut shape = shape;
    for (i, &a) in window.iter().enumerate() {
        let b = window[(i + 1) % window.len()];
        let input = std::mem::take(&mut shape);
        for (j, &to) in input.iter().enumerate() {
            let from = input[(j + input.len() - 1) % input.len()];
            let (before, after) = (side(a, b, from), side(a, b, to));
            if (before >= 0.0) != (after >= 0.0) {
                let t = before / (before - after);
                shape.push((from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t));
            }
            if after >= 0.0 {
                shape.push(to);
            }
        }
    }
    shape
}

fn project(leaf: Leaf, shape: &[Point], angle: f32) -> Shape {
    let placed = shape
        .iter()
        .map(|point| leaf.place(swing(*point, angle)))
        .collect();
    clip(placed, arch())
}

pub fn door(leaf: Leaf, angle: f32) -> (Shape, Vec<Shape>) {
    let ink = leaf
        .ink()
        .iter()
        .map(|shape| project(leaf, shape, angle))
        .filter(|shape| shape.len() > 2)
        .collect();
    (project(leaf, panel(), angle), ink)
}

const SETTLE: Curve = Curve::Bezier(Bezier::new(0.29, 0.0, 0.39, 1.0));

pub fn timing(from: f32, to: f32, leaf: Leaf) -> (Duration, Spec) {
    let distance = (to - from).abs();
    let second = (to > from) == (leaf == Leaf::East);
    let lag = if second { MAX_LAG.min(distance) } else { 0.0 };
    let run = 330.0 + (distance * 4.0).min(300.0);
    (
        Duration::from_millis(lag as u64),
        Spec::new(Duration::from_millis(run as u64), SETTLE),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_door_is_untouched_and_an_open_one_foreshortens() {
        assert_eq!(swing((38.0, 189.0), 0.0), (38.0, 189.0));
        let (x, y) = swing((38.0, 189.0), 68.0);
        assert!(x < 20.0 && y > 189.0);
        assert_eq!(swing((0.0, 263.0), 68.0), (0.0, 263.0));
    }

    #[test]
    fn the_second_leaf_starts_later_and_long_swings_are_capped() {
        assert_eq!(timing(0.0, 41.0, Leaf::East).0.as_millis(), 36);
        assert_eq!(timing(0.0, 41.0, Leaf::West).0.as_millis(), 0);
        assert_eq!(timing(41.0, 0.0, Leaf::West).0.as_millis(), 36);
        assert_eq!(timing(0.0, 103.0, Leaf::West).1.duration.as_millis(), 630);
    }

    #[test]
    fn every_leaf_stays_inside_the_arch() {
        for gate in Gate::ALL {
            for leaf in Leaf::ALL {
                let (panel, ink) = door(leaf, gate.angle());
                for (x, y) in ink.iter().flatten().chain(&panel) {
                    assert!((ARCH_LEFT - 0.1..=ARCH_RIGHT + 0.1).contains(x));
                    assert!(*y <= FLOOR + 0.1);
                }
            }
        }
        assert!(door(Leaf::West, 0.0).1.len() > 10);
    }
}
