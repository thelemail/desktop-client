use crate::zoom::px;
use std::time::Duration;

use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Task, Window, accesskit, div,
};

use crate::a11y::A11yStateExt as _;

pub const ANNOUNCE_DELAY: Duration = Duration::from_millis(100);
pub const ANNOUNCE_CLEAR: Duration = Duration::from_millis(7000);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Politeness {
    Polite,
    Assertive,
}

#[derive(Default)]
struct Channel {
    text: Option<SharedString>,
    generation: u64,
    task: Option<Task<()>>,
}

impl Channel {
    fn begin(&mut self) -> u64 {
        self.text = None;
        self.generation += 1;
        self.generation
    }

    fn show(&mut self, generation: u64, text: SharedString) -> bool {
        if generation != self.generation {
            return false;
        }
        self.text = Some(text);
        true
    }

    fn clear(&mut self, generation: u64) -> bool {
        if generation != self.generation || self.text.is_none() {
            return false;
        }
        self.text = None;
        true
    }
}

#[derive(Default)]
pub struct Announcer {
    polite: Channel,
    assertive: Channel,
}

impl RootPlugin for Announcer {}

impl Announcer {
    fn entity(window: &Window, cx: &App) -> Option<Entity<Self>> {
        window.root::<Root>().flatten()?;
        Root::read(window, cx).plugin::<Self>()
    }

    fn channel(&mut self, politeness: Politeness) -> &mut Channel {
        match politeness {
            Politeness::Polite => &mut self.polite,
            Politeness::Assertive => &mut self.assertive,
        }
    }

    fn say(
        &mut self,
        politeness: Politeness,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.channel(politeness).begin();
        cx.notify();
        let task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(ANNOUNCE_DELAY).await;
            let shown = this
                .update(cx, |this, cx| {
                    let shown = this.channel(politeness).show(generation, text);
                    if shown {
                        cx.notify();
                    }
                    shown
                })
                .unwrap_or(false);
            if !shown {
                return;
            }
            cx.background_executor().timer(ANNOUNCE_CLEAR).await;
            let _ = this.update(cx, |this, cx| {
                if this.channel(politeness).clear(generation) {
                    cx.notify();
                }
            });
        });
        self.channel(politeness).task = Some(task);
    }
}

pub fn announce(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    announce_with(window, cx, Politeness::Polite, text);
}

pub fn announce_assertive(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    announce_with(window, cx, Politeness::Assertive, text);
}

pub fn announce_with(
    window: &mut Window,
    cx: &mut App,
    politeness: Politeness,
    text: impl Into<SharedString>,
) {
    let text = text.into();
    if text.trim().is_empty() {
        return;
    }
    if let Some(announcer) = Announcer::entity(window, cx) {
        announcer.update(cx, |this, cx| this.say(politeness, text, window, cx));
    }
}

fn region(
    id: &'static str,
    role: Role,
    live: accesskit::Live,
    text: Option<SharedString>,
) -> impl IntoElement {
    div()
        .id(id)
        .absolute()
        .top_0()
        .left_0()
        .size(px(1.0))
        .overflow_hidden()
        .opacity(0.0)
        .role(role)
        .when_some(text, |el, text| {
            el.aria_label(text.clone()).aria_value(text)
        })
        .a11y_state(false, false)
        .live(live)
}

impl Render for Announcer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size(px(1.0))
            .child(region(
                "announce-polite",
                Role::Status,
                accesskit::Live::Polite,
                self.polite.text.clone(),
            ))
            .child(region(
                "announce-assertive",
                Role::Alert,
                accesskit::Live::Assertive,
                self.assertive.text.clone(),
            ))
    }
}

pub(crate) fn register(cx: &mut App) {
    Root::register_plugin::<Announcer>(cx, |_, _| Announcer::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_message_replaces_a_pending_one() {
        let mut channel = Channel::default();
        let first = channel.begin();
        let second = channel.begin();
        assert!(!channel.show(first, "Archived".into()));
        assert!(channel.show(second, "Moved to Spam".into()));
        assert_eq!(channel.text.as_deref(), Some("Moved to Spam"));
    }

    #[test]
    fn repeating_the_same_text_clears_it_first() {
        let mut channel = Channel::default();
        let first = channel.begin();
        channel.show(first, "Saved".into());
        let second = channel.begin();
        assert_eq!(channel.text, None);
        assert!(channel.show(second, "Saved".into()));
        assert_eq!(channel.text.as_deref(), Some("Saved"));
    }

    #[test]
    fn only_the_latest_message_is_cleared() {
        let mut channel = Channel::default();
        let first = channel.begin();
        channel.show(first, "Saved".into());
        let second = channel.begin();
        channel.show(second, "Sent".into());
        assert!(!channel.clear(first));
        assert_eq!(channel.text.as_deref(), Some("Sent"));
        assert!(channel.clear(second));
        assert_eq!(channel.text, None);
    }
}
