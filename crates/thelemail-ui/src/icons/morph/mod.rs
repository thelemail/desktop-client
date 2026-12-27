macro_rules! d {
    ($fmt:literal $(, $value:expr)* $(,)?) => {
        format!($fmt $(, $crate::icons::morph::stroke::round($value))*)
    };
}

mod mail;
mod settings;
mod stroke;

use std::time::{Duration, Instant};

use gpui_kit::{App, ElementId, IntoElement, RenderOnce, SharedString, Styled, Window, svg};

use self::stroke::Stroke;
use super::{SIZE_DEFAULT, Tint, checked_size};
use crate::tokens::ColorToken;

const STEPS: u8 = 60;
const RETURN: Duration = Duration::from_millis(150);
const PREFIX: &str = "morph/";

macro_rules! morphs {
    ($($variant:ident $name:literal $ms:literal $draw:path,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Morph {
            $($variant,)*
        }

        impl Morph {
            pub const ALL: &[Self] = &[$(Self::$variant,)*];

            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }

            pub const fn duration(self) -> Duration {
                Duration::from_millis(match self {
                    $(Self::$variant => $ms,)*
                })
            }

            fn draw(self, t: f64) -> Vec<Stroke> {
                match self {
                    $(Self::$variant => $draw(t),)*
                }
            }
        }
    };
}

