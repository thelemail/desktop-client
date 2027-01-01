use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ORIGIN};
use reqwest::{Client, Method};
use reqwest_cookie_store::CookieStoreMutex;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::ApiConfig;
use crate::upload::{UploadBegin, Uploads};

const MAX_BLOB_BYTES: usize = 128 * 1024 * 1024;
const MAX_LOG_BYTES: u64 = 1024 * 1024;
const LOG_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Audience {
    Api,
    Submission,
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("host not allowed")]
    HostNotAllowed,
    #[error("invalid request")]
    InvalidRequest,
    #[error("response too large")]
    ResponseTooLarge,
    #[error("network error")]
    Network,
    #[error("too many uploads")]
    Busy,
}

impl Serialize for TransportError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiRequest {
    pub url: String,
    pub method: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Option<Vec<u8>>,
}

pub struct Net {
    api: Client,
    blob: Client,
    uploads: Uploads,
    cookies: Arc<CookieStoreMutex>,
    config: ApiConfig,
    clock_offset_ms: AtomicI64,
}

impl Net {
    pub fn new(config: ApiConfig) -> Result<Self, TransportError> {
        let cookies = Arc::new(CookieStoreMutex::default());
        let api = client_builder()
            .cookie_provider(Arc::clone(&cookies))
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(|_| TransportError::Network)?;
        let blob = client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(300))
            .build()
            .map_err(|_| TransportError::Network)?;
        Ok(Self {
            api,
            blob,
            uploads: Uploads::new()?,
            cookies,
            config,
            clock_offset_ms: AtomicI64::new(0),
        })
    }

    pub fn clock_offset_ms(&self) -> i64 {
        self.clock_offset_ms.load(Ordering::Relaxed)
    }

    fn record_server_date(&self, header: Option<&HeaderValue>) {
        let Some(value) = header else { return };
        let Ok(text) = value.to_str() else { return };
        let Ok(server) = httpdate::parse_http_date(text) else {
            return;
        };
        let Ok(server_ms) = i64::try_from(
            server
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        ) else {
            return;
        };
        let Ok(local_ms) = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        ) else {
            return;
        };
        self.clock_offset_ms
            .store(server_ms - local_ms, Ordering::Relaxed);
    }

    pub fn config(&self) -> &ApiConfig {
        &self.config
    }

    pub fn cookies(&self) -> &Arc<CookieStoreMutex> {
        &self.cookies
    }

    pub async fn request(&self, req: ApiRequest) -> Result<ApiResponse, TransportError> {
        self.send(req, Audience::Api, &self.api, None).await
    }

    pub async fn submit(&self, req: ApiRequest) -> Result<ApiResponse, TransportError> {
        self.send(req, Audience::Submission, &self.api, None).await
    }

    pub async fn fetch_blob(&self, req: ApiRequest) -> Result<ApiResponse, TransportError> {
        self.send(req, Audience::Api, &self.blob, Some(MAX_BLOB_BYTES))
            .await
    }

    pub async fn fetch_log(&self, path: &str) -> Result<Option<Vec<u8>>, TransportError> {
        let base = self.config.log_base.as_str().trim_end_matches('/');
        let resp = self
            .blob
            .get(format!("{base}/{path}"))
            .timeout(LOG_TIMEOUT)
            .send()
            .await
            .map_err(|_| TransportError::Network)?;
        match resp.status().as_u16() {
            200 => read_capped(resp, MAX_LOG_BYTES).await.map(Some),
            404 => Ok(None),
            _ => Err(TransportError::Network),
        }
    }

    pub async fn fetch_policy(
        &self,
        path: &str,
        limit: u64,
    ) -> Result<Option<Vec<u8>>, TransportError> {
        let base = self.config.api_base.as_str().trim_end_matches('/');
        let resp = self
            .blob
            .get(format!("{base}/v1/crypto/policy/files/{path}"))
            .timeout(LOG_TIMEOUT)
            .send()
            .await
            .map_err(|_| TransportError::Network)?;
        match resp.status().as_u16() {
            200 => read_capped(resp, limit).await.map(Some),
            404 => Ok(None),
            _ => Err(TransportError::Network),
        }
    }

    async fn send(
        &self,
        req: ApiRequest,
        audience: Audience,
        client: &Client,
        limit: Option<usize>,
    ) -> Result<ApiResponse, TransportError> {
        let url = Url::parse(&req.url).map_err(|_| TransportError::InvalidRequest)?;
        let permitted = match audience {
            Audience::Api => self.config.allows_api_host(&url),
            Audience::Submission => self.config.allows_submission_host(&url),
        };
        if !permitted {
            return Err(TransportError::HostNotAllowed);
        }
        let method = Method::from_bytes(req.method.as_bytes())
            .map_err(|_| TransportError::InvalidRequest)?;

        let mut headers = HeaderMap::new();
        for (name, value) in &req.headers {
            if is_forbidden_request_header(name) {
                continue;
            }
            let n = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| TransportError::InvalidRequest)?;
            let v = HeaderValue::from_str(value).map_err(|_| TransportError::InvalidRequest)?;
            headers.insert(n, v);
        }
        if !is_native_custody(&method, url.path()) {
            headers.insert(
                ORIGIN,
                HeaderValue::from_str(&self.config.web_origin)
                    .map_err(|_| TransportError::InvalidRequest)?,
            );
        }

        let mut builder = client.request(method, url).headers(headers);
        if let Some(body) = req.body {
            builder = builder.body(body);
        }

        let resp = builder.send().await.map_err(|_| TransportError::Network)?;
        let status = resp.status().as_u16();
        self.record_server_date(resp.headers().get(reqwest::header::DATE));

        let mut out_headers = HashMap::new();
        for (name, value) in resp.headers() {
            if is_hidden_response_header(name.as_str()) {
                continue;
            }
            if let Ok(v) = value.to_str() {
                out_headers.insert(name.as_str().to_owned(), v.to_owned());
            }
        }

        let bytes = read_body(resp, limit).await?;
        Ok(ApiResponse {
            status,
            headers: out_headers,
            body: if bytes.is_empty() {
                None
            } else {
                Some(bytes.to_vec())
            },
        })
    }

    pub fn export_cookies(&self) -> Vec<(String, String)> {
        let store = self.cookies.lock().expect("cookie store");
        store
            .iter_any()
            .map(|c| (c.name().to_owned(), c.value().to_owned()))
            .collect()
    }

    pub fn import_cookie(&self, name: &str, value: &str) -> Result<(), TransportError> {
        let raw = format!("{name}={value}; Path=/v1/auth");
        let mut store = self.cookies.lock().expect("cookie store");
        store
            .parse(&raw, &self.config.api_base)
            .map_err(|_| TransportError::InvalidRequest)?;
        Ok(())
    }

    pub fn forget_cookie(&self, name: &str) {
        let mut store = self.cookies.lock().expect("cookie store");
        let hosts: Vec<(String, String, String)> = store
            .iter_any()
            .filter(|c| c.name() == name)
            .map(|c| {
                (
                    String::from(&c.domain),
                    String::from(&c.path),
                    c.name().to_owned(),
                )
            })
            .collect();
        for (domain, path, name) in hosts {
            store.remove(&domain, &path, &name);
        }
    }

    pub async fn stream_events(&self, raw_url: &str) -> Result<reqwest::Response, TransportError> {
        let url = Url::parse(raw_url).map_err(|_| TransportError::InvalidRequest)?;
        if !self.config.allows_api_host(&url) {
            return Err(TransportError::HostNotAllowed);
        }
        self.api
            .get(url)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .header("X-Client-Version", env!("CARGO_PKG_VERSION"))
            .header(
                ORIGIN,
                HeaderValue::from_str(&self.config.web_origin)
                    .map_err(|_| TransportError::InvalidRequest)?,
            )
            .timeout(std::time::Duration::from_secs(60 * 60))
            .send()
            .await
            .map_err(|_| TransportError::Network)
    }

    pub fn upload_begin(&self, req: UploadBegin) -> Result<String, TransportError> {
        self.uploads.begin(&self.config, req)
    }

    pub async fn upload_chunk(&self, id: &str, chunk: Vec<u8>) -> Result<(), TransportError> {
        self.uploads.push(id, chunk).await
    }

    pub async fn upload_finish(&self, id: &str) -> Result<ApiResponse, TransportError> {
        self.uploads.finish(id).await
    }

    pub fn upload_abort(&self, id: &str) {
        self.uploads.abort(id);
    }
}

