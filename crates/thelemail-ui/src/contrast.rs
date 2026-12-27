use crate::theme::over;

fn linear(channel: u32) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn luminance(rgba: u32) -> f64 {
    0.2126 * linear((rgba >> 24) & 0xFF)
        + 0.7152 * linear((rgba >> 16) & 0xFF)
        + 0.0722 * linear((rgba >> 8) & 0xFF)
}

pub fn ratio(fg: u32, bg: u32) -> f64 {
    let bg = if bg & 0xFF == 0xFF {
        bg
    } else {
        over(bg, 0xFFFFFFFF)
    };
    let fg = over(fg, bg);
    let (a, b) = (luminance(fg), luminance(bg));
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Appearance, SystemDisplay, Theme, ThemeChoice};
    use crate::tokens::ColorToken as T;

    const TEXT: f64 = 4.5;
    const NON_TEXT: f64 = 3.0;

    const TEXT_PAIRS: &[(T, T)] = &[
        (T::Fg, T::Bg),
        (T::Fg, T::Surface),
        (T::Fg, T::BgRaised),
        (T::Fg, T::BgSunken),
        (T::FgStrong, T::Surface),
        (T::FgMuted, T::Bg),
        (T::FgMuted, T::Surface),
        (T::FgMuted, T::BgRaised),
        (T::FgMuted, T::BgSunken),
        (T::Link, T::Surface),
        (T::Link, T::Bg),
        (T::PrimaryFg, T::Primary),
        (T::PrimaryFg, T::PrimaryHover),
        (T::PrimaryFg, T::PrimaryPress),
        (T::Danger700, T::Surface),
        (T::Danger700, T::Danger100),
        (T::Success700, T::Success100),
        (T::Warning700, T::Warning100),
        (T::Info700, T::Info100),
        (T::Pine700, T::Pine100),
        (T::Fg, T::Pine100),
        (T::Fg, T::Selection),
        (T::Fg, T::GhostHover),
        (T::Brass600, T::Bg),
        (T::Brass600, T::BgRaised),
        (T::Pine600, T::BgSunken),
        (T::Pine700, T::Bg),
    ];

    const NON_TEXT_PAIRS: &[(T, T)] = &[
        (T::BorderControl, T::Surface),
        (T::BorderControl, T::Bg),
        (T::BorderControl, T::BgRaised),
        (T::FocusRing, T::Surface),
        (T::FocusRing, T::Bg),
        (T::FocusRing, T::BgRaised),
        (T::FocusRing, T::BgSunken),
        (T::Primary, T::Surface),
        (T::Primary, T::Bg),
        (T::Danger700, T::Surface),
    ];

    fn themes() -> Vec<(&'static str, Theme)> {
        let theme = |appearance, contrast| Theme {
            choice: ThemeChoice::System,
            appearance,
            display: SystemDisplay {
                contrast,
                opaque: false,
            },
        };
        vec![
            ("light", theme(Appearance::Light, false)),
            ("light+contrast", theme(Appearance::Light, true)),
            ("dark", theme(Appearance::Dark, false)),
            ("dark+contrast", theme(Appearance::Dark, true)),
        ]
    }

    fn backdrop(theme: &Theme, bg: T) -> u32 {
        let raw = theme.rgba(bg);
        if raw & 0xFF == 0xFF {
            raw
        } else {
            over(raw, theme.rgba(T::Surface))
        }
    }

    #[test]
    fn every_used_pair_meets_wcag_aa() {
        let mut failures = Vec::new();
        for (name, theme) in themes() {
            for (pairs, min) in [(TEXT_PAIRS, TEXT), (NON_TEXT_PAIRS, NON_TEXT)] {
                for (fg, bg) in pairs {
                    let r = ratio(theme.rgba(*fg), backdrop(&theme, *bg));
                    if r < min {
                        failures.push(format!("{name} {fg:?} on {bg:?}: {r:.2}"));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn increase_contrast_lifts_faint_text_and_soft_borders() {
        let (_, theme) = themes().remove(1);
        let surface = theme.rgba(T::Surface);
        assert!(ratio(theme.rgba(T::FgFaint), surface) >= TEXT);
        assert!(ratio(theme.rgba(T::BorderSoft), surface) >= NON_TEXT);
        assert!(ratio(theme.rgba(T::BorderRow), surface) >= NON_TEXT);
    }

    #[test]
    fn opaque_blend_is_a_plain_alpha_composite() {
        assert_eq!(over(0x00000080, 0xFFFFFFFF), 0x7F7F7FFF);
        assert_eq!(over(0x123456FF, 0xFFFFFFFF), 0x123456FF);
        assert_eq!(over(0x12345600, 0xABCDEFFF), 0xABCDEFFF);
    }

    #[test]
    fn reduce_transparency_leaves_no_translucent_fill_but_the_scrim() {
        let theme = Theme {
            choice: ThemeChoice::System,
            appearance: Appearance::Light,
            display: SystemDisplay {
                contrast: false,
                opaque: true,
            },
        };
        for token in T::ALL {
            let alpha = theme.rgba(token) & 0xFF;
            if token != T::Scrim && alpha != 0 {
                assert_eq!(alpha, 0xFF, "{token:?}");
            }
        }
    }
}
