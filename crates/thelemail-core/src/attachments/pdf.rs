use std::sync::Arc;

pub use thelemail_preview_host::{Event, Session};

use super::Frame;

struct Payload(Arc<Frame>);

impl AsRef<[u8]> for Payload {
    fn as_ref(&self) -> &[u8] {
        &self.0.payload
    }
}

pub fn open(frame: Arc<Frame>) -> (Session, async_channel::Receiver<Event>) {
    Session::open(
        thelemail_preview_host::helper_path(),
        Arc::new(Payload(frame)),
    )
}