async fn read_body(
    resp: reqwest::Response,
    limit: Option<usize>,
) -> Result<Vec<u8>, TransportError> {
    match limit {
        Some(limit) => read_capped(resp, limit as u64).await,
        None => Ok(resp
            .bytes()
            .await
            .map_err(|_| TransportError::Network)?
            .to_vec()),
    }
}

pub async fn read_capped(resp: reqwest::Response, limit: u64) -> Result<Vec<u8>, TransportError> {
    read_capped_with(resp, limit, &mut |_| {}).await
}

pub async fn read_capped_with(
    mut resp: reqwest::Response,
    limit: u64,
    received: &mut (dyn FnMut(u64) + Send),
) -> Result<Vec<u8>, TransportError> {
    if resp.content_length().is_some_and(|len| len > limit) {
        return Err(TransportError::ResponseTooLarge);
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| TransportError::Network)? {
        if out.len() as u64 + chunk.len() as u64 > limit {
            return Err(TransportError::ResponseTooLarge);
        }
        out.extend_from_slice(&chunk);
        received(out.len() as u64);
    }
    Ok(out)
}

pub fn client_builder() -> reqwest::ClientBuilder {
    Client::builder().user_agent(user_agent())
}

pub fn user_agent() -> String {
    format!("Thelemail/{} (macOS)", env!("CARGO_PKG_VERSION"))
}

