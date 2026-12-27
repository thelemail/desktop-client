use std::fmt::Write;

use kurbo::{BezPath, Shape};

const STROKE: f64 = 1.85;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Stroke {
    pub d: String,
    pub width: f64,
    pub ink: f64,
    pub opacity: f64,
    pub trace: f64,
}

pub(super) fn line(d: impl Into<String>) -> Stroke {
    Stroke {
        d: d.into(),
        width: STROKE,
        ink: 0.0,
        opacity: 1.0,
        trace: 1.0,
    }
}

pub(super) fn disk(x: f64, y: f64, r: f64) -> Stroke {
    line(d!(
        "M{} {}a{} {} 0 1 1 {} 0a{} {} 0 1 1 {} 0Z",
        x - r,
        y,
        r,
        r,
        2.0 * r,
        r,
        r,
        -2.0 * r
    ))
    .width(0.0)
    .ink(1.0)
}

impl Stroke {
    pub fn width(mut self, width: f64) -> Self {
        self.width = width;
        self
    }

    pub fn ink(mut self, ink: f64) -> Self {
        self.ink = ink;
        self
    }

    pub fn opacity(mut self, opacity: f64) -> Self {
        self.opacity = opacity;
        self
    }

    pub fn trace(mut self, t: f64) -> Self {
        self.trace = t;
        self.opacity *= ramp(t, 0.0, 0.1);
        self
    }

    fn blend(&self, to: &Self, t: f64) -> Self {
        Self {
            d: interpolate(&self.d, &to.d, t),
            width: lerp(self.width, to.width, t),
            ink: lerp(self.ink, to.ink, t),
            opacity: lerp(self.opacity, to.opacity, t),
            trace: lerp(self.trace, to.trace, t),
        }
    }

    fn write(&self, out: &mut String) {
        if self.opacity <= 0.0 || (self.width <= 0.0 && self.ink <= 0.0) {
            return;
        }
        let paint = |on: bool| if on { "#000" } else { "none" };
        let _ = write!(
            out,
            r##"<path d="{}" fill="{}" fill-opacity="{}" fill-rule="evenodd" stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round" opacity="{}""##,
            self.d,
            paint(self.ink > 0.0),
            round(self.ink),
            paint(self.width > 0.0),
            round(self.width),
            round(self.opacity)
        );
        if self.trace < 1.0 {
            let length = BezPath::from_svg(&self.d).map_or(0.0, |path| path.perimeter(1e-3));
            let _ = write!(
                out,
                r#" stroke-dasharray="{} {}""#,
                round((length * self.trace).max(1e-3)),
                round(length + 1.0)
            );
        }
        out.push_str("/>");
    }
}

pub(super) fn blend(from: &[Stroke], to: &[Stroke], t: f64) -> Vec<Stroke> {
    from.iter()
        .zip(to)
        .map(|(from, to)| from.blend(to, t))
        .collect()
}

pub(super) fn svg(strokes: &[Stroke]) -> String {
    let mut out = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">"#,
    );
    for stroke in strokes {
        stroke.write(&mut out);
    }
    out.push_str("</svg>");
    out
}

pub(super) fn round(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

pub(super) fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

pub(super) fn ramp(t: f64, a: f64, b: f64) -> f64 {
    let x = ((t - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

pub(super) fn lift(t: f64, start: f64, peak: f64, end: f64) -> f64 {
    ramp(t, start, peak) - ramp(t, peak, end)
}

fn number_end(d: &[u8], start: usize) -> Option<usize> {
    let mut at = start;
    if d[at] == b'-' {
        at += 1;
    }
    let mut digits = 0;
    let mut dot = false;
    while let Some(&c) = d.get(at) {
        match c {
            b'0'..=b'9' => digits += 1,
            b'.' if !dot => dot = true,
            _ => break,
        }
        at += 1;
    }
    (digits > 0).then_some(at)
}

pub(super) fn map_numbers(d: &str, mut f: impl FnMut(usize, f64) -> f64) -> String {
    let bytes = d.as_bytes();
    let mut out = String::with_capacity(d.len() + 16);
    let mut at = 0;
    let mut index = 0;
    while at < bytes.len() {
        let value = matches!(bytes[at], b'-' | b'.' | b'0'..=b'9')
            .then(|| number_end(bytes, at))
            .flatten()
            .and_then(|end| Some((end, d[at..end].parse::<f64>().ok()?)));
        if let Some((end, value)) = value {
            if out.ends_with(|c: char| c.is_ascii_digit()) {
                out.push(' ');
            }
            let _ = write!(out, "{}", round(f(index, value)));
            index += 1;
            at = end;
        } else {
            out.push(char::from(bytes[at]));
            at += 1;
        }
    }
    out
}

pub(super) fn numbers(d: &str) -> Vec<f64> {
    let mut all = Vec::new();
    map_numbers(d, |_, v| {
        all.push(v);
        v
    });
    all
}

pub(super) fn interpolate(a: &str, b: &str, t: f64) -> String {
    if t <= 0.0 || a == b {
        return a.to_string();
    }
    if t >= 1.0 {
        return b.to_string();
    }
    let to = numbers(b);
    map_numbers(a, |i, v| lerp(v, to.get(i).copied().unwrap_or(v), t))
}

pub(super) fn shift(d: &str, x: f64, y: f64) -> String {
    map_numbers(d, |i, v| v + if i % 2 == 1 { y } else { x })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolation_moves_every_number_and_keeps_the_commands() {
        assert_eq!(interpolate("M0 0L.5-2Z", "M2 4L1.5 2Z", 0.5), "M1 2L1 0Z");
    }
}
