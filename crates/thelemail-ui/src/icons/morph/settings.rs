use std::f64::consts::TAU;

use super::mail::compose;
use super::stroke::{Stroke, disk, interpolate, lift, line, map_numbers, numbers, ramp, shift};

const SHOULDERS: &str =
    "M5.72 19.28C6.61 16.71 8.71 15.42 12 15.42C15.29 15.42 17.39 16.71 18.28 19.28";
const PERSON: &str = "M3.5 20.65C4 16.92 6.83 15.05 12 15.05C17.17 15.05 20 16.92 20.5 20.65";

pub(super) fn reading(t: f64) -> Vec<Stroke> {
    let rise = ramp(t, 0.04, 0.86);
    let ease = lift(t, 0.43, 0.72, 1.0);
    let open = ramp(t, 0.0, 0.65);
    let crest = 2.7 - 0.58 * ease;
    let upper = interpolate(
        "M2.4 10Q2.4 8.2 4.2 7L6 5.7192V5.7192Q6 5.7192 6 5.7192L9.4 3.3Q12 1.4 14.6 3.3L18 5.7192Q18 5.7192 18 5.7192V5.7192L19.8 7Q21.6 8.2 21.6 10",
        &d!(
            "M2.4 10Q2.4 8.2 4.2 7L6 5.72V4.6Q6 {} 8.1 {}L9.4 {}Q12 {} 14.6 {}L15.9 {}Q18 {} 18 4.6V5.72L19.8 7Q21.6 8.2 21.6 10",
            crest,
            crest,
            crest,
            crest,
            crest,
            crest,
            crest
        ),
        rise,
    );
    let pocket = interpolate(
        "M3.2 9L9.3 13Q12 14.9 14.7 13L18 10.8",
        "M2.54 9.18L9.3 14.13Q12 16.03 14.7 14.13L21.46 9.18",
        open,
    );
    let rim = "V16.8Q21.6 21 17.4 21H6.6Q2.4 21 2.4 16.8V10";
    let y = 8.4 - 1.6 * rise - 0.48 * ease;
    let front = d!(
        "L9.3 {}Q12 {} 14.7 {}Z",
        13.0 + 1.13 * open,
        14.9 + 1.13 * open,
        13.0 + 1.13 * open
    );
    vec![
        line(format!("M21.6 10{rim}{front}"))
            .width(0.0)
            .ink(0.17 * open),
        line(format!("{upper}{rim}")).width(1.8),
        line(pocket).width(1.8),
        line(d!(
            "M6 5.72V{}M18 5.72V{}",
            10.84 + 0.86 * open,
            10.8 + 0.9 * open
        ))
        .width(1.72)
        .opacity(ramp(t, 0.19, 0.62)),
        line(d!("M8.8 {}H15.2", y)).width(1.8),
        line(d!("M8.8 {}h{}", y + 3.46, 4.35 * rise))
            .width(1.61)
            .opacity(ramp(t, 0.43, 0.83)),
    ]
}

pub(super) fn sending(t: f64) -> Vec<Stroke> {
    let width = 1.85 + 0.71 * ramp(t, 0.7, 1.0);
    compose(t)
        .into_iter()
        .enumerate()
        .map(|(i, stroke)| if i < 2 { stroke.width(width) } else { stroke })
        .collect()
}

pub(super) fn search(t: f64) -> Vec<Stroke> {
    let sweep = lift(t, 0.0, 0.32, 0.72);
    let focus = lift(t, 0.27, 0.68, 1.0);
    let light = ramp(t, 0.27, 0.9);
    let x = 10.3 - 1.29 * sweep + 1.75 * focus + 0.35 * light;
    let y = 10.25 + 1.35 * sweep - 0.59 * focus - 0.05 * light;
    let r = 7.65 - 0.34 * sweep + 0.26 * focus + 0.15 * light;
    vec![
        disk(x, y, r).width(2.08).ink(0.135 * light),
        line(d!(
            "M{} {}Q{} {} 21.25 21.4",
            x + 0.732 * r,
            y + 0.686 * r,
            17.9 + 0.5 * focus,
            19.7 - 1.6 * focus
        ))
        .width(2.08),
        line(d!("M{} {}q.37 -3.4 3.71 -3.96", x - 3.98, y - 0.19))
            .width(1.68)
            .trace(light),
    ]
}

