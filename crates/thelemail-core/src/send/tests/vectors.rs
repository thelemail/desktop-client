use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;
use thelemail_i18n::m;
use thelemail_mime::Party;

use crate::account::settings::Composing;
use crate::directory::tests::{rig, unlock};
use crate::send::block::{
    AttachmentStatus, SendBlock, TrackedAttachment, attachment_status_text, dock_attention,
    has_failed_attachment, send_block,
};
use crate::send::external::{KeyedRecipient, encryption_groups, resolve_external_keys};
use crate::send::guards::{SendGuard, pending_send_guards};
use crate::stub::json as reply;
use crate::trust::enc::{Approved, EncStatus};

const VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/send/external.json"
);

#[derive(Deserialize)]
struct WebParty {
    display: String,
    address: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebKeyed {
    address: String,
    armored_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebGroup {
    addresses: Vec<String>,
    armored_keys: Vec<String>,
}

#[derive(Deserialize)]
struct GroupCase {
    keyed: Vec<WebKeyed>,
    visible: Vec<WebParty>,
    groups: Vec<WebGroup>,
}

#[derive(Deserialize)]
struct Answer {
    status: u16,
    body: Value,
}

#[derive(Deserialize)]
struct ResolveCase {
    recipients: Vec<String>,
    approved: Option<HashMap<String, Approved>>,
    keyed: Option<Vec<String>>,
    keyless: Option<Vec<String>>,
    error: Option<String>,
    address: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    confirm_external: bool,
    confirm_subject: bool,
    confirm_unencrypted: bool,
}

#[derive(Deserialize)]
struct GuardCase {
    settings: Settings,
    statuses: Vec<Option<EncStatus>>,
    subject: Option<String>,
    guards: Vec<SendGuard>,
}

#[derive(Deserialize)]
struct WebAttachment {
    id: String,
    name: String,
    status: AttachmentStatus,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlockCase {
    no_sender: bool,
    revoked_from: Option<String>,
    attachments: Vec<WebAttachment>,
    block: Option<Value>,
    dock: Option<String>,
    status_text: Option<String>,
    failed: bool,
}

#[derive(Deserialize)]
struct Vectors {
    groups: Vec<GroupCase>,
    answers: HashMap<String, Answer>,
    resolved: Vec<ResolveCase>,
    guards: Vec<GuardCase>,
    blocks: Vec<BlockCase>,
}

fn vectors() -> Vectors {
    serde_json::from_str(&std::fs::read_to_string(VECTORS).expect("vectors")).expect("json")
}

#[test]
fn encryption_groups_match_the_web_client() {
    for case in vectors().groups {
        let keyed: Vec<KeyedRecipient> = case
            .keyed
            .iter()
            .map(|k| KeyedRecipient {
                address: k.address.clone(),
                display: String::new(),
                armored_key: k.armored_key.clone(),
                fingerprint: String::new(),
            })
            .collect();
        let visible: Vec<Party> = case
            .visible
            .iter()
            .map(|p| Party::new(p.display.clone(), &p.address))
            .collect();
        let got = encryption_groups(&keyed, &visible);
        let got: Vec<(Vec<String>, Vec<String>)> = got
            .into_iter()
            .map(|g| (g.addresses, g.armored_keys))
            .collect();
        let want: Vec<(Vec<String>, Vec<String>)> = case
            .groups
            .into_iter()
            .map(|g| (g.addresses, g.armored_keys))
            .collect();
        assert_eq!(got, want);
    }
}

#[tokio::test]
async fn external_key_resolution_matches_the_web_client() {
    let v = vectors();
    let answers: HashMap<String, (u16, String)> = v
        .answers
        .into_iter()
        .map(|(k, a)| (k, (a.status, a.body.to_string())))
        .collect();
    let (_stub, core, account) = rig(move |seen, _| {
        let email = serde_json::from_str::<Value>(&seen.body).unwrap()["email"]
            .as_str()
            .unwrap()
            .to_owned();
        let (status, body) = &answers[&email];
        let line = match status {
            200 => "200 OK",
            400 => "400 Bad Request",
            404 => "404 Not Found",
            429 => "429 Too Many Requests",
            _ => "500 Internal Server Error",
        };
        reply(line, if body == "null" { "{}" } else { body })
    })
    .await;
    unlock(&core, &account);
    for case in v.resolved {
        let recipients: Vec<Party> = case.recipients.iter().map(|a| Party::new("", a)).collect();
        let got = resolve_external_keys(&core, &account, &recipients, case.approved.as_ref()).await;
        match (&case.error, got) {
            (None, Ok(out)) => {
                let keyed: Vec<String> = out.keyed.into_iter().map(|k| k.address).collect();
                let keyless: Vec<String> = out.keyless.into_iter().map(|p| p.address).collect();
                assert_eq!(Some(keyed), case.keyed, "{:?}", case.recipients);
                assert_eq!(Some(keyless), case.keyless, "{:?}", case.recipients);
            }
            (Some(code), Err(err)) => {
                assert_eq!(err.code(), code, "{:?}", case.recipients);
                let address = match &err {
                    crate::send::SendError::EncryptionDowngrade { address } => {
                        Some(address.clone())
                    }
                    crate::send::SendError::ExternalKeyChange(block) => {
                        Some(block.address().to_owned())
                    }
                    _ => None,
                };
                assert_eq!(address, case.address, "{:?}", case.recipients);
            }
            (want, got) => panic!("{:?}: wanted {want:?}, got {got:?}", case.recipients),
        }
    }
}

#[test]
fn send_guards_match_the_web_client() {
    for case in vectors().guards {
        let settings = Composing {
            confirm_external: case.settings.confirm_external,
            confirm_subject: case.settings.confirm_subject,
            confirm_unencrypted: case.settings.confirm_unencrypted,
            ..Composing::default()
        };
        assert_eq!(
            pending_send_guards(&settings, &case.statuses, case.subject.as_deref()),
            case.guards,
            "{:?} {:?}",
            case.statuses,
            case.subject
        );
    }
}

#[test]
fn send_blocks_match_the_web_client() {
    for case in vectors().blocks {
        let tracked: Vec<TrackedAttachment> = case
            .attachments
            .iter()
            .map(|a| TrackedAttachment {
                id: a.id.clone(),
                name: a.name.clone(),
                status: a.status,
            })
            .collect();
        let block = send_block(case.no_sender, case.revoked_from.as_deref(), &tracked);
        let want = case.block.as_ref().map(|b| {
            let s = |k: &str| b[k].as_str().unwrap_or_default().to_owned();
            match b["kind"].as_str().unwrap() {
                "no-sender" => SendBlock::NoSender,
                "from" => SendBlock::From {
                    address: s("address"),
                },
                "attachment-failed" => SendBlock::AttachmentFailed {
                    id: s("id"),
                    name: s("name"),
                },
                _ => SendBlock::AttachmentPending {
                    id: s("id"),
                    name: s("name"),
                },
            }
        });
        assert_eq!(block, want);
        let dock = dock_attention(block.as_ref());
        let want_dock = case.dock.as_deref().map(|k| match k {
            "mail_compose_dock_from" => m::mail_compose_dock_from(),
            _ => m::mail_compose_dock_att_failed(),
        });
        assert_eq!(dock, want_dock);
        let status = attachment_status_text(&tracked);
        let want_status = case.status_text.as_deref().map(|k| {
            if k == "mail_compose_status_att_failed" {
                let name = &tracked
                    .iter()
                    .find(|a| {
                        matches!(
                            a.status,
                            AttachmentStatus::Error | AttachmentStatus::Cancelled
                        )
                    })
                    .unwrap()
                    .name;
                m::mail_compose_status_att_failed(name)
            } else {
                let pending = tracked
                    .iter()
                    .filter(|a| {
                        matches!(
                            a.status,
                            AttachmentStatus::Queued
                                | AttachmentStatus::Encrypting
                                | AttachmentStatus::Uploading
                        )
                    })
                    .count() as u64;
                m::mail_compose_status_att_pending(pending)
            }
        });
        assert_eq!(status, want_status);
        assert_eq!(has_failed_attachment(&tracked), case.failed);
    }
}
