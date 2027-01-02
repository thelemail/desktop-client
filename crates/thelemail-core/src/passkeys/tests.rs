use std::collections::VecDeque;

use sha2::{Digest as _, Sha256};

use super::*;
use crate::migration_server::{Behaviour, opened};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    Answer,
    NoSecret,
    Refuse,
    Cancel,
    WrongSecret,
}

pub(crate) struct Key {
    account_id: String,
    script: Mutex<VecDeque<Act>>,
    seen: Mutex<Vec<(Value, Option<SecretInput>)>>,
}

impl Key {
    pub(crate) fn new(account_id: &str) -> Self {
        Self {
            account_id: account_id.to_owned(),
            script: Mutex::default(),
            seen: Mutex::default(),
        }
    }

    pub(crate) fn acts(self, script: &[Act]) -> Self {
        *self.script.lock().unwrap() = script.iter().copied().collect();
        self
    }

    pub(crate) fn prompts(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    pub(crate) fn inputs(&self) -> Vec<Option<SecretInput>> {
        self.seen.lock().unwrap().iter().map(|(_, i)| *i).collect()
    }

    fn act(&self, options: &Value, input: Option<SecretInput>) -> Result<Act, Error> {
        self.seen.lock().unwrap().push((options.clone(), input));
        match self.script.lock().unwrap().pop_front() {
            Some(Act::Cancel) => Err(Error::Cancelled),
            other => Ok(other.unwrap_or(Act::Answer)),
        }
    }

    fn secret(act: Act, input: Option<SecretInput>) -> Option<Secret> {
        let input = input?;
        match act {
            Act::NoSecret | Act::Refuse => None,
            Act::WrongSecret => Secret::new(vec![0xee; 32]),
            _ => Secret::new(Sha256::digest([b"device".as_slice(), &input].concat()).to_vec()),
        }
    }
}

const RAW_ID: &[u8] = b"passkey-1";

impl Authenticator for Key {
    fn create<'a>(
        &'a self,
        options: &'a Value,
        input: SecretInput,
    ) -> BoxFuture<'a, Result<Registered, Error>> {
        Box::pin(async move {
            let act = self.act(options, Some(input))?;
            Ok(Registered {
                credential: json!({"id": URL_SAFE_NO_PAD.encode(RAW_ID), "type": "public-key"}),
                refused: act == Act::Refuse,
                secret: Self::secret(act, Some(input)),
            })
        })
    }

    fn get<'a>(
        &'a self,
        options: &'a Value,
        input: Option<SecretInput>,
    ) -> BoxFuture<'a, Result<Asserted, Error>> {
        Box::pin(async move {
            let act = self.act(options, input)?;
            let account = uuid::Uuid::parse_str(&self.account_id).unwrap();
            Ok(Asserted {
                credential: json!({
                    "id": URL_SAFE_NO_PAD.encode(RAW_ID), "type": "public-key",
                    "response": {"userHandle": URL_SAFE_NO_PAD.encode(account.as_bytes())},
                }),
                secret: Self::secret(act, input),
            })
        })
    }
}

fn identity(id: &[u8], input: u8) -> PasskeyIdentity {
    let b64 = base64::engine::general_purpose::STANDARD;
    PasskeyIdentity {
        rp_id: "auth.thelemail.com".to_owned(),
        webauthn_credential_id: b64.encode(id),
        prf_input: b64.encode([input; 32]),
        public_key_hash: None,
    }
}

#[test]
fn the_last_used_passkey_comes_first_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("passkeys.json");
    let known = Known::load(path.clone());
    known.remember("a", &identity(b"one", 1));
    known.remember("b", &identity(b"two", 2));
    assert_eq!(known.latest(None), Some([2; 32]));
    assert_eq!(known.latest(Some("a")), Some([1; 32]));
    assert_eq!(known.latest(Some("c")), None);
    known.remember("a", &identity(b"one", 1));
    let known = Known::load(path);
    assert_eq!(known.latest(None), Some([1; 32]));
    known.forget("a");
    assert_eq!(known.latest(None), Some([2; 32]));
    known.drop_credential(&URL_SAFE_NO_PAD.encode(b"two"));
    assert_eq!(known.latest(None), None);
}

#[tokio::test]
async fn a_passkey_confirms_the_session_without_an_unlock_secret() {
    let o = opened(Behaviour::default()).await;
    let key = Key::new(&o.account_id);
    step_up(&o.core, &o.account_id, &key)
        .await
        .expect("stepped up");
    assert_eq!(key.inputs(), [None]);
    let sent = crate::signin::tests::last(&o.stub, "/v1/auth/step-up/opaque/confirm");
    let sent = crate::signin::tests::body(&sent);
    assert_eq!(sent["passkey"]["challengeId"], "p1");
    assert!(sent.get("ke3").is_none());
    let cancelled = Key::new(&o.account_id).acts(&[Act::Cancel]);
    assert_eq!(
        step_up(&o.core, &o.account_id, &cancelled).await,
        Err(PasskeyStepUpError::Prompt(Error::Cancelled))
    );
}
