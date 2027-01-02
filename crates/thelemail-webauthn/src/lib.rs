#[cfg(target_os = "macos")]
mod macos;
mod options;
mod response;
#[cfg(windows)]
mod win32;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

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

pub const SECRET_LENGTH: usize = 32;
pub type SecretInput = [u8; SECRET_LENGTH];

pub struct Secret(Zeroizing<[u8; SECRET_LENGTH]>);

impl Secret {
    pub fn new(mut bytes: Vec<u8>) -> Option<Self> {
        let secret = bytes.as_slice().try_into().ok().map(Zeroizing::new);
        bytes.zeroize();
        secret.map(Self)
    }

    pub fn expose(&self) -> &[u8; SECRET_LENGTH] {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

#[derive(Debug)]
pub struct Registered {
    pub credential: Value,
    pub refused: bool,
    pub secret: Option<Secret>,
}

#[derive(Debug)]
pub struct Asserted {
    pub credential: Value,
    pub secret: Option<Secret>,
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

pub fn unlock_supported() -> bool {
    sys::unlock_supported()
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
    Ok(sys::create(creation, attachment, None, anchor)
        .await?
        .to_json())
}

pub async fn get(options: &Value, anchor: Anchor) -> Result<Value, Error> {
    let request = Request::parse(options)?;
    if !supported() {
        return Err(Error::Unsupported);
    }
    Ok(sys::get(request, Purpose::Confirm, anchor).await?.to_json())
}

pub async fn create_unlock(
    options: &Value,
    input: SecretInput,
    anchor: Anchor,
) -> Result<Registered, Error> {
    let creation = Creation::parse(options)?;
    if !unlock_supported() {
        return Err(Error::Unsupported);
    }
    Ok(
        sys::create(creation, UNLOCK_ATTACHMENT, Some(input), anchor)
            .await?
            .into_registered(),
    )
}

pub async fn get_unlock(
    options: &Value,
    input: Option<SecretInput>,
    anchor: Anchor,
) -> Result<Asserted, Error> {
    let request = Request::parse(options)?;
    if !unlock_supported() {
        return Err(Error::Unsupported);
    }
    let assertion = sys::get(request, Purpose::Unlock(input), anchor).await?;
    Ok(Asserted {
        credential: assertion.to_json(),
        secret: assertion.secret,
    })
}

const UNLOCK_ATTACHMENT: Attachment = if cfg!(target_os = "macos") {
    Attachment::Platform
} else {
    Attachment::Any
};

#[derive(Clone, Copy)]
enum Purpose {
    Confirm,
    Unlock(Option<SecretInput>),
}

#[cfg(target_os = "macos")]
use macos as sys;

#[cfg(windows)]
use win32 as sys;

#[cfg(not(any(target_os = "macos", windows)))]
mod sys {
    use super::{Anchor, Attachment, Error, Handle, Purpose, SecretInput};
    use crate::options::{Creation, Request};
    use crate::response::{Assertion, Registration};

    pub fn supported() -> bool {
        false
    }

    pub fn unlock_supported() -> bool {
        false
    }

    pub async fn create(
        _: Creation,
        _: Attachment,
        _: Option<SecretInput>,
        anchor: Anchor,
    ) -> Result<Registration, Error> {
        match anchor.0 {
            Handle::Detached => Err(Error::Unsupported),
        }
    }

    pub async fn get(_: Request, _: Purpose, anchor: Anchor) -> Result<Assertion, Error> {
        match anchor.0 {
            Handle::Detached => Err(Error::Unsupported),
        }
    }
}
