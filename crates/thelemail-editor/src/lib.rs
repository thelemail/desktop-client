mod boundary;
pub mod clipboard;
mod compose;
mod editor;
mod format;
mod history;
pub mod html;
mod linkify;
mod model;
mod outline;
pub mod source;
pub mod spell;
mod step;
#[cfg(test)]
mod tests;
mod tree;
mod uri;

pub use boundary::{hard_line_end, hard_line_start, word_at};
pub use compose::{Body, Quote, compose_body};
pub use editor::{Clock, Direction, Editor, Selection, Unit};
pub use format::{Active, ListKind, MarkKind};
pub use history::{EditKind, History};
pub use model::{
    BREAK, Container, Doc, INLINE_CID_DOMAIN, Image, Inline, Kind, Marks, Node, OBJECT, Para,
    floor_char, next_key,
};
pub use outline::{Leaf, Outline, Point, utf8_offset, utf16_len};
pub use step::{Step, StepError};
pub use uri::{is_allowed_uri, should_auto_link};
