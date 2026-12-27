use super::stroke::{Stroke, disk, interpolate, lerp, lift, line, map_numbers, ramp};

pub(super) fn inbox(t: f64) -> Vec<Stroke> {
    let open = ramp(t, 0.0, 0.49);
    let rise = ramp(t, 0.42, 0.9);
    let settle = lift(t, 0.55, 0.81, 1.0);
    let y = lerp(5.825, 8.925, open);
    let bottom = lerp(19.3, 21.15, open);
    let edge = d!(
        "M3.125 {}Q2 {} 2 {}V{}Q2 {} 6.5 {}H17.5Q22 {} 22 {}V{}Q22 {} 20.875 {}",
        y,
        y + 1.125,
        y + 3.375,
        bottom - 4.5,
        bottom,
        bottom,
        bottom,
        bottom - 4.5,
        y + 3.375,
        y + 1.125,
        y
    );
    let pocket = interpolate(
        "M3.2 6.6L9.1 11.6Q12 14.1 14.9 11.6L18.6 8.5",
        "M3.125 8.925L9.1 13.6Q12 16.4 14.9 13.6L20.875 8.925",
        open,
    );
    let top = 2.95 - 0.52 * settle;
    let paper = d!(
        "M3.125 {}Q4.25 8.05 5.4 7.15L5.4 5.95Q5.4 {} 8.4 {}H15.6Q18.6 {} 18.6 5.95L18.6 7.15Q19.75 8.05 20.875 {}",
        y,
        top,
        top,
        top,
        y
    );
    let lid = interpolate(
        "M3.125 5.825Q4.25 4.7 6.5 4.7L8.7 4.7Q10.35 4.7 12 4.7H12Q13.65 4.7 15.3 4.7L17.5 4.7Q19.75 4.7 20.875 5.825",
        "M3.125 8.925Q4.25 8.05 5.4 7.15L9.4 4.1Q10.7 3.1 12 3.1H12Q13.3 3.1 14.6 4.1L18.6 7.15Q19.75 8.05 20.875 8.925",
        open,
    );
    let crown = interpolate(&lid, &paper, rise);
    let left = lerp(8.46, 10.705, open);
    let right = lerp(8.5, 10.705, open);
    let reveal = ramp(t, 0.47, 0.68);
    let sides = d!(
        "M5.4 {}V{}M18.6 {}V{}",
        left,
        lerp(left, 7.15, reveal),
        right,
        lerp(right, 7.15, reveal)
    );
    let ink = ramp(t, 0.47, 0.82);
    let fold = interpolate(
        "L14.9 11.6Q12 14.1 9.1 11.6Z",
        "L14.9 13.6Q12 16.4 9.1 13.6Z",
        open,
    );
    vec![
        line(format!("{edge}{fold}")).width(0.0).ink(0.15 * open),
        line(edge),
        line(pocket),
        line(crown),
        line(sides).opacity(ramp(t, 0.48, 0.6)),
        line(d!(
            "M9.6 {}h4.8",
            11.15 + 1.7 * open - 5.35 * ink - 0.52 * settle
        ))
        .width(1.72)
        .opacity(ink),
    ]
}

fn scale(d: &str, by: f64) -> String {
    map_numbers(d, |i, v| {
        let center = if i % 2 == 1 { 12.4 } else { 12.0 };
        center + (v - center) * by
    })
}

