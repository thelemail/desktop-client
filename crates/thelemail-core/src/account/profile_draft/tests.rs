use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use tokio::sync::oneshot;

use super::{ProfileBackend, ProfileDraft, SignatureAddress};
use crate::account::draft::{Backend, Draft, Job, SaveState, Server, Values};
use crate::api::ApiError;
use crate::api::me::{Me, UpdateMe};
use crate::compose::signature::{SignatureDoc, SignatureMode};
use crate::compose::signature_edit::{
    EditError, EditableSignature, EditableSignatures, Opened, Saved, SignatureDraft,
};

struct Settings;

impl Backend for Settings {
    fn server(&self, _account_id: &str) -> Server {
        Server::Loaded(Values::default())
    }

    fn load(&self, _account_id: &str) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    fn persist(&self, _account_id: &str, _job: Job) -> BoxFuture<'static, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
}

type Call = (SignatureAddress, SignatureDraft, bool);

#[derive(Default)]
struct Fake {
    updates: Mutex<Vec<UpdateMe>>,
    signatures: Mutex<Vec<Call>>,
    failures: Mutex<VecDeque<()>>,
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    hosted: Mutex<Option<String>>,
}

impl Fake {
    fn updates(&self) -> Vec<UpdateMe> {
        std::mem::take(&mut *self.updates.lock().unwrap())
    }

    fn signatures(&self) -> Vec<Call> {
        std::mem::take(&mut *self.signatures.lock().unwrap())
    }

    fn fail_next(&self) {
        self.failures.lock().unwrap().push_back(());
    }

    fn hold_next(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.gate.lock().unwrap() = Some(rx);
        tx
    }
}

impl ProfileBackend for Fake {
    fn update(
        &self,
        _account_id: &str,
        input: UpdateMe,
    ) -> BoxFuture<'static, Result<(), ApiError>> {
        self.updates.lock().unwrap().push(input);
        let failed = self.failures.lock().unwrap().pop_front().is_some();
        let gate = self.gate.lock().unwrap().take();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            if failed {
                Err(ApiError::Request)
            } else {
                Ok(())
            }
        })
    }

    fn save_signature(
        &self,
        _account_id: &str,
        address: SignatureAddress,
        draft: SignatureDraft,
        exists: bool,
    ) -> BoxFuture<'static, Result<Saved, EditError>> {
        self.signatures
            .lock()
            .unwrap()
            .push((address, draft.clone(), exists));
        let hosted = self.hosted.lock().unwrap().take();
        Box::pin(async move {
            if draft.body_html.is_empty() && exists {
                return Ok(Saved::Removed);
            }
            Ok(Saved::Stored {
                updated_at: "t2".into(),
                enabled: draft.enabled,
                append_on_reply: draft.append_on_reply,
                body_html: hosted.unwrap_or(draft.body_html),
                images: Vec::new(),
            })
        })
    }
}

fn me(name: &str, reply: Option<&str>) -> Me {
    serde_json::from_value(serde_json::json!({
        "accountId": "acc", "email": "orla@thelemail.test", "fullName": name,
        "status": "active", "createdAt": "t", "keyFingerprint": "ab", "keyVersion": 1,
        "defaultReplyAddressId": reply
    }))
    .unwrap()
}

fn stored(address: &str, body: &str) -> EditableSignature {
    EditableSignature {
        address_id: address.into(),
        opened: Opened::Doc(SignatureDoc {
            body_html: body.into(),
            source: body.into(),
            ..SignatureDoc::default()
        }),
        enabled: true,
        append_on_reply: false,
        updated_at: "t1".into(),
    }
}

fn address(id: &str) -> SignatureAddress {
    SignatureAddress {
        id: id.into(),
        alias_id: None,
    }
}

fn sig(body: &str) -> SignatureDraft {
    SignatureDraft {
        mode: SignatureMode::Rich,
        source: body.into(),
        body_html: body.into(),
        enabled: true,
        append_on_reply: true,
    }
}

async fn setup() -> (Arc<Fake>, Arc<Draft>, Arc<ProfileDraft>) {
    let fake = Arc::new(Fake::default());
    let draft = Draft::new("acc", Arc::new(Settings));
    draft.hydrate().await;
    let profile = ProfileDraft::new("acc", fake.clone(), &draft);
    profile.sync_me(&me("Orla Finch", Some("r1")));
    profile.sync_signatures(EditableSignatures {
        list: vec![stored("a1", "<p>Orla</p>")],
        images: Vec::new(),
    });
    (fake, draft, profile)
}

