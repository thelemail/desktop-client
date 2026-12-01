mod boundary;
pub mod clipboard;
mod editor;
mod history;
mod model;
mod outline;
mod step;
#[cfg(test)]
mod tests;

pub use boundary::{hard_line_end, hard_line_start, word_at};
pub use editor::{Clock, Direction, Editor, Selection, Unit};
pub use history::{EditKind, History};
pub use model::{
    BREAK, Container, Doc, Image, Inline, Kind, Marks, Node, OBJECT, Para, floor_char, next_key,
};
pub use outline::{Leaf, Outline, Point, utf8_offset, utf16_len};
pub use step::{Step, StepError};