pub(super) fn starred(t: f64) -> Vec<Stroke> {
    let bloom = ramp(t, 0.15, 0.78);
    let core = ramp(t, 0.12, 0.76);
    let size = 1.0 - 0.145 * lift(t, 0.0, 0.23, 0.62) + 0.046 * lift(t, 0.33, 0.68, 1.0);
    let edge = scale(
        &interpolate(
            "M12 2.7C13.1 2.7 13.9 7.3 15.4 8.3C16.9 9.3 21.6 8.9 21.8 10C22.1 11.1 18 13.2 17.45 15C17 16.65 18.9 20.6 17.85 21.1C16.65 21.7 13.8 18.65 12 18.65C10.2 18.65 7.35 21.7 6.15 21.1C5.1 20.6 7 16.65 6.55 15C6 13.2 1.9 11.1 2.2 10C2.4 8.9 7.1 9.3 8.6 8.3C10.1 7.3 10.9 2.7 12 2.7Z",
            "M12 1.6C14 1.6 14.5 6.1 16.1 7.4C17.6 8.5 22.2 7.3 22.8 9.5C23.4 11.5 19 13.8 18.5 15.1C18 16.9 20.2 20.9 18.3 22C16.5 23 13.5 19.8 12 19.8C10.5 19.8 7.5 23 5.7 22C3.8 20.9 6 16.9 5.5 15.1C5 13.8 .6 11.5 1.2 9.5C1.8 7.3 6.4 8.5 7.9 7.4C9.5 6.1 10 1.6 12 1.6Z",
            bloom,
        ),
        size,
    );
    let hole = scale(&edge, 1.0 - core);
    vec![
        line(format!("{edge}{hole}"))
            .width(1.75 * (1.0 - bloom))
            .ink(1.0),
    ]
}

pub(super) fn sent(t: f64) -> Vec<Stroke> {
    let fold = lift(t, 0.0, 0.27, 0.68);
    let flight = lift(t, 0.24, 0.63, 1.0);
    let open = ramp(t, 0.22, 0.85);
    let body = interpolate(
        "M3.3 9.4C.8 10.6 3.1 11.9 6.4 12.7L10.5 13.7L11.8 18.5C12.8 22.1 14.4 22.6 15.7 19.2C18 13.7 20.8 6.6 21.2 3.1C17.9 3.1 8.5 7.1 3.3 9.4Z",
        "M2.9 11.4C1 12.55 3 13.05 6.5 14.1L9.6 15.2L10.55 18.85C11.3 22.4 12.65 22.2 14.1 19.65C16.4 14.1 19.6 7.4 20.7 3.3C17.5 4.1 7.7 9 2.9 11.4Z",
        fold,
    );
    let body = interpolate(
        &body,
        "M4.6 7.9C2 9.1 3.5 10 6.8 11L12.1 12L13.5 17.3C14.3 20.4 15.5 21 16.7 17.8C18.8 12.6 21.7 5.5 22.65 1.42C18.85 1.7 9.3 5.7 4.6 7.9Z",
        flight,
    );
    let crease = interpolate(
        "M10.5 13.7Q12.45 11 15.5 9",
        "M9.6 15.2Q10.5 13 13 11.7",
        fold,
    );
    let crease = interpolate(&crease, "M12.1 12Q15 9 20 4.15", flight);
    let crease = interpolate(&crease, "M10.5 13.7Q14 10 18.3 6.5", ramp(t, 0.66, 1.0));
    vec![line(body).ink(0.16 * open), line(crease)]
}

pub(super) fn drafts(t: f64) -> Vec<Stroke> {
    let fold = lift(t, 0.02, 0.37, 0.9);
    let writing = ramp(t, 0.24, 0.94);
    let page = interpolate(
        "M18.8 13.1V17Q18.8 21.4 14.4 21.4H9Q4.6 21.4 4.6 17V7Q4.6 2.6 9 2.6H12C15.2 2.6 19.5 7 19.5 9.5H16.3Q12.7 9.5 12.7 6V3.1",
        "M19.2 15V17Q19.2 21.4 14.4 21.4H9Q4.6 21.4 4.6 17V7Q4.6 2.6 9 2.6H10C14.7 2.6 19.5 7.7 19.5 11.4H14.6Q10.4 11.4 10.4 7V3.1",
        fold,
    );
    let first = 14.5 - 2.9 * lift(t, 0.0, 0.18, 0.59);
    let second = 12.0 - 2.1 * lift(t, 0.06, 0.33, 0.6) + 3.6 * writing;
    vec![
        line(page).width(1.82).ink(0.12 * writing),
        line(d!("M8.8 13.7H{}M8.8 17.2H{}", first, second)).width(1.82),
    ]
}