async fn wait(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

#[tokio::test(start_paused = true)]
async fn a_name_is_saved_trimmed_after_the_debounce() {
    let (fake, draft, profile) = setup().await;
    profile.set_name("  Orla Calloway ".into());
    assert_eq!(draft.state(), SaveState::Saving);
    wait(500).await;
    assert!(fake.updates().is_empty());
    wait(200).await;
    assert_eq!(
        fake.updates(),
        vec![UpdateMe {
            full_name: Some("Orla Calloway".into()),
            default_reply: None
        }]
    );
    assert_eq!(draft.state(), SaveState::Saved);
    assert_eq!(profile.name().as_deref(), Some("Orla Calloway"));
}

#[tokio::test(start_paused = true)]
async fn an_unchanged_name_sends_nothing() {
    let (fake, draft, profile) = setup().await;
    profile.set_name("Orla Finch ".into());
    wait(1000).await;
    assert!(fake.updates().is_empty());
    assert_eq!(draft.state(), SaveState::Idle);
}

#[tokio::test(start_paused = true)]
async fn clearing_the_reply_address_is_sent_as_a_clear() {
    let (fake, _draft, profile) = setup().await;
    profile.set_reply(None);
    wait(1000).await;
    assert_eq!(
        fake.updates(),
        vec![UpdateMe {
            full_name: None,
            default_reply: Some(None)
        }]
    );
    assert_eq!(profile.reply(), None);
}

#[tokio::test(start_paused = true)]
async fn each_address_keeps_its_own_signature() {
    let (fake, _draft, profile) = setup().await;
    profile.set_signature(address("a1"), sig("<p>Orla F</p>"));
    profile.set_signature(address("a2"), sig("<p>Team</p>"));
    wait(1000).await;
    let mut calls = fake.signatures();
    calls.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    assert_eq!(calls.len(), 2);
    assert_eq!((calls[0].0.id.as_str(), calls[0].2), ("a1", true));
    assert_eq!((calls[1].0.id.as_str(), calls[1].2), ("a2", false));
    let a2 = profile.signature("a2").unwrap();
    assert!(a2.stored && !a2.unsaved);
    assert_eq!(a2.draft.body_html, "<p>Team</p>");
    assert_eq!(profile.signature_version("a2").as_deref(), Some("t2"));
}

#[tokio::test(start_paused = true)]
async fn emptying_a_stored_signature_removes_it() {
    let (fake, _draft, profile) = setup().await;
    profile.set_signature(address("a1"), sig(""));
    wait(1000).await;
    assert_eq!(fake.signatures().len(), 1);
    let view = profile.signature("a1").unwrap();
    assert!(!view.stored);
    assert!(view.draft.enabled && view.draft.append_on_reply);
}

#[tokio::test(start_paused = true)]
async fn hosted_images_replace_the_saved_body() {
    let (fake, _draft, profile) = setup().await;
    *fake.hosted.lock().unwrap() =
        Some("<p><img data-thelemail-sig-image=\"k\" src=\"\"></p>".into());
    profile.set_signature(
        address("a1"),
        sig("<p><img src=\"data:image/png;base64,AA\"></p>"),
    );
    wait(1000).await;
    assert_eq!(
        profile.signature("a1").unwrap().draft.body_html,
        "<p><img data-thelemail-sig-image=\"k\" src=\"\"></p>"
    );
}

#[tokio::test(start_paused = true)]
async fn an_edit_during_a_save_is_kept_and_saved_next() {
    let (fake, draft, profile) = setup().await;
    let release = fake.hold_next();
    profile.set_name("Orla A".into());
    wait(700).await;
    profile.set_name("Orla B".into());
    release.send(()).unwrap();
    wait(50).await;
    assert_eq!(profile.name().as_deref(), Some("Orla B"));
    wait(1000).await;
    let names: Vec<_> = fake
        .updates()
        .into_iter()
        .filter_map(|u| u.full_name)
        .collect();
    assert_eq!(names, vec!["Orla A".to_owned(), "Orla B".to_owned()]);
    assert_eq!(draft.state(), SaveState::Saved);
}

#[tokio::test(start_paused = true)]
async fn a_failed_save_retries_with_backoff() {
    let (fake, draft, profile) = setup().await;
    fake.fail_next();
    profile.set_name("Orla C".into());
    wait(700).await;
    assert_eq!(fake.updates().len(), 1);
    assert_eq!(draft.state(), SaveState::Error);
    assert_eq!(profile.name().as_deref(), Some("Orla C"));
    wait(2100).await;
    assert_eq!(fake.updates().len(), 1);
    assert_eq!(draft.state(), SaveState::Saved);
}

#[tokio::test(start_paused = true)]
async fn leaving_the_section_flushes_pending_edits() {
    let (fake, draft, profile) = setup().await;
    profile.set_signature(address("a1"), sig("<p>Now</p>"));
    draft.flush_pending();
    wait(10).await;
    assert_eq!(fake.signatures().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_locked_signature_ignores_edits() {
    let (fake, _draft, profile) = setup().await;
    profile.sync_signatures(EditableSignatures {
        list: vec![EditableSignature {
            opened: Opened::Locked,
            ..stored("a1", "")
        }],
        images: Vec::new(),
    });
    profile.set_signature(address("a1"), sig("<p>x</p>"));
    wait(1000).await;
    assert!(fake.signatures().is_empty());
    assert!(profile.signature("a1").unwrap().locked);
}

#[tokio::test(start_paused = true)]
async fn syncing_the_same_profile_does_not_notify() {
    let (_, _, profile) = setup().await;
    let mut changes = profile.subscribe();
    changes.mark_unchanged();
    profile.sync_me(&me("Orla Finch", Some("r1")));
    assert!(!changes.has_changed().unwrap());
    profile.sync_me(&me("Orla Calloway", Some("r1")));
    assert!(changes.has_changed().unwrap());
}

#[tokio::test(start_paused = true)]
async fn resending_the_stored_signature_sends_nothing() {
    let (fake, draft, profile) = setup().await;
    let stored = profile.signature("a1").unwrap().draft;
    profile.set_signature(address("a1"), sig("<p>Other</p>"));
    profile.set_signature(address("a1"), stored);
    wait(1000).await;
    assert!(fake.signatures().is_empty());
    assert!(!profile.signature("a1").unwrap().unsaved);
    assert_ne!(draft.state(), SaveState::Error);
}