morphs! {
    Inbox "inbox" 440 mail::inbox,
    Starred "starred" 360 mail::starred,
    Sent "sent" 420 mail::sent,
    Drafts "drafts" 450 mail::drafts,
    Archive "archive" 440 mail::archive,
    Snoozed "snoozed" 460 mail::snoozed,
    Scheduled "scheduled" 430 mail::scheduled,
    Spam "spam" 340 mail::spam,
    Trash "trash" 380 mail::trash,
    Folder "folder" 400 mail::folder,
    Label "label" 360 mail::label,
    Compose "compose" 470 mail::compose,
    More "more" 220 mail::more,
    Reading "reading" 440 settings::reading,
    Sending "sending" 470 settings::sending,
    Search "search" 420 settings::search,
    Import "import" 450 settings::import,
    Profile "profile" 410 settings::profile,
    Domains "domains" 480 settings::domains,
    Security "security" 380 settings::security,
    Privacy "privacy" 390 settings::privacy,
    Account "account" 410 settings::account,
    Appearance "appearance" 470 settings::appearance,
    Region "region" 450 settings::region,
    Notifications "notifications" 480 settings::notifications,
    Person "person" 380 settings::person,
    Theme "theme" 340 settings::theme,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frame {
    Pose(u8),
    Return { from: u8, step: u8 },
}

impl Frame {
    fn path(self, morph: Morph) -> SharedString {
        let name = morph.name();
        match self {
            Self::Pose(step) => format!("{PREFIX}{name}/{step}.svg"),
            Self::Return { from, step } => format!("{PREFIX}{name}/{from}-{step}.svg"),
        }
        .into()
    }

    fn svg(self, morph: Morph) -> String {
        let at = |step: u8| f64::from(step) / f64::from(STEPS);
        stroke::svg(&match self {
            Self::Pose(step) => morph.draw(at(step)),
            Self::Return { from, step } => stroke::blend(
                &morph.draw(at(from)),
                &morph.draw(0.0),
                stroke::ramp(at(step), 0.0, 1.0),
            ),
        })
    }
}

pub(super) fn asset(path: &str) -> Option<Vec<u8>> {
    let (name, frame) = path
        .strip_prefix(PREFIX)?
        .strip_suffix(".svg")?
        .split_once('/')?;
    let morph = *Morph::ALL.iter().find(|morph| morph.name() == name)?;
    let step = |text: &str| text.parse::<u8>().ok().filter(|step| *step <= STEPS);
    let frame = match frame.split_once('-') {
        Some((from, to)) => Frame::Return {
            from: step(from)?,
            step: step(to)?,
        },
        None => Frame::Pose(step(frame)?),
    };
    Some(frame.svg(morph).into_bytes())
}

fn progress(started: Instant, now: Instant, duration: Duration) -> u8 {
    let t = now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32();
    (t.min(1.0) * f32::from(STEPS)) as u8
}

#[derive(Debug, Clone, Copy)]
enum Run {
    Rest(bool),
    On(Instant),
    Off { from: u8, started: Instant },
}

#[derive(Debug, Clone, Copy)]
struct Play {
    active: bool,
    replay: usize,
    run: Run,
}

impl Play {
    fn new(active: bool, replay: usize) -> Self {
        Self {
            active,
            replay,
            run: Run::Rest(active),
        }
    }

    fn step(
        &mut self,
        active: bool,
        replay: usize,
        reduced: bool,
        morph: Morph,
        now: Instant,
    ) -> (Frame, bool) {
        let shown = self.frame(morph, now);
        let again = replay != self.replay;
        if active != self.active || again {
            self.run = match shown {
                _ if active || again => Run::On(now),
                Frame::Pose(from) => Run::Off { from, started: now },
                Frame::Return { .. } => Run::Rest(false),
            };
            self.active = active;
            self.replay = replay;
        }
        if reduced {
            self.run = Run::Rest(active);
        }
        let frame = self.frame(morph, now);
        match (self.run, frame) {
            (Run::On(_), Frame::Pose(STEPS)) => self.run = Run::Rest(active),
            (Run::Off { .. }, Frame::Return { step: STEPS, .. }) => self.run = Run::Rest(false),
            _ => {}
        }
        (self.frame(morph, now), !matches!(self.run, Run::Rest(_)))
    }

    fn frame(&self, morph: Morph, now: Instant) -> Frame {
        match self.run {
            Run::Rest(on) => Frame::Pose(if on { STEPS } else { 0 }),
            Run::On(started) => Frame::Pose(progress(started, now, morph.duration())),
            Run::Off { from, started } => Frame::Return {
                from,
                step: progress(started, now, RETURN),
            },
        }
    }
}

#[derive(IntoElement)]
pub struct MorphIcon {
    id: ElementId,
    morph: Morph,
    active: bool,
    replay: usize,
    size: f32,
    tint: Tint,
}

impl MorphIcon {
    pub fn new(id: impl Into<ElementId>, morph: Morph) -> Self {
        Self {
            id: id.into(),
            morph,
            active: false,
            replay: 0,
            size: SIZE_DEFAULT,
            tint: Tint::Token(ColorToken::Fg),
        }
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn replay(mut self, count: usize) -> Self {
        self.replay = count;
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, tint: impl Into<Tint>) -> Self {
        self.tint = tint.into();
        self
    }
}

impl RenderOnce for MorphIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.tint.resolve(cx);
        let reduced = cx.reduce_motion();
        let now = cx.background_executor().now();
        let play = window.use_keyed_state(self.id, cx, |_, _| Play::new(self.active, self.replay));
        let (frame, moving) = play.update(cx, |play, _| {
            play.step(self.active, self.replay, reduced, self.morph, now)
        });
        if moving {
            window.request_animation_frame();
        }
        svg()
            .path(frame.path(self.morph))
            .flex_none()
            .size(checked_size(self.size))
            .text_color(color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn every_frame_is_a_valid_drawing() {
        for &morph in Morph::ALL {
            for step in 0..=STEPS {
                for stroke in morph.draw(f64::from(step) / f64::from(STEPS)) {
                    assert!(
                        kurbo::BezPath::from_svg(&stroke.d).is_ok(),
                        "{} {step}: {}",
                        morph.name(),
                        stroke.d
                    );
                }
            }
        }
    }

    #[test]
    fn frames_are_found_by_their_path() {
        for frame in [Frame::Pose(12), Frame::Return { from: 60, step: 3 }] {
            let path = frame.path(Morph::Inbox);
            assert_eq!(
                asset(&path),
                Some(frame.svg(Morph::Inbox).into_bytes()),
                "{path}"
            );
        }
        assert_eq!(asset("morph/inbox/61.svg"), None);
        assert_eq!(asset("morph/unknown/1.svg"), None);
    }

    #[test]
    fn turning_on_plays_once_and_rests_open() {
        let t0 = Instant::now();
        let mut play = Play::new(false, 0);
        let morph = Morph::Inbox;
        assert_eq!(
            play.step(false, 0, false, morph, t0),
            (Frame::Pose(0), false)
        );
        assert_eq!(play.step(true, 0, false, morph, t0), (Frame::Pose(0), true));
        assert_eq!(
            play.step(true, 0, false, morph, at(t0, 220)),
            (Frame::Pose(30), true)
        );
        assert_eq!(
            play.step(true, 0, false, morph, at(t0, 500)),
            (Frame::Pose(STEPS), false)
        );
    }

    #[test]
    fn turning_off_returns_from_the_pose_on_screen() {
        let t0 = Instant::now();
        let mut play = Play::new(false, 0);
        let morph = Morph::Inbox;
        play.step(true, 0, false, morph, t0);
        assert_eq!(
            play.step(false, 0, false, morph, at(t0, 220)),
            (Frame::Return { from: 30, step: 0 }, true)
        );
        assert_eq!(
            play.step(false, 0, false, morph, at(t0, 400)),
            (Frame::Pose(0), false)
        );
    }

    #[test]
    fn reduced_motion_goes_straight_to_the_pose() {
        let t0 = Instant::now();
        let mut play = Play::new(false, 0);
        assert_eq!(
            play.step(true, 0, true, Morph::Trash, t0),
            (Frame::Pose(STEPS), false)
        );
    }
}