pub(super) fn archive(t: f64) -> Vec<Stroke> {
    let rise = lift(t, 0.0, 0.38, 0.9);
    let drop = lift(t, 0.37, 0.75, 1.0);
    let end = ramp(t, 0.28, 0.84);
    let body = interpolate(
        "M4.4 9.4L5 16Q5.25 20.6 10 20.6H14Q18.75 20.6 19 16L19.6 9.4",
        "M3.9 10.7L5 16.7Q5.25 21.7 10 21.7H14Q18.75 21.7 19 16.7L20.1 10.7",
        0.63 * rise + 0.72 * drop,
    );
    let lid = interpolate(
        "M5 4H19A2.7 2.7 0 0 1 19 9.4H5A2.7 2.7 0 0 1 5 4Z",
        "M5 1.25H19A2.7 2.7 0 0 1 19 6.65H5A2.7 2.7 0 0 1 5 1.25Z",
        rise,
    );
    let handle = interpolate(
        "M9.6 13Q12 14.7 14.4 13",
        "M8.9 14.8Q12 16.4 15.1 14.8",
        end,
    );
    let edge = interpolate(
        "M6 6Q12 6 18 6",
        "M6 13.3Q12 13.3 18 13.3",
        ramp(t, 0.15, 0.75),
    );
    vec![
        line(format!("{body}Z")).width(0.0).ink(0.19 * end),
        line(body),
        line(edge).width(1.5).opacity(lift(t, 0.15, 0.44, 0.67)),
        line(lid).ink(0.09 * end),
        line(handle),
    ]
}

pub(super) fn snoozed(t: f64) -> Vec<Stroke> {
    let reach = ramp(t, 0.02, 0.8);
    let rest = ramp(t, 0.76, 1.0);
    let (sin, cos) = (105.0 * reach - 15.0 * rest).to_radians().sin_cos();
    let arm = |r: f64| (11.8 + sin * r, 12.0 - cos * r);
    let (far, near) = (arm(9.2), arm(1.5));
    let pivot = d!(
        "M{} {}L{} {}Q11.8 12 {} {}L{} {}",
        far.0,
        far.1,
        near.0,
        near.1,
        13.0 - 1.6 * reach,
        12.8 + 0.7 * reach,
        16.0 - 5.7 * reach,
        14.5 + 2.35 * reach
    );
    let edge = interpolate(
        "M6.5 4.6A9.2 9.2 0 1 0 11.8 2.8",
        "M11.5 2.8A9.2 9.2 0 1 0 12.1 2.8",
        ramp(t, 0.0, 0.56),
    );
    vec![
        line(edge).width(1.95).ink(0.13 * reach),
        line(pivot).width(1.95),
    ]
}

pub(super) fn scheduled(t: f64) -> Vec<Stroke> {
    let flip = lift(t, 0.0, 0.4, 0.92);
    let day = ramp(t, 0.19, 0.85);
    let finish = ramp(t, 0.08, 0.92);
    let pins = interpolate(
        "M7.9 2.5V7.5M16.1 2.5V7.5",
        "M7.9 1.65V6.35M16.1 1.65V6.35",
        flip,
    );
    vec![
        line(
            "M7.4 5H16.6Q21.2 5 21.2 9.6V16.3Q21.2 21 16.5 21H7.5Q2.8 21 2.8 16.3V9.6Q2.8 5 7.4 5Z",
        )
        .ink(0.115 * day),
        line(pins),
        line(d!(
            "M3 11Q{} {} {} 11",
            9.0 + 2.0 * day,
            11.0 + 4.4 * flip,
            15.0 + 5.0 * day
        )),
        disk(
            8.0 + 7.7 * day,
            15.9 + 1.12 * lift(t, 0.1, 0.4, 0.7) - 0.36 * lift(t, 0.58, 0.77, 0.94),
            1.65 + 0.35 * finish - 0.47 * flip,
        ),
    ]
}