pub(super) fn import(t: f64) -> Vec<Stroke> {
    let incoming = lift(t, 0.03, 0.44, 0.89);
    let outgoing = lift(t, 0.3, 0.69, 1.0);
    let settle = ramp(t, 0.34, 0.92);
    let drop = 3.19 * incoming - 1.22 * lift(t, 0.0, 0.17, 0.4) + 0.48 * settle;
    let send = 2.74 * lift(t, 0.0, 0.28, 0.66) - 1.36 * outgoing - 0.49 * settle;
    let base = interpolate(
        "M2.3 12.4L2.3 16.6C2.3 19.27 3.67 20.6 6.4 20.6L17.6 20.6C20.33 20.6 21.7 19.27 21.7 16.6L21.7 12.4",
        "M2.3 11.55L2.3 16.96C2.3 19.89 3.67 21.34 6.4 21.34L17.6 21.34C20.33 21.34 21.7 19.89 21.7 16.96L21.7 11.55",
        incoming,
    );
    let down = shift(
        "M4 10.7C5 12.3 6.27 13.6 7.8 14.6C9.27 13.67 10.53 12.37 11.6 10.7",
        0.0,
        drop,
    );
    let up = shift(
        "M12.6 7.2C13.73 5.53 15 4.23 16.4 3.3C17.87 4.23 19.13 5.53 20.2 7.2",
        0.0,
        send,
    );
    vec![
        line(base).width(1.86),
        line(d!("M7.8 {}V{}", 3.3 + 0.8 * drop, 14.6 + drop)).width(1.86),
        line(down).width(1.86),
        line(d!("M16.4 {}V{}", 14.6 + 0.7 * send, 3.3 + send)).width(1.86),
        line(up).width(1.86),
        line(d!(
            "M3 16.9Q12 {} 21 16.9L20.5 19.2Q19.5 20.6 17.6 20.6H6.4Q3.8 20.6 3 16.9Z",
            19.6 + incoming
        ))
        .width(0.0)
        .ink(0.19 * settle),
    ]
}

pub(super) fn profile(t: f64) -> Vec<Stroke> {
    let inset = ramp(t, 0.0, 0.67);
    let ring = ramp(t, 0.08, 0.96);
    let nod = lift(t, 0.0, 0.24, 0.63);
    let face = interpolate(
        "M16.25 6.95C16.25 9.8 14.5 11.8 12 11.8C9.5 11.8 7.75 9.8 7.75 6.95C7.75 4.22 9.46 2.65 12 2.65C14.55 2.65 16.25 4.22 16.25 6.95Z",
        "M15.05 9.57C15.05 11.3 13.78 12.6 12 12.6C10.22 12.6 8.95 11.3 8.95 9.57C8.95 7.84 10.22 6.54 12 6.54C13.78 6.54 15.05 7.84 15.05 9.57Z",
        inset,
    );
    let x = 3.5 + 2.22 * inset;
    let y = 20.65 - 1.37 * inset;
    let width = 1.96 - 0.15 * inset;
    vec![
        line(shift(&face, 0.0, 0.69 * nod))
            .width(width)
            .ink(0.13 * inset),
        line(interpolate(PERSON, SHOULDERS, inset)).width(width),
        line(d!(
            "M{} {}C{} {} 2.45 14.97 2.45 12C2.45 6.48 6.48 2.45 12 2.45C17.52 2.45 21.55 6.48 21.55 12C21.55 17.52 17.52 21.55 12 21.55Q8.3 21.55 {} {}Z",
            x,
            y,
            x - 2.19,
            y - 1.86,
            x,
            y
        ))
        .width(1.81)
        .trace(ring),
    ]
}

pub(super) fn domains(t: f64) -> Vec<Stroke> {
    let turn = ramp(t, 0.0, 0.94);
    let lat = lift(t, 0.0, 0.45, 1.0);
    let skew = 4.5 * (turn * TAU).sin() * (1.0 - 0.42 * turn);
    let span = 1.0 - 0.49 * lat + 0.13 * turn;
    let bend = |d: &str| {
        map_numbers(d, |i, v| {
            if i % 2 == 1 {
                return v;
            }
            let off = v - 12.0;
            12.0 + off * span + skew * (off.abs() / 3.3).min(1.0)
        })
    };
    vec![
        line("M12 2.45C17.52 2.45 21.55 6.48 21.55 12C21.55 17.52 17.52 21.55 12 21.55C6.48 21.55 2.45 17.52 2.45 12C2.45 6.48 6.48 2.45 12 2.45Z")
            .width(1.72)
            .ink(0.1 * turn),
        line(bend("M12 2.5C9.48 4.82 8.15 7.96 8.15 12C8.15 16.04 9.48 19.18 12 21.5C14.15 19.45 15.58 16.7 15.85 13.2")).width(1.72),
        line(bend("M12 2.5C13.95 4.34 15.15 6.51 15.58 9")).width(1.72),
        line(d!("M2.6 12Q12 {} 21.4 12", 12.0 + 4.4 * lat)).width(1.72),
    ]
}

