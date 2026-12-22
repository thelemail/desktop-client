use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use sha2::{Digest, Sha256};

const COORD: usize = 32;
pub(crate) const SIGNATURE_LEN: usize = 2 * COORD;
pub(crate) const POINT_LEN: usize = 1 + 2 * COORD;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProofError {
    #[error("unsupported key")]
    Key,
    #[error("invalid target uri")]
    Uri,
    #[error("invalid signature encoding")]
    Signature,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Jwk {
    pub kty: String,
    pub crv: String,
    pub x: String,
    pub y: String,
}

impl Jwk {
    pub fn from_point(point: &[u8]) -> Result<Self, ProofError> {
        if point.len() != POINT_LEN || point[0] != 4 {
            return Err(ProofError::Key);
        }
        p256::ecdsa::VerifyingKey::from_sec1_bytes(point).map_err(|_| ProofError::Key)?;
        Ok(Self {
            kty: "EC".to_owned(),
            crv: "P-256".to_owned(),
            x: b64(&point[1..1 + COORD]),
            y: b64(&point[1 + COORD..]),
        })
    }

    pub fn thumbprint(&self) -> String {
        #[derive(Serialize)]
        struct Canonical<'a> {
            crv: &'a str,
            kty: &'a str,
            x: &'a str,
            y: &'a str,
        }
        let canonical = serde_json::to_vec(&Canonical {
            crv: &self.crv,
            kty: &self.kty,
            x: &self.x,
            y: &self.y,
        })
        .unwrap_or_default();
        b64(&Sha256::digest(canonical))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Claims {
    pub jti: String,
    pub htm: String,
    pub htu: String,
    pub iat: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ath: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
}

#[derive(Serialize)]
struct Header<'a> {
    typ: &'static str,
    alg: &'static str,
    jwk: &'a Jwk,
}

pub fn header(jwk: &Jwk) -> String {
    let header = Header {
        typ: "dpop+jwt",
        alg: "ES256",
        jwk,
    };
    b64(&serde_json::to_vec(&header).unwrap_or_default())
}

pub fn signing_input(header: &str, claims: &Claims) -> String {
    let payload = serde_json::to_vec(claims).unwrap_or_default();
    format!("{header}.{}", b64(&payload))
}

pub fn assemble(signing_input: &str, signature: &[u8; SIGNATURE_LEN]) -> String {
    format!("{signing_input}.{}", b64(signature))
}

pub fn access_token_hash(token: &str) -> String {
    b64(&Sha256::digest(token.as_bytes()))
}

pub fn jti() -> String {
    let mut bytes = [0u8; 16];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut bytes);
    b64(&bytes)
}

pub fn normalize_uri(raw: &str) -> Result<String, ProofError> {
    let url = url::Url::parse(raw).map_err(|_| ProofError::Uri)?;
    let scheme = url.scheme();
    if (scheme != "https" && scheme != "http")
        || url.cannot_be_a_base()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ProofError::Uri);
    }
    let host = match url.host() {
        Some(url::Host::Domain(domain)) => domain.to_ascii_lowercase(),
        Some(url::Host::Ipv4(ip)) => ip.to_string(),
        Some(url::Host::Ipv6(ip)) => format!("[{ip}]"),
        None => return Err(ProofError::Uri),
    };
    let authority = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    let path = remove_dot_segments(&normalize_percent(url.path())?);
    let path = if path.is_empty() {
        "/".to_owned()
    } else {
        path
    };
    Ok(format!("{scheme}://{authority}{path}"))
}

pub fn origin(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    match url.origin() {
        url::Origin::Tuple(..) => Some(url.origin().ascii_serialization()),
        url::Origin::Opaque(_) => None,
    }
}

fn normalize_percent(path: &str) -> Result<String, ProofError> {
    let bytes = path.as_bytes();
    let mut out = String::with_capacity(path.len());
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c != b'%' {
            out.push(c as char);
            i += 1;
            continue;
        }
        let (Some(hi), Some(lo)) = (
            bytes.get(i + 1).copied().and_then(hex_value),
            bytes.get(i + 2).copied().and_then(hex_value),
        ) else {
            return Err(ProofError::Uri);
        };
        let decoded = (hi << 4) | lo;
        if decoded.is_ascii_alphanumeric() || matches!(decoded, b'-' | b'.' | b'_' | b'~') {
            out.push(decoded as char);
        } else {
            out.push('%');
            out.push(bytes[i + 1].to_ascii_uppercase() as char);
            out.push(bytes[i + 2].to_ascii_uppercase() as char);
        }
        i += 3;
    }
    Ok(out)
}

fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn remove_dot_segments(input: &str) -> String {
    let mut rest = input;
    let mut out: Vec<&str> = Vec::new();
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix("../") {
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix("./") {
            rest = tail;
        } else if rest.starts_with("/./") {
            rest = &rest[2..];
        } else if rest == "/." {
            rest = "/";
        } else if rest.starts_with("/../") {
            rest = &rest[3..];
            out.pop();
        } else if rest == "/.." {
            rest = "/";
            out.pop();
        } else if rest == "." || rest == ".." {
            rest = "";
        } else {
            let start = usize::from(rest.starts_with('/'));
            let end = rest[start..].find('/').map_or(rest.len(), |at| at + start);
            out.push(&rest[..end]);
            rest = &rest[end..];
        }
    }
    out.concat()
}

pub fn raw_signature(signature: &[u8]) -> Result<[u8; SIGNATURE_LEN], ProofError> {
    if let Ok(raw) = <[u8; SIGNATURE_LEN]>::try_from(signature) {
        return Ok(raw);
    }
    let body = der_take(signature, 0x30).and_then(|(body, rest)| rest.is_empty().then_some(body));
    let (r, body) = body
        .and_then(|b| der_take(b, 0x02))
        .ok_or(ProofError::Signature)?;
    let (s, rest) = der_take(body, 0x02).ok_or(ProofError::Signature)?;
    if !rest.is_empty() {
        return Err(ProofError::Signature);
    }
    let mut out = [0u8; SIGNATURE_LEN];
    place(r, &mut out[..COORD])?;
    place(s, &mut out[COORD..])?;
    Ok(out)
}

fn der_take(input: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&first, rest) = input.split_first()?;
    if first != tag {
        return None;
    }
    let (&len, rest) = rest.split_first()?;
    let (len, rest) = match len {
        0..=0x7f => (usize::from(len), rest),
        0x81 => {
            let (&long, rest) = rest.split_first()?;
            (usize::from(long), rest)
        }
        _ => return None,
    };
    (rest.len() >= len).then(|| rest.split_at(len))
}

fn place(integer: &[u8], into: &mut [u8]) -> Result<(), ProofError> {
    let trimmed = match integer {
        [0, tail @ ..] if tail.first().is_some_and(|b| b & 0x80 != 0) => tail,
        [first, ..] if first & 0x80 == 0 => integer,
        _ => return Err(ProofError::Signature),
    };
    if trimmed.is_empty() || trimmed.len() > into.len() || trimmed.iter().all(|b| *b == 0) {
        return Err(ProofError::Signature);
    }
    let offset = into.len() - trimmed.len();
    into[offset..].copy_from_slice(trimmed);
    Ok(())
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}