pub(super) fn spam(t: f64) -> Vec<Stroke> {
    let guard = ramp(t, 0.04, 0.69);
    let pinch = lift(t, 0.0, 0.21, 0.56);
    let settle = lift(t, 0.34, 0.65, 1.0);
    let shield = interpolate(
        "M12 2.7Q15.7 5.2 20.5 5.7C20.8 13.7 18.9 18.1 12 21.6C5.1 18.1 3.2 13.7 3.5 5.7Q8.3 5.2 12 2.7Z",
        "M12 1.8Q15.7 4.7 21.45 5C21.7 13.9 18.9 18.4 12 22.2C5.1 18.4 2.3 13.9 2.55 5Q8.3 4.7 12 1.8Z",
        0.8 * guard + 0.2 * settle,
    );
    vec![
        line(shield).ink(0.165 * guard),
        line(d!("M12 {}V12.5", 8.45 + 2.6 * pinch - 0.6 * guard)).width(1.85 + 0.22 * guard),
        disk(12.0, 16.0 - 0.95 * pinch, 1.15 + 0.15 * guard),
    ]
}

pub(super) fn trash(t: f64) -> Vec<Stroke> {
    let tilt = lift(t, 0.02, 0.48, 1.0);
    let hold = ramp(t, 0.08, 0.8);
    let lid = interpolate(
        "M3 6.3Q12 5.55 21 6.3M8.7 5.95Q9 2.6 12 2.6Q15 2.6 15.3 5.95",
        "M2.65 8.25Q11.4 5.5 20.3 4.1M8.05 6.78Q7.6 3.45 10.55 2.76Q13.5 2.1 14.45 5.35",
        0.45 * hold + 0.55 * tilt,
    );
    let body = interpolate(
        "M5.2 6.4L6 17Q6.3 21.4 10.4 21.4H13.6Q17.7 21.4 18 17L18.45 10",
        "M5.2 8.4L5.65 17Q5.95 21.4 10.4 21.4H13.6Q18.05 21.4 18.35 17L18.85 8.4",
        hold,
    );
    let ribs = interpolate(
        "M10 10.6L10.4 16.8M14 10.6L13.6 16.8",
        "M9.8 11L10.1 17.1M14.2 11L13.9 17.1",
        hold,
    );
    vec![
        line(format!("{body}Z")).width(0.0).ink(0.14 * hold),
        line(format!("{body}{ribs}")),
        line(lid),
    ]
}

pub(super) fn folder(t: f64) -> Vec<Stroke> {
    let open = ramp(t, 0.02, 0.8);
    let pull = lift(t, 0.1, 0.59, 1.0);
    let back = interpolate(
        "M6.1 20Q2.1 20 2.1 15.9V8Q2.1 4.1 6 4.1H8.2C11.3 4.1 10.9 7.1 14.05 7.1H17.9Q21.9 7.1 21.9 11.1V15.9",
        "M6.1 20Q1.65 20 1.65 15.9V7Q1.65 3.1 5.55 3.1H8.2C11.3 3.1 10.9 6.1 14.05 6.1H16Q19.1 6.1 19.1 9.25V10",
        open,
    );
    let tab = interpolate(
        "M2.5 10.5H8.1Q11.2 10.5 12.4 8",
        "M2.1 14.4H3.5Q5.4 10 8.45 10",
        open,
    );
    let rim = interpolate(
        "M21.9 15.9Q21.9 20 17.9 20H6.1",
        "M21.8 15.8Q21.8 20 17.9 20H6.1",
        open,
    );
    let front = interpolate(
        "M2.1 16L2.1 12Q2.1 10.5 6 10.5H17.5Q21.9 10.5 21.9 13L21.9 16Q21.9 20 17.9 20H6.1Q2.1 20 2.1 16Z",
        &d!(
            "M3.3 18.55L5.15 12.3Q5.85 10 8.45 10H19.7Q{} 10 22.1 13L20.95 17.1Q20.2 20 17.8 20H6.1Q4.1 20 3.3 18.55Z",
            22.8 + 0.65 * pull
        ),
        open,
    );
    vec![
        line(back),
        line(rim).opacity(1.0 - ramp(t, 0.1, 0.32)),
        line(tab).opacity(1.0 - ramp(t, 0.05, 0.42)),
        line(front).ink(0.21 * open).opacity(ramp(t, 0.04, 0.32)),
    ]
}