pub(super) fn security(t: f64) -> Vec<Stroke> {
    let press = lift(t, 0.0, 0.36, 0.78);
    let seat = 0.75 * lift(t, 0.22, 0.49, 0.87);
    let glow = ramp(t, 0.28, 0.84);
    let hasp = interpolate(
        "M6.8 10.5L6.8 7.82C6.8 4.27 8.53 2.5 12 2.5C15.47 2.5 17.2 4.27 17.2 7.82L17.2 10.5",
        "M6.8 10.5L6.8 8.6C6.8 5.9 8.53 4.5 12 4.5C15.47 4.5 17.2 5.9 17.2 8.6L17.2 10.5",
        press,
    );
    let slot = interpolate("M12 14.6L12 17.15", "M12 14.6L12 17.6", glow);
    vec![
        line(shift(
            "M7.8 10.4L16.2 10.4C18.87 10.4 20.2 11.73 20.2 14.4L20.2 17.2C20.2 19.87 18.87 21.2 16.2 21.2L7.8 21.2C5.13 21.2 3.8 19.87 3.8 17.2L3.8 14.4C3.8 11.73 5.13 10.4 7.8 10.4Z",
            0.0,
            seat,
        ))
        .width(1.95)
        .ink(0.16 * glow),
        line(shift(&hasp, 0.0, seat)).width(1.95),
        line(shift(&slot, 0.0, seat)).width(1.95),
        disk(12.0, 14.53 + seat, 1.53).opacity(glow),
    ]
}

pub(super) fn privacy(t: f64) -> Vec<Stroke> {
    let brace = ramp(t, 0.0, 0.7);
    let set = lift(t, 0.2, 0.55, 0.95);
    let shield = interpolate(
        "M12 2.2C14.37 4.03 17.25 5.15 20.65 5.54L20.65 10.1C20.65 14.8 17.77 18.67 12 21.7C6.23 18.67 3.35 14.8 3.35 10.1L3.35 5.54C6.75 5.15 9.63 4.03 12 2.2Z",
        "M12 1.77C14.55 3.78 17.4 4.87 21.17 5.19L21.17 10.1C21.17 15.14 18.18 19.03 12 22.05C5.82 19.03 2.83 15.14 2.83 10.1L2.83 5.19C6.6 4.87 9.45 3.78 12 1.77Z",
        0.8 * brace + 0.2 * set,
    );
    let tick = interpolate(
        "M8.5 11.55C9.4 12.08 10.25 12.95 11.04 14.15C12.4 11.96 14.01 10.3 15.88 9.15",
        "M7.53 11.49C8.78 12.26 9.78 13.41 10.85 15.05C12.52 12.4 14.54 10.15 16.91 8.6",
        brace,
    );
    vec![
        line(shield).width(1.91).ink(0.145 * brace),
        line(tick)
            .width(1.91 + 0.2 * brace)
            .trace(1.0 - 0.76 * lift(t, 0.0, 0.32, 0.94)),
    ]
}

pub(super) fn account(t: f64) -> Vec<Stroke> {
    let sweep = lift(t, 0.0, 0.37, 0.87);
    let reveal = ramp(t, 0.28, 0.92);
    let shine = lift(t, 0.29, 0.55, 0.94);
    let y = 9.3 + 2.35 * sweep - 0.58 * reveal;
    let mark = interpolate(
        "M6.35 15.05L9.05 15.05C10.12 15.05 10.9 14.85 11.4 14.45",
        "M6.35 14.92L10.79 14.92C11.67 14.92 12.26 14.73 12.75 14.34",
        reveal,
    );
    vec![
        line("M6.45 4.4L17.55 4.4C20.45 4.4 21.9 5.85 21.9 8.75L21.9 15.25C21.9 18.15 20.45 19.6 17.55 19.6L6.45 19.6C3.55 19.6 2.1 18.15 2.1 15.25L2.1 8.75C2.1 5.85 3.55 4.4 6.45 4.4Z").width(1.9),
        line(d!("M2.5 {}H21.5", y)).width(1.9 + 0.38 * shine),
        line(d!(
            "M2.5 {}V8.75Q2.5 4.65 6.45 4.65H17.55Q21.5 4.65 21.5 8.75V{}Z",
            y,
            y
        ))
        .width(0.0)
        .ink(0.23 * reveal),
        line(mark)
            .width(1.9)
            .trace(1.0 - 0.8 * lift(t, 0.02, 0.3, 0.76)),
        line(d!("M{} 14.92H18.16", 15.91 + 1.6 * shine))
            .width(1.95)
            .opacity(ramp(t, 0.52, 0.9)),
    ]
}

