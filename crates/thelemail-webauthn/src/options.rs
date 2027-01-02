use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::Value;

use crate::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelyingParty {
    Account,
    Unlock,
}

impl RelyingParty {
    pub fn id(self) -> &'static str {
        match self {
            Self::Account => "thelemail.com",
            Self::Unlock => "auth.thelemail.com",
        }
    }

    fn parse(id: Option<&str>) -> Result<Self, Error> {
        match id {
            None => Ok(Self::Account),
            Some(id) => [Self::Account, Self::Unlock]
                .into_iter()
                .find(|rp| rp.id() == id)
                .ok_or_else(|| {
                    Error::Platform(format!("relying party {id} is not one of Thelemail's"))
                }),
        }
    }
}

const DEFAULT_ALGORITHMS: [i32; 2] = [-7, -257];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Requirement {
    Required,
    Preferred,
    Discouraged,
}

impl Requirement {
    fn parse(value: Option<&str>, fallback: Self) -> Self {
        match value {
            Some("required") => Self::Required,
            Some("preferred") => Self::Preferred,
            Some("discouraged") => Self::Discouraged,
            _ => fallback,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conveyance {
    None,
    Indirect,
    Direct,
    Enterprise,
}

impl Conveyance {
    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("indirect") => Self::Indirect,
            Some("direct") => Self::Direct,
            Some("enterprise") => Self::Enterprise,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Transport {
    Ble,
    Hybrid,
    Internal,
    Nfc,
    SmartCard,
    Usb,
}

impl Transport {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ble" => Some(Self::Ble),
            "hybrid" => Some(Self::Hybrid),
            "internal" => Some(Self::Internal),
            "nfc" => Some(Self::Nfc),
            "smart-card" => Some(Self::SmartCard),
            "usb" => Some(Self::Usb),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ble => "ble",
            Self::Hybrid => "hybrid",
            Self::Internal => "internal",
            Self::Nfc => "nfc",
            Self::SmartCard => "smart-card",
            Self::Usb => "usb",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub id: Vec<u8>,
    pub transports: Vec<Transport>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Creation {
    pub rp: RelyingParty,
    pub rp_name: String,
    pub user_id: Vec<u8>,
    pub user_name: String,
    pub user_display_name: String,
    pub challenge: Vec<u8>,
    pub algorithms: Vec<i32>,
    pub timeout: Option<Duration>,
    pub exclude: Vec<Descriptor>,
    pub user_verification: Requirement,
    pub resident_key: Requirement,
    pub attestation: Conveyance,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub rp: RelyingParty,
    pub challenge: Vec<u8>,
    pub timeout: Option<Duration>,
    pub allow: Vec<Descriptor>,
    pub user_verification: Requirement,
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ceremony {
    Create,
    Get,
}

#[cfg(any(windows, test))]
impl Ceremony {
    fn as_str(self) -> &'static str {
        match self {
            Self::Create => "webauthn.create",
            Self::Get => "webauthn.get",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCreation {
    rp: RawRp,
    user: RawUser,
    challenge: String,
    #[serde(default)]
    pub_key_cred_params: Vec<RawParam>,
    timeout: Option<u64>,
    #[serde(default)]
    exclude_credentials: Vec<RawDescriptor>,
    #[serde(default)]
    authenticator_selection: RawSelection,
    attestation: Option<String>,
}

#[derive(Deserialize)]
struct RawRp {
    id: Option<String>,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawUser {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    display_name: String,
}

#[derive(Deserialize)]
struct RawParam {
    #[serde(rename = "type")]
    kind: String,
    alg: i64,
}

#[derive(Deserialize)]
struct RawDescriptor {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    id: String,
    #[serde(default)]
    transports: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSelection {
    resident_key: Option<String>,
    require_resident_key: Option<bool>,
    user_verification: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRequest {
    challenge: String,
    timeout: Option<u64>,
    rp_id: Option<String>,
    #[serde(default)]
    allow_credentials: Vec<RawDescriptor>,
    user_verification: Option<String>,
}

fn unwrap(options: &Value) -> &Value {
    options.get("publicKey").unwrap_or(options)
}

fn malformed(what: &str) -> Error {
    Error::Platform(format!("malformed WebAuthn options: {what}"))
}

pub fn decode(field: &str, value: &str) -> Result<Vec<u8>, Error> {
    URL_SAFE_NO_PAD
        .decode(value.trim_end_matches('='))
        .map_err(|_| malformed(field))
}

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn timeout(ms: Option<u64>) -> Option<Duration> {
    ms.filter(|ms| *ms > 0).map(Duration::from_millis)
}

fn descriptors(field: &str, raw: Vec<RawDescriptor>) -> Result<Vec<Descriptor>, Error> {
    raw.into_iter()
        .filter(|d| d.kind.as_deref().is_none_or(|kind| kind == "public-key"))
        .map(|d| {
            let mut transports: Vec<Transport> = d
                .transports
                .iter()
                .filter_map(|t| Transport::parse(t))
                .collect();
            transports.sort();
            transports.dedup();
            Ok(Descriptor {
                id: decode(field, &d.id)?,
                transports,
            })
        })
        .collect()
}

impl Creation {
    pub fn parse(options: &Value) -> Result<Self, Error> {
        let raw: RawCreation = serde_json::from_value(unwrap(options).clone())
            .map_err(|err| malformed(&err.to_string()))?;
        let rp = RelyingParty::parse(raw.rp.id.as_deref())?;
        let mut algorithms: Vec<i32> = raw
            .pub_key_cred_params
            .iter()
            .filter(|p| p.kind == "public-key")
            .filter_map(|p| i32::try_from(p.alg).ok())
            .collect();
        if algorithms.is_empty() {
            algorithms = DEFAULT_ALGORITHMS.to_vec();
        }
        let selection = raw.authenticator_selection;
        let resident_fallback = if selection.require_resident_key == Some(true) {
            Requirement::Required
        } else {
            Requirement::Discouraged
        };
        Ok(Self {
            rp,
            rp_name: raw.rp.name,
            user_id: decode("user.id", &raw.user.id)?,
            user_display_name: if raw.user.display_name.is_empty() {
                raw.user.name.clone()
            } else {
                raw.user.display_name
            },
            user_name: raw.user.name,
            challenge: decode("challenge", &raw.challenge)?,
            algorithms,
            timeout: timeout(raw.timeout),
            exclude: descriptors("excludeCredentials", raw.exclude_credentials)?,
            user_verification: Requirement::parse(
                selection.user_verification.as_deref(),
                Requirement::Preferred,
            ),
            resident_key: Requirement::parse(selection.resident_key.as_deref(), resident_fallback),
            attestation: Conveyance::parse(raw.attestation.as_deref()),
        })
    }
}

impl Request {
    pub fn parse(options: &Value) -> Result<Self, Error> {
        let raw: RawRequest = serde_json::from_value(unwrap(options).clone())
            .map_err(|err| malformed(&err.to_string()))?;
        Ok(Self {
            rp: RelyingParty::parse(raw.rp_id.as_deref())?,
            challenge: decode("challenge", &raw.challenge)?,
            timeout: timeout(raw.timeout),
            allow: descriptors("allowCredentials", raw.allow_credentials)?,
            user_verification: Requirement::parse(
                raw.user_verification.as_deref(),
                Requirement::Preferred,
            ),
        })
    }
}

#[cfg(any(windows, test))]
pub fn client_data(ceremony: Ceremony, rp: RelyingParty, challenge: &[u8]) -> Vec<u8> {
    format!(
        r#"{{"type":"{}","challenge":"{}","origin":"https://{}","crossOrigin":false}}"#,
        ceremony.as_str(),
        encode(challenge),
        rp.id()
    )
    .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn creation_fixture() -> Value {
        json!({
            "rp": {"name": "Thelemail", "id": "thelemail.com"},
            "user": {
                "name": "ada@thelemail.test",
                "displayName": "ada@thelemail.test",
                "id": "AZOr1lzYd-qgBdPtkxW_9w"
            },
            "challenge": "Zm9vLWJhcl9iYXo-_w",
            "pubKeyCredParams": [
                {"type": "public-key", "alg": -7},
                {"type": "public-key", "alg": -35},
                {"type": "public-key", "alg": -36},
                {"type": "public-key", "alg": -257},
                {"type": "public-key", "alg": -258},
                {"type": "public-key", "alg": -259},
                {"type": "public-key", "alg": -37},
                {"type": "public-key", "alg": -38},
                {"type": "public-key", "alg": -39},
                {"type": "public-key", "alg": -8}
            ],
            "timeout": 300000,
            "excludeCredentials": [
                {"type": "public-key", "id": "q83vEjRWeJA", "transports": ["usb", "nfc", "carrier-pigeon"]},
                {"type": "public-key", "id": "_-8"}
            ],
            "authenticatorSelection": {"residentKey": "preferred", "userVerification": "required"},
            "attestation": "none"
        })
    }

    #[test]
    fn parses_go_webauthn_creation_options() {
        let parsed = Creation::parse(&creation_fixture()).unwrap();
        assert_eq!(parsed.rp_name, "Thelemail");
        assert_eq!(
            parsed.user_id,
            [
                0x01, 0x93, 0xab, 0xd6, 0x5c, 0xd8, 0x77, 0xea, 0xa0, 0x05, 0xd3, 0xed, 0x93, 0x15,
                0xbf, 0xf7
            ]
        );
        assert_eq!(parsed.user_name, "ada@thelemail.test");
        assert_eq!(parsed.challenge, b"foo-bar_baz>\xff");
        assert_eq!(
            parsed.algorithms,
            [-7, -35, -36, -257, -258, -259, -37, -38, -39, -8]
        );
        assert_eq!(parsed.timeout, Some(Duration::from_secs(300)));
        assert_eq!(
            parsed.exclude,
            [
                Descriptor {
                    id: vec![0xab, 0xcd, 0xef, 0x12, 0x34, 0x56, 0x78, 0x90],
                    transports: vec![Transport::Nfc, Transport::Usb],
                },
                Descriptor {
                    id: vec![0xff, 0xef],
                    transports: vec![],
                },
            ]
        );
        assert_eq!(parsed.user_verification, Requirement::Required);
        assert_eq!(parsed.resident_key, Requirement::Preferred);
        assert_eq!(parsed.attestation, Conveyance::None);
    }

    #[test]
    fn accepts_the_wrapped_credential_creation_shape() {
        let wrapped = json!({"publicKey": creation_fixture()});
        assert_eq!(
            Creation::parse(&wrapped).unwrap(),
            Creation::parse(&creation_fixture()).unwrap()
        );
    }

    #[test]
    fn fills_spec_defaults_for_missing_fields() {
        let parsed = Creation::parse(&json!({
            "rp": {"name": "Thelemail"},
            "user": {"name": "ada@thelemail.test", "displayName": "", "id": "AQ"},
            "challenge": "AAEC"
        }))
        .unwrap();
        assert_eq!(parsed.user_display_name, "ada@thelemail.test");
        assert_eq!(parsed.algorithms, [-7, -257]);
        assert_eq!(parsed.timeout, None);
        assert!(parsed.exclude.is_empty());
        assert_eq!(parsed.user_verification, Requirement::Preferred);
        assert_eq!(parsed.resident_key, Requirement::Discouraged);
        assert_eq!(parsed.attestation, Conveyance::None);
    }

    #[test]
    fn require_resident_key_implies_required() {
        let mut options = creation_fixture();
        options["authenticatorSelection"] = json!({"requireResidentKey": true});
        let parsed = Creation::parse(&options).unwrap();
        assert_eq!(parsed.resident_key, Requirement::Required);
        assert_eq!(parsed.user_verification, Requirement::Preferred);
    }

    #[test]
    fn tolerates_padded_base64url() {
        let mut options = creation_fixture();
        options["challenge"] = json!("Zm9vLWJhcl9iYXo-_w==");
        assert_eq!(
            Creation::parse(&options).unwrap().challenge,
            b"foo-bar_baz>\xff"
        );
    }

    #[test]
    fn rejects_standard_base64_alphabet() {
        let mut options = creation_fixture();
        options["challenge"] = json!("Zm9vLWJhcl9iYXo+/w");
        assert!(matches!(Creation::parse(&options), Err(Error::Platform(_))));
    }

    #[test]
    fn refuses_a_foreign_relying_party() {
        let mut options = creation_fixture();
        options["rp"]["id"] = json!("example.com");
        assert!(matches!(Creation::parse(&options), Err(Error::Platform(_))));

        for id in ["example.com", "evil.auth.thelemail.com", ""] {
            let request = json!({"challenge": "AA", "rpId": id});
            assert!(matches!(Request::parse(&request), Err(Error::Platform(_))));
        }
    }

    #[test]
    fn keeps_the_relying_party_it_was_given() {
        let request = json!({"challenge": "AA", "rpId": "auth.thelemail.com"});
        assert_eq!(Request::parse(&request).unwrap().rp, RelyingParty::Unlock);
        assert_eq!(
            Creation::parse(&creation_fixture()).unwrap().rp,
            RelyingParty::Account
        );
    }

    #[test]
    fn rejects_missing_challenge() {
        let mut options = creation_fixture();
        options.as_object_mut().unwrap().remove("challenge");
        assert!(matches!(Creation::parse(&options), Err(Error::Platform(_))));
    }

    #[test]
    fn parses_go_webauthn_request_options() {
        let parsed = Request::parse(&json!({
            "publicKey": {
                "challenge": "-_-_AQID",
                "timeout": 300000,
                "rpId": "thelemail.com",
                "allowCredentials": [
                    {"type": "public-key", "id": "q83vEjRWeJA", "transports": ["internal", "hybrid"]},
                    {"type": "public-key", "id": "AQID", "transports": ["usb"]}
                ],
                "userVerification": "required"
            }
        }))
        .unwrap();
        assert_eq!(parsed.challenge, [0xfb, 0xff, 0xbf, 0x01, 0x02, 0x03]);
        assert_eq!(parsed.timeout, Some(Duration::from_secs(300)));
        assert_eq!(parsed.user_verification, Requirement::Required);
        assert_eq!(
            parsed.allow,
            [
                Descriptor {
                    id: vec![0xab, 0xcd, 0xef, 0x12, 0x34, 0x56, 0x78, 0x90],
                    transports: vec![Transport::Hybrid, Transport::Internal],
                },
                Descriptor {
                    id: vec![1, 2, 3],
                    transports: vec![Transport::Usb],
                },
            ]
        );
    }

    #[test]
    fn request_defaults() {
        let parsed = Request::parse(&json!({"challenge": "AAEC"})).unwrap();
        assert_eq!(parsed.timeout, None);
        assert!(parsed.allow.is_empty());
        assert_eq!(parsed.user_verification, Requirement::Preferred);
    }

    #[test]
    fn builds_client_data_for_windows() {
        let bytes = client_data(Ceremony::Create, RelyingParty::Account, b"foo-bar_baz>\xff");
        assert_eq!(
            std::str::from_utf8(&bytes).unwrap(),
            r#"{"type":"webauthn.create","challenge":"Zm9vLWJhcl9iYXo-_w","origin":"https://thelemail.com","crossOrigin":false}"#
        );
        let parsed: Value = serde_json::from_slice(&client_data(
            Ceremony::Get,
            RelyingParty::Unlock,
            &[1, 2, 3],
        ))
        .unwrap();
        assert_eq!(parsed["type"], "webauthn.get");
        assert_eq!(parsed["challenge"], "AQID");
        assert_eq!(parsed["origin"], "https://auth.thelemail.com");
        assert_eq!(parsed["crossOrigin"], false);
    }
}