pub(super) fn label(t: f64) -> Vec<Stroke> {
    let tug = lift(t, 0.0, 0.36, 0.91);
    let set = ramp(t, 0.18, 0.91);
    let tag = interpolate(
        "M3 8.3Q3 3 8.3 3H10.6Q12.9 3 14.3 4.4L20.1 10.2Q23 13.1 20.1 16L16 20.1Q13.1 23 10.2 20.1L4.4 14.3Q3 12.9 3 10.6Z",
        "M4.6 9Q4.6 4.6 9 4.6H11.4Q13.1 4.6 14.8 6.3L20 11.5Q22.7 14.2 20 16.9L16.9 20Q14.2 22.7 11.5 20L6.3 14.8Q4.6 13.1 4.6 11.4Z",
        0.77 * set + 0.23 * tug,
    );
    let x = 8.35 + 1.23 * set;
    let end = x - 7.5 * set;
    let thread = d!(
        "M{} {}Q{} {} {} {}",
        x,
        x,
        4.4 - 2.0 * tug,
        5.5 + 3.0 * tug,
        end,
        end
    );
    vec![
        line(tag).width(1.8).ink(0.14 * set),
        disk(x, x, 1.65 + 0.18 * set),
        line(thread).width(1.55).opacity(set),
    ]
}

pub(super) fn compose(t: f64) -> Vec<Stroke> {
    let down = ramp(t, 0.0, 0.25);
    let write = ramp(t, 0.23, 0.7);
    let clear = ramp(t, 0.64, 1.0);
    let nib = interpolate(
        "M3.1 20.35Q3.8 15.6 6.9 12.45L15.5 3.9C18.85 .6 23.3 5.1 20 8.4L11.35 16.95Q8.3 20.1 3.1 20.35ZM13.4 6.25Q16.6 7.1 17.85 10.2",
        "M3.1 21Q4.1 15.9 6.3 12L11.5 4C14 0 19 3.35 16.5 7.35L10.9 16.6Q8.8 20.25 3.1 21ZM10.4 5.9Q13.4 6.4 15.4 9.1",
        down * (1.0 - clear),
    );
    let pen = interpolate(
        &nib,
        "M12.5 21Q12.8 16.9 14.1 13L16 6C17.3 1.55 22.9 3.2 21.65 7.65L19.6 14.65Q18.7 18.3 12.5 21ZM15.6 7.85Q18.6 7.65 21.1 9.6",
        write * (1.0 - clear),
    );
    let lifted = interpolate(
        &pen,
        "M6.5 16.65Q7.4 12.6 10.1 9.5L16.75 2.85C19.5 .35 23.45 4.65 20.25 7.65L13.9 13.95Q10.4 16.45 6.5 16.65ZM15.2 4.6Q17.9 5.3 18.55 9.4",
        lift(t, 0.66, 0.82, 1.0),
    );
    let trace = d!(
        "M{} 21H{}",
        3.1 + 9.4 * ramp(t, 0.7, 0.98),
        3.1 + 9.4 * write
    );
    vec![
        line(lifted),
        line("M12.5 21H21").opacity(1.0 - lift(t, 0.0, 0.25, 0.87)),
        line(trace).opacity(down * (1.0 - ramp(t, 0.85, 1.0))),
    ]
}

pub(super) fn more(t: f64) -> Vec<Stroke> {
    let h = 3.7 * (1.0 - 2.0 * ramp(t, 0.0, 1.0));
    vec![line(d!("M4 {}L12 {}L20 {}", 12.0 - h, 12.0 + h, 12.0 - h)).width(1.8)]
}