pub(super) fn appearance(t: f64) -> Vec<Stroke> {
    let tint = ramp(t, 0.24, 0.89);
    let rim = interpolate(
        "M11.5 2.55C6.15 2.55 2.28 6.76 2.28 11.95C2.28 17.46 6.57 21.6 11.9 21.6C14.2 21.6 15.25 20.03 14.03 18.17C12.8 16.24 13.5 14.45 16 14.45L17.65 14.45C20.63 14.45 21.75 12.84 21.75 10.5C21.75 5.94 16.88 2.55 11.5 2.55Z",
        "M11.5 2.55C6.15 2.55 2.28 6.76 2.28 11.95C2.28 17.46 6.57 21.6 11.9 21.6C14.2 21.6 14.12 20.25 12.53 18.37C10.7 16.31 11.66 12.95 15.3 12.95L17.65 12.95C20.63 12.95 21.75 12.24 21.75 10.5C21.75 5.94 16.88 2.55 11.5 2.55Z",
        0.8 * lift(t, 0.1, 0.52, 1.0) + 0.2 * tint,
    );
    let paints = [
        "M6.72 11.26L6.72 11.82",
        "M10.06 7.29L10.06 7.85",
        "M15.54 7.7L15.54 8.26",
    ];
    let mut strokes = vec![line(rim).width(1.98).ink(0.14 * tint)];
    let mut side = 1.0;
    let mut at = 0.0;
    for paint in paints {
        let dot = lift(t, at, 0.22 + at, 0.55 + at);
        strokes.push(
            line(shift(paint, side * 0.51 * dot, 0.16 * dot))
                .width(1.98 + 1.76 * dot + 0.46 * tint),
        );
        side -= 1.0;
        at += 0.185;
    }
    strokes
}

pub(super) fn region(t: f64) -> Vec<Stroke> {
    let left = lift(t, 0.0, 0.31, 0.74);
    let right = lift(t, 0.26, 0.68, 1.0);
    let end = ramp(t, 0.34, 0.92);
    let sweep = interpolate(
        "M11.14 5.96C10.9 10.65 8.05 14.1 2.6 16.3",
        "M12.15 5.94C11.89 10.7 8.02 15.19 2.37 17.78",
        left,
    );
    let letter = interpolate(
        "M10.6 21L15.3 9.4C15.77 8.17 16.27 8.17 16.78 9.4L21.65 21",
        "M10.11 21L15.28 7.59C15.84 6.15 16.51 6.15 17.05 7.59L22.05 21",
        0.59 * right + 0.41 * end,
    );
    vec![
        line("M2.05 5.8L13.8 5.8").width(1.85 + 0.29 * left),
        line("M7.75 2.3L7.75 5.62"),
        line(sweep)
            .width(1.85 + 0.41 * left)
            .trace(1.0 - 0.51 * lift(t, 0.0, 0.16, 0.53)),
        line(shift(
            "M5.16 9.18C5.92 11.27 7.41 12.87 9.62 14",
            -0.7 * right,
            -0.94 * right,
        )),
        line(letter).width(1.85 + 0.33 * right + 0.13 * end),
        line(shift(
            "M12.57 16.55L19.6 16.55",
            0.0,
            -1.07 * right - 0.36 * end,
        ))
        .width(1.85 + 0.17 * end)
        .trace(1.0 - lift(t, 0.15, 0.45, 0.93)),
    ]
}

fn lean(d: &str, degrees: f64) -> String {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let coords = numbers(d);
    map_numbers(d, |i, v| {
        let pair = i & !1;
        let (Some(x), Some(y)) = (coords.get(pair), coords.get(pair + 1)) else {
            return v;
        };
        let (x, y) = (x - 12.0, y - 3.4);
        if i % 2 == 1 {
            3.4 + x * sin + y * cos
        } else {
            12.0 + x * cos - y * sin
        }
    })
}

