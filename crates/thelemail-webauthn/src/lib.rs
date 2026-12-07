#[cfg(target_os = "macos")]
mod macos;
mod options;
mod response;
#[cfg(windows)]
mod win32;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::Value;

use crate::options::{Creation, Request};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attachment {
    Platform,
    CrossPlatform,
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the request was cancelled")]
    Cancelled,
    #[error("the authenticator did not allow the request")]
    NotAllowed,
    #[error("this authenticator is already registered")]
    InvalidState,
    #[error("passkeys and security keys are not supported here")]
    Unsupported,
    #[error("the request timed out")]
    Timeout,
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Platform(String),
}

#[derive(Clone, Copy, Debug)]
pub struct Anchor(Handle);

#[derive(Clone, Copy, Debug)]
enum Handle {
    #[cfg(target_os = "macos")]
    AppKit(usize),
    #[cfg(windows)]
    Win32(isize),
    Detached,
}

impl Anchor {
    pub fn new(handle: RawWindowHandle) -> Self {
        match handle {
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(appkit) => {
                Self(Handle::AppKit(appkit.ns_view.as_ptr() as usize))
            }
            #[cfg(windows)]
            RawWindowHandle::Win32(win32) => Self(Handle::Win32(win32.hwnd.get())),
            _ => Self(Handle::Detached),
        }
    }

    pub fn from_window(window: &impl HasWindowHandle) -> Result<Self, Error> {
        let handle = window
            .window_handle()
            .map_err(|err| Error::Platform(err.to_string()))?;
        Ok(Self::new(handle.as_raw()))
    }
}

impl From<RawWindowHandle> for Anchor {
    fn from(handle: RawWindowHandle) -> Self {
        Self::new(handle)
    }
}

pub fn supported() -> bool {
    sys::supported()
}

pub async fn create(
    options: &Value,
    attachment: Attachment,
    anchor: Anchor,
) -> Result<Value, Error> {
    let creation = Creation::parse(options)?;
    if !supported() {
        return Err(Error::Unsupported);
    }
    Ok(sys::create(creation, attachment, anchor).await?.to_json())
}

pub async fn get(options: &Value, anchor: Anchor) -> Result<Value, Error> {
    let request = Request::parse(options)?;
    if !supported() {
        return Err(Error::Unsupported);
    }
    Ok(sys::get(request, anchor).await?.to_json())
}

#[cfg(target_os = "macos")]
use macos as sys;

#[cfg(windows)]
use win32 as sys;

#[cfg(not(any(target_os = "macos", windows)))]
mod sys {
    use super::{Anchor, Attachment, Error, Handle};
    use crate::options::{Creation, Request};
    use crate::response::{Assertion, Registration};

    pub fn supported() -> bool {
        false
    }

    pub async fn create(_: Creation, _: Attachment, anchor: Anchor) -> Result<Registration, Error> {
        match anchor.0 {
            Handle::Detached => Err(Error::Unsupported),
        }
    }

    pub async fn get(_: Request, anchor: Anchor) -> Result<Assertion, Error> {
        match anchor.0 {
            Handle::Detached => Err(Error::Unsupported),
        }
    }
}
