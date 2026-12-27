use crate::zoom::px;
use gpui_kit::{Hsla, Styled, Svg, svg};

macro_rules! artwork {
    ($($name:ident => $path:literal, $aspect:expr;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Artwork {
            $($name,)*
        }

        impl Artwork {
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];

            pub const fn path(self) -> &'static str {
                match self {
                    $(Self::$name => $path,)*
                }
            }

            const fn bytes(self) -> &'static [u8] {
                match self {
                    $(Self::$name => include_bytes!(concat!("../assets/", $path)),)*
                }
            }

            pub const fn aspect(self) -> f32 {
                match self {
                    $(Self::$name => $aspect,)*
                }
            }
        }
    };
}

const PLATE: f32 = 500.0 / 344.0;
const HILLS: f32 = 750.0 / 235.0;

artwork! {
    Archive => "mail/archive.svg", PLATE;
    Drafts => "mail/drafts.svg", PLATE;
    Folder => "mail/folder.svg", PLATE;
    Inbox => "mail/inbox.svg", PLATE;
    Label => "mail/label.svg", PLATE;
    Reader => "mail/reader.svg", PLATE;
    Scheduled => "mail/scheduled.svg", PLATE;
    Search => "mail/search.svg", PLATE;
    Sent => "mail/sent.svg", PLATE;
    Snoozed => "mail/snoozed.svg", PLATE;
    Spam => "mail/spam.svg", PLATE;
    Starred => "mail/starred.svg", PLATE;
    Trash => "mail/trash.svg", PLATE;
    ReadingGlasses => "settings/reading-glasses.svg", PLATE;
    GateBack => "riverbank/gate-back.svg", PLATE;
    GateFront => "riverbank/gate-front.svg", PLATE;
    HillsLeft => "riverbank/hills-left.svg", HILLS;
    HillsRight => "riverbank/hills-right.svg", HILLS;
}

impl Artwork {
    pub fn draw(self, width: f32, color: Hsla) -> Svg {
        svg()
            .path(self.path())
            .flex_none()
            .w(px(width))
            .h(px(width / self.aspect()))
            .text_color(color)
    }
}

pub(crate) fn asset(path: &str) -> Option<&'static [u8]> {
    Artwork::ALL
        .iter()
        .find(|art| art.path() == path)
        .map(|art| art.bytes())
}

pub(crate) fn paths() -> impl Iterator<Item = &'static str> {
    Artwork::ALL.iter().map(|art| art.path())
}
