use serde_json::{Map, Value, json};

use crate::options::{Transport, encode};
use crate::{Registered, Secret};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsedAttachment {
    Platform,
    CrossPlatform,
}

impl UsedAttachment {
    fn as_str(self) -> &'static str {
        match self {
            Self::Platform => "platform",
            Self::CrossPlatform => "cross-platform",
        }
    }
}

#[derive(Debug, Default)]
pub struct Prf {
    pub refused: bool,
    pub secret: Option<Secret>,
}

#[derive(Debug)]
pub struct Registration {
    pub credential_id: Vec<u8>,
    pub client_data_json: Vec<u8>,
    pub attestation_object: Vec<u8>,
    pub transports: Vec<Transport>,
    pub attachment: Option<UsedAttachment>,
    pub prf: Prf,
}

#[derive(Debug)]
pub struct Assertion {
    pub credential_id: Vec<u8>,
    pub client_data_json: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    pub signature: Vec<u8>,
    pub user_handle: Option<Vec<u8>>,
    pub attachment: Option<UsedAttachment>,
    pub secret: Option<Secret>,
}

fn credential(
    id: &[u8],
    response: Map<String, Value>,
    attachment: Option<UsedAttachment>,
) -> Value {
    let id = encode(id);
    let mut out = Map::new();
    out.insert("id".into(), Value::String(id.clone()));
    out.insert("rawId".into(), Value::String(id));
    out.insert("type".into(), Value::String("public-key".into()));
    out.insert("response".into(), Value::Object(response));
    if let Some(attachment) = attachment {
        out.insert(
            "authenticatorAttachment".into(),
            Value::String(attachment.as_str().into()),
        );
    }
    out.insert("clientExtensionResults".into(), json!({}));
    Value::Object(out)
}

impl Registration {
    pub fn to_json(&self) -> Value {
        let mut transports = self.transports.clone();
        transports.sort();
        transports.dedup();
        let mut response = Map::new();
        response.insert(
            "clientDataJSON".into(),
            Value::String(encode(&self.client_data_json)),
        );
        response.insert(
            "attestationObject".into(),
            Value::String(encode(&self.attestation_object)),
        );
        response.insert(
            "transports".into(),
            Value::Array(
                transports
                    .iter()
                    .map(|t| Value::String(t.as_str().into()))
                    .collect(),
            ),
        );
        credential(&self.credential_id, response, self.attachment)
    }

    pub fn into_registered(self) -> Registered {
        Registered {
            credential: self.to_json(),
            refused: self.prf.refused,
            secret: self.prf.secret,
        }
    }
}

impl Assertion {
    pub fn to_json(&self) -> Value {
        let mut response = Map::new();
        response.insert(
            "clientDataJSON".into(),
            Value::String(encode(&self.client_data_json)),
        );
        response.insert(
            "authenticatorData".into(),
            Value::String(encode(&self.authenticator_data)),
        );
        response.insert("signature".into(), Value::String(encode(&self.signature)));
        if let Some(handle) = self.user_handle.as_deref().filter(|h| !h.is_empty()) {
            response.insert("userHandle".into(), Value::String(encode(handle)));
        }
        credential(&self.credential_id, response, self.attachment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::{Ceremony, RelyingParty, client_data, decode};

    #[test]
    fn registration_matches_simplewebauthn_shape() {
        let registration = Registration {
            credential_id: vec![0xfb, 0xff, 0x01],
            client_data_json: client_data(Ceremony::Create, RelyingParty::Account, &[0xff, 0xee]),
            attestation_object: vec![0xa3, 0x63, 0x66, 0x6d, 0x74],
            transports: vec![Transport::Usb, Transport::Nfc, Transport::Usb],
            attachment: Some(UsedAttachment::CrossPlatform),
            prf: Prf::default(),
        };
        let out = registration.to_json();
        assert_eq!(
            out,
            json!({
                "id": "-_8B",
                "rawId": "-_8B",
                "type": "public-key",
                "response": {
                    "clientDataJSON": encode(&registration.client_data_json),
                    "attestationObject": "o2NmbXQ",
                    "transports": ["nfc", "usb"]
                },
                "authenticatorAttachment": "cross-platform",
                "clientExtensionResults": {}
            })
        );
        let client = decode(
            "clientDataJSON",
            out["response"]["clientDataJSON"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(client, registration.client_data_json);
        assert!(!out.to_string().contains('='));
    }

    #[test]
    fn the_secret_stays_out_of_what_the_server_gets() {
        let registration = Registration {
            credential_id: vec![1],
            client_data_json: vec![2],
            attestation_object: vec![3],
            transports: vec![],
            attachment: None,
            prf: Prf {
                refused: false,
                secret: Secret::new(vec![0xaa; 32]),
            },
        };
        assert!(!format!("{registration:?}").contains("170"));
        let registered = registration.into_registered();
        assert_eq!(registered.credential["clientExtensionResults"], json!({}));
        assert!(
            !registered
                .credential
                .to_string()
                .contains(&encode(&[0xaa; 32]))
        );
        assert_eq!(registered.secret.unwrap().expose(), &[0xaa; 32]);
    }

    #[test]
    fn a_secret_of_another_length_is_dropped() {
        assert!(Secret::new(vec![0xaa; 16]).is_none());
        assert!(Secret::new(Vec::new()).is_none());
    }

    #[test]
    fn registration_without_attachment_omits_it() {
        let out = Registration {
            credential_id: vec![1],
            client_data_json: vec![2],
            attestation_object: vec![3],
            transports: vec![],
            attachment: None,
            prf: Prf::default(),
        }
        .to_json();
        assert!(out.get("authenticatorAttachment").is_none());
        assert_eq!(out["response"]["transports"], json!([]));
    }

    #[test]
    fn assertion_matches_simplewebauthn_shape() {
        let assertion = Assertion {
            credential_id: vec![0xab, 0xcd, 0xef, 0x12, 0x34, 0x56, 0x78, 0x90],
            client_data_json: b"{}".to_vec(),
            authenticator_data: vec![0x49, 0x96, 0x0d, 0xe5],
            signature: vec![0x30, 0x45, 0x02],
            user_handle: Some(vec![0x01, 0x93]),
            attachment: Some(UsedAttachment::Platform),
            secret: Secret::new(vec![0xaa; 32]),
        };
        assert_eq!(
            assertion.to_json(),
            json!({
                "id": "q83vEjRWeJA",
                "rawId": "q83vEjRWeJA",
                "type": "public-key",
                "response": {
                    "clientDataJSON": "e30",
                    "authenticatorData": "SZYN5Q",
                    "signature": "MEUC",
                    "userHandle": "AZM"
                },
                "authenticatorAttachment": "platform",
                "clientExtensionResults": {}
            })
        );
    }

    #[test]
    fn assertion_drops_empty_user_handle() {
        let mut assertion = Assertion {
            credential_id: vec![1],
            client_data_json: vec![2],
            authenticator_data: vec![3],
            signature: vec![4],
            user_handle: Some(vec![]),
            attachment: None,
            secret: None,
        };
        assert!(assertion.to_json()["response"].get("userHandle").is_none());
        assertion.user_handle = None;
        assert!(assertion.to_json()["response"].get("userHandle").is_none());
    }
}
