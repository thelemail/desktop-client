use std::time::Duration;

use reqwest::redirect;
use serde::{Deserialize, Serialize};
use thelemail_release::manifest::{
    self as release, MANIFEST_LIMIT, Platform, SIGNATURE_LIMIT, Verified,
};
use url::Url;

use crate::keychain::{self, Read};

pub const MANIFEST_URL: &str =
    "https://github.com/thelemail/desktop-client/releases/latest/download/latest.json";
const RELEASE_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(60);
const READ_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Network(String),
    Status(u16),
    Integrity(&'static str),
    Local(String),
}

impl Refusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Network(_) => "network",
            Self::Status(_) => "status",
            Self::Integrity(code) => code,
            Self::Local(_) => "local",
        }
    }

    pub fn reached_host(&self) -> bool {
        matches!(self, Self::Status(_) | Self::Integrity(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted {
    pub version: String,
    pub pub_date: String,
}

pub trait AcceptedStore: Send + Sync {
    fn load(&self) -> Result<Option<Accepted>, String>;
    fn save(&self, accepted: &Accepted) -> Result<(), String>;
}

pub struct Keychain;

impl AcceptedStore for Keychain {
    fn load(&self) -> Result<Option<Accepted>, String> {
        match keychain::accepted_release() {
            Read::Found(value) => Ok(serde_json::from_str(&value).ok()),
            Read::NotPresent => Ok(None),
            Read::Failed(err) => Err(err),
        }
    }

    fn save(&self, accepted: &Accepted) -> Result<(), String> {
        let value = serde_json::to_string(accepted).map_err(|e| e.to_string())?;
        keychain::put_accepted_release(&value)
    }
}

#[derive(Debug, Clone)]
pub struct Endpoint {
    manifest: Url,
    hosts: Vec<String>,
    https: bool,
    pubkey: String,
}

impl Endpoint {
    pub fn release() -> Self {
        Self {
            manifest: Url::parse(MANIFEST_URL).expect("manifest url"),
            hosts: RELEASE_HOSTS.iter().map(|h| (*h).to_owned()).collect(),
            https: true,
            pubkey: thelemail_release::PUBKEY.to_owned(),
        }
    }

    #[cfg(test)]
    pub(crate) fn local(manifest: Url, hosts: &[&str], pubkey: &str) -> Self {
        Self {
            manifest,
            hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
            https: false,
            pubkey: pubkey.to_owned(),
        }
    }

    fn allows(&self, url: &Url) -> bool {
        let scheme = if self.https {
            url.scheme() == "https"
        } else {
            matches!(url.scheme(), "https" | "http")
        };
        scheme
            && url
                .host_str()
                .is_some_and(|host| self.hosts.iter().any(|allowed| allowed == host))
    }

    fn signature_url(&self) -> Url {
        let mut url = self.manifest.clone();
        url.set_path(&format!("{}.minisig", self.manifest.path()));
        url
    }

    pub fn client(&self) -> Result<reqwest::Client, Refusal> {
        let policy = self.clone();
        reqwest::Client::builder()
            .https_only(self.https)
            .redirect(redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    attempt.error("too many redirects")
                } else if policy.allows(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.error("redirect leaves the release hosts")
                }
            }))
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .user_agent(thelemail_api::user_agent())
            .build()
            .map_err(|e| Refusal::Local(e.to_string()))
    }

    async fn get(
        &self,
        client: &reqwest::Client,
        url: Url,
        limit: u64,
        timeout: Option<Duration>,
    ) -> Result<Vec<u8>, Refusal> {
        if !self.allows(&url) {
            return Err(Refusal::Integrity("off_host"));
        }
        let mut request = client.get(url);
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        let mut response = request.send().await.map_err(transport)?;
        if !response.status().is_success() {
            return Err(Refusal::Status(response.status().as_u16()));
        }
        if response.content_length().is_some_and(|len| len > limit) {
            return Err(Refusal::Integrity("too_large"));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(transport)? {
            if body.len() as u64 + chunk.len() as u64 > limit {
                return Err(Refusal::Integrity("too_large"));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    pub async fn fetch(
        &self,
        client: &reqwest::Client,
        store: &dyn AcceptedStore,
    ) -> Result<Verified, Refusal> {
        let body = self
            .get(
                client,
                self.manifest.clone(),
                MANIFEST_LIMIT as u64,
                Some(MANIFEST_TIMEOUT),
            )
            .await?;
        let signature = match self
            .get(
                client,
                self.signature_url(),
                SIGNATURE_LIMIT as u64,
                Some(MANIFEST_TIMEOUT),
            )
            .await
        {
            Ok(bytes) => String::from_utf8(bytes).map_err(|_| Refusal::Integrity("signature"))?,
            Err(Refusal::Status(404)) => return Err(Refusal::Integrity("unsigned")),
            Err(err) => return Err(err),
        };
        let verified = release::verify_manifest(&self.pubkey, &body, &signature)
            .map_err(|e| Refusal::Integrity(e.code()))?;
        let accepted = store.load().map_err(Refusal::Local)?;
        check_fresh(accepted.as_ref(), &verified)?;
        store
            .save(&Accepted {
                version: verified.manifest.version.clone(),
                pub_date: verified.manifest.pub_date.clone(),
            })
            .map_err(Refusal::Local)?;
        Ok(verified)
    }

    pub async fn download(
        &self,
        client: &reqwest::Client,
        platform: &Platform,
    ) -> Result<Vec<u8>, Refusal> {
        let url = Url::parse(&platform.url).map_err(|_| Refusal::Integrity("malformed"))?;
        let bytes = self.get(client, url, platform.size, None).await?;
        if !release::matches_artefact(platform, &bytes) {
            return Err(Refusal::Integrity("digest"));
        }
        thelemail_release::verify(&self.pubkey, &bytes, &platform.signature)
            .map_err(|_| Refusal::Integrity("signature"))?;
        Ok(bytes)
    }
}

fn transport(err: reqwest::Error) -> Refusal {
    if err.is_redirect() {
        Refusal::Integrity("off_host")
    } else {
        Refusal::Network(err.to_string())
    }
}

fn check_fresh(accepted: Option<&Accepted>, verified: &Verified) -> Result<(), Refusal> {
    let Some(accepted) = accepted else {
        return Ok(());
    };
    let published: Option<jiff::Timestamp> = accepted.pub_date.parse().ok();
    let version = semver::Version::parse(&accepted.version).ok();
    if published.is_some_and(|p| verified.published < p)
        || version.is_some_and(|v| verified.version < v)
    {
        return Err(Refusal::Integrity("stale"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