const NATIVE_CUSTODY_PATHS: [&str; 13] = [
    "/v1/auth/refresh",
    "/v1/auth/2fa/totp/verify",
    "/v1/auth/2fa/backup-code/verify",
    "/v1/auth/2fa/webauthn/init",
    "/v1/auth/2fa/webauthn/verify",
    "/v1/auth/passkey/init",
    "/v1/auth/passkey/complete",
    "/v1/auth/passkeys",
    "/v1/auth/recovery/v2/init",
    "/v1/auth/recovery/v2/complete",
    "/v1/me/keys/rotations",
    "/v1/me/crypto-state/heads",
    "/v1/auth/migrations",
];

pub(crate) fn is_native_custody(method: &Method, path: &str) -> bool {
    NATIVE_CUSTODY_PATHS.contains(&path)
        || path.starts_with("/v1/me/crypto-state/bundles/")
        || path.starts_with("/v1/auth/migrations/")
        || path == "/v1/me/recovery-kits"
        || path.starts_with("/v1/me/recovery-kits/")
        || (*method == Method::PUT && path.starts_with("/v1/me/product-keys/"))
}

pub(crate) fn is_forbidden_request_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(lower.as_str(), "cookie" | "origin" | "referer" | "host")
}

pub(crate) fn is_hidden_response_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "set-cookie" | "connection" | "keep-alive" | "transfer-encoding" | "upgrade"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custody_calls_match_the_mobile_list() {
        for path in [
            "/v1/auth/refresh",
            "/v1/auth/recovery/v2/init",
            "/v1/auth/recovery/v2/complete",
            "/v1/me/keys/rotations",
            "/v1/me/crypto-state/heads",
            "/v1/me/crypto-state/bundles/b-1/revisions/2",
            "/v1/auth/migrations",
            "/v1/auth/migrations/from-login",
            "/v1/auth/migrations/m-1/activate",
            "/v1/auth/2fa/totp/verify",
            "/v1/auth/2fa/backup-code/verify",
            "/v1/auth/2fa/webauthn/init",
            "/v1/auth/2fa/webauthn/verify",
            "/v1/auth/passkey/init",
            "/v1/auth/passkey/complete",
            "/v1/auth/passkeys",
            "/v1/me/recovery-kits",
            "/v1/me/recovery-kits/sources",
            "/v1/me/recovery-kits/k-1/packages/1",
        ] {
            assert!(is_native_custody(&Method::POST, path), "{path}");
        }
        assert!(is_native_custody(
            &Method::PUT,
            "/v1/me/product-keys/app/bundles/b-1/revisions/1"
        ));
        assert!(!is_native_custody(
            &Method::GET,
            "/v1/me/product-keys/app/bundles/b-1/revisions/1"
        ));
        for path in [
            "/v1/auth/recovery/opaque/registration-init",
            "/v1/auth/session/persistent-half",
            "/v1/me",
            "/v1/me/recovery-kits-other",
            "/v1/auth/refresh/extra",
            "/v1/auth/migration/finalize",
            "/v1/auth/password/complete-opaque",
        ] {
            assert!(!is_native_custody(&Method::POST, path), "{path}");
        }
    }

    fn net() -> Net {
        Net::new(ApiConfig {
            api_base: "https://api.thelemail.test/".parse().unwrap(),
            submission_base: "https://submit.thelemail.test/".parse().unwrap(),
            web_origin: "https://app.thelemail.test".to_owned(),
            log_base: "http://127.0.0.1:9/".parse().unwrap(),
        })
        .unwrap()
    }

    #[test]
    fn a_forgotten_cookie_leaves_the_jar_and_others_stay() {
        let net = net();
        net.import_cookie("rt_aaaa0000", "one").unwrap();
        net.import_cookie("rt_bbbb1111", "two").unwrap();
        {
            let mut store = net.cookies.lock().unwrap();
            store
                .parse(
                    "rt_cccc2222=three; Path=/; HttpOnly; Secure",
                    &"https://api.thelemail.test/v1/auth/refresh"
                        .parse()
                        .unwrap(),
                )
                .unwrap();
        }
        net.forget_cookie("rt_aaaa0000");
        net.forget_cookie("rt_cccc2222");
        let left: Vec<String> = net.export_cookies().into_iter().map(|(n, _)| n).collect();
        assert_eq!(left, vec!["rt_bbbb1111".to_owned()]);
    }
}
