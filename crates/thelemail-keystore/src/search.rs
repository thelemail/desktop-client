use base64::Engine as _;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use thelemail_trust::{Empty, Family, TrustError};
use zeroize::Zeroizing;

use crate::Keystore;

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchRefusal {
    Locked,
    Unavailable,
    StaleEpoch,
    Invalid,
    NoSession,
    TooLarge,
}

impl SearchRefusal {
    fn parse(code: &str) -> Option<Self> {
        Some(match code {
            "locked" => Self::Locked,
            "unavailable" => Self::Unavailable,
            "stale_epoch" => Self::StaleEpoch,
            "invalid" => Self::Invalid,
            "no_session" => Self::NoSession,
            "too_large" => Self::TooLarge,
            _ => return None,
        })
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Locked => "locked",
            Self::Unavailable => "unavailable",
            Self::StaleEpoch => "stale_epoch",
            Self::Invalid => "invalid",
            Self::NoSession => "no_session",
            Self::TooLarge => "too_large",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("search: {}", .0.code())]
    Refused(SearchRefusal),
    #[error(transparent)]
    Trust(#[from] TrustError),
}

impl SearchError {
    pub fn refusal(&self) -> Option<SearchRefusal> {
        match self {
            Self::Refused(r) => Some(*r),
            Self::Trust(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    Document,
    Vectors,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Message,
    Draft,
    Scheduled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactContext {
    pub kind: ArtifactKind,
    pub source_kind: SourceKind,
    pub source_id: String,
    pub content_revision: u64,
    pub component_epoch: u64,
    pub extraction_revision: u64,
}

impl ArtifactContext {
    fn wire(&self) -> Value {
        json!({
            "kind": match self.kind {
                ArtifactKind::Document => "document",
                ArtifactKind::Vectors => "vectors",
            },
            "sourceKind": match self.source_kind {
                SourceKind::Message => "message",
                SourceKind::Draft => "draft",
                SourceKind::Scheduled => "scheduled",
            },
            "sourceId": self.source_id,
            "contentRevision": self.content_revision,
            "componentEpoch": self.component_epoch,
            "extractionRevision": self.extraction_revision,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply<T> {
    refused: Option<String>,
    #[serde(flatten)]
    ok: Option<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RootReply {
    session: String,
    generation_id: String,
    bundle: Option<String>,
}

#[derive(Deserialize)]
struct DataReply {
    data: String,
}

#[derive(Deserialize)]
struct KeyReply {
    key: String,
}

fn search<T: DeserializeOwned>(request: &Value) -> Result<T, SearchError> {
    let reply: Reply<T> = thelemail_trust::call(Family::Search, request)?;
    if let Some(code) = reply.refused {
        return Err(match SearchRefusal::parse(&code) {
            Some(r) => SearchError::Refused(r),
            None => SearchError::Trust(TrustError::Call(code)),
        });
    }
    reply.ok.ok_or(SearchError::Trust(TrustError::Response))
}

fn decode(encoded: String) -> Result<Zeroizing<Vec<u8>>, SearchError> {
    let encoded = Zeroizing::new(encoded);
    b64()
        .decode(encoded.as_bytes())
        .map(Zeroizing::new)
        .map_err(|_| SearchError::Trust(TrustError::Response))
}

#[derive(Debug)]
pub struct SearchSession {
    account_id: String,
    session: String,
    generation_id: String,
}

#[derive(Debug)]
pub struct OpenedSearchRoot {
    pub session: SearchSession,
    pub minted_bundle: Option<Vec<u8>>,
}

impl Keystore {
    pub fn open_search_root(
        &self,
        account_id: &str,
        bundle: Option<&[u8]>,
    ) -> Result<OpenedSearchRoot, SearchError> {
        let mut request = json!({"op": "openRoot", "accountId": account_id});
        if let Some(bundle) = bundle {
            request["bundle"] = b64().encode(bundle).into();
        }
        let reply: RootReply = search(&request)?;
        let minted_bundle = match reply.bundle {
            Some(bundle) => Some(decode(bundle)?.to_vec()),
            None => None,
        };
        Ok(OpenedSearchRoot {
            session: SearchSession {
                account_id: account_id.to_owned(),
                session: reply.session,
                generation_id: reply.generation_id,
            },
            minted_bundle,
        })
    }

    pub fn close_search_sessions(&self, account_id: &str) {
        let _ = thelemail_trust::call::<Empty>(
            Family::Search,
            &json!({"op": "close", "accountId": account_id}),
        );
    }
}

impl SearchSession {
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub fn id(&self) -> &str {
        &self.session
    }

    pub fn generation_id(&self) -> &str {
        &self.generation_id
    }

    fn request(&self, op: &str) -> Value {
        json!({"op": op, "accountId": self.account_id, "session": self.session})
    }

    pub fn seal_artifact(
        &self,
        context: &ArtifactContext,
        payload: &[u8],
    ) -> Result<Vec<u8>, SearchError> {
        let mut request = self.request("sealArtifact");
        request["artifact"] = context.wire();
        let encoded = Zeroizing::new(b64().encode(payload));
        request["payload"] = Value::String(encoded.to_string());
        let reply = search::<DataReply>(&request);
        if let Some(Value::String(s)) = request.get_mut("payload") {
            zeroize::Zeroize::zeroize(s);
        }
        Ok(decode(reply?.data)?.to_vec())
    }

    pub fn open_artifact(
        &self,
        context: &ArtifactContext,
        artifact: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, SearchError> {
        let mut request = self.request("openArtifact");
        request["artifact"] = context.wire();
        request["data"] = b64().encode(artifact).into();
        decode(search::<DataReply>(&request)?.data)
    }

    pub fn db_key(&self, installation_salt: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>, SearchError> {
        self.key("dbKey", installation_salt)
    }

    pub fn history_key(
        &self,
        installation_salt: &[u8; 32],
    ) -> Result<Zeroizing<[u8; 32]>, SearchError> {
        self.key("historyKey", installation_salt)
    }

    fn key(&self, op: &str, salt: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>, SearchError> {
        let mut request = self.request(op);
        request["salt"] = b64().encode(salt).into();
        let raw = decode(search::<KeyReply>(&request)?.key)?;
        let mut key = Zeroizing::new([0u8; 32]);
        if raw.len() != key.len() {
            return Err(SearchError::Trust(TrustError::Response));
        }
        key.copy_from_slice(&raw);
        Ok(key)
    }
}

impl Drop for SearchSession {
    fn drop(&mut self) {
        let _ = thelemail_trust::call::<Empty>(Family::Search, &self.request("close"));
    }
}