pub(super) fn notifications(t: f64) -> Vec<Stroke> {
    let swing = |k: f64| {
        lift(k, 0.0, 0.22, 0.46) - 0.61 * lift(k, 0.27, 0.54, 0.79) + 0.22 * lift(k, 0.6, 0.79, 1.0)
    };
    let ring = swing(t);
    let sway = swing(((t - 0.085) / 0.915).clamp(0.0, 1.0));
    let sound = ramp(t, 0.25, 0.83);
    let bell = interpolate(
        "M5.45 10.15C5.45 5.96 7.65 3.5 12 3.5C16.35 3.5 18.55 5.96 18.55 10.15C18.55 12.7 19.05 13.9 20.25 15.5C21.32 17.07 20.66 17.85 18.28 17.85L5.72 17.85C3.34 17.85 2.68 17.07 3.75 15.5C4.95 13.9 5.45 12.7 5.45 10.15Z",
        "M5.97 10.4C5.97 6.1 7.92 3.7 12 3.7C16.08 3.7 18.03 6.1 18.03 10.4C18.03 13.15 18.61 14.02 19.56 15.43C20.66 17.01 20.05 17.8 17.73 17.8L6.27 17.8C3.95 17.8 3.34 17.01 4.44 15.43C5.39 14.02 5.97 13.15 5.97 10.4Z",
        sound,
    );
    let clapper = "M9.8 20.72C11.27 21.96 12.73 21.96 14.2 20.72";
    vec![
        line(lean(&bell, -8.65 * ring))
            .width(1.91)
            .ink(0.14 * sound),
        line("M12 2L12 3.38").width(1.91),
        line(lean(clapper, -12.1 * sway)).width(1.91),
        line("M2.08 9.17Q2.32 4.7 5.57 2.45")
            .width(1.73)
            .trace(ramp(t, 0.34, 0.77)),
        line("M21.92 9.17Q21.68 4.7 18.43 2.45")
            .width(1.73)
            .trace(ramp(t, 0.21, 0.65)),
    ]
}

pub(super) fn person(t: f64) -> Vec<Stroke> {
    let curl = ramp(t, 0.0, 0.72);
    let curve = interpolate(
        "M8.2 4.35Q12.75 7.37 15.8 12Q12.75 16.63 8.2 19.65",
        "M12 2.45Q16.69 2.45 16.69 7.08Q16.69 11.71 12 11.71",
        curl,
    );
    let other = interpolate(
        "M8.2 19.65Q8.2 19.65 8.2 19.65Q8.2 19.65 8.2 19.65",
        "M12 11.71Q7.31 11.71 7.31 7.08Q7.31 2.45 12 2.45",
        curl,
    );
    vec![
        line(curve).width(2.35),
        line(other).width(2.35).trace(ramp(t, 0.19, 0.81)),
        line(PERSON).width(2.35).trace(ramp(t, 0.39, 0.99)),
    ]
}

pub(super) fn theme(t: f64) -> Vec<Stroke> {
    let cover = ramp(t, 0.16, 0.99);
    let light = 1.0 - ramp(t, 0.0, 0.54);
    let disc = interpolate(
        "M16.95 12C16.95 14.87 14.87 16.95 12 16.95C9.13 16.95 7.05 14.87 7.05 12C7.05 9.13 9.13 7.05 12 7.05C13.435 7.05 14.6725 7.57 15.55125 8.44875C16.43 9.3275 16.95 10.565 16.95 12",
        "M20.94 14.34C19.76 18.81 16.38 21.18 11.96 21.18C6.67 21.18 2.73 17.1 2.73 11.87C2.73 7.29 5.62 3.58 10.07 2.68C7.94 6.04 8.3 10.06 10.92 12.66C12.81 14.55 15.31 15.32 17.8 14.99",
        cover,
    );
    let rays = [
        "M12 1.65L12 3.5",
        "M19.32 4.68L18.01 5.99",
        "M22.35 12L20.5 12",
        "M19.32 19.32L18.01 18.01",
        "M12 22.35L12 20.5",
        "M4.68 19.32L5.99 18.01",
        "M1.65 12L3.5 12",
        "M4.68 4.68L5.99 5.99",
    ];
    let mut strokes = vec![line(disc).width(1.92 + 0.04 * cover)];
    strokes.extend(
        rays.into_iter()
            .map(|ray| line(ray).width(1.92).opacity(light).trace(light)),
    );
    strokes
}
