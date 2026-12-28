use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;
use thelemail_api::{ApiConfig, Net};
use thelemail_core::policy::{Keeper, Kept, Policy, Standing, Trouble};
use thelemail_trust::policy::{Level, Marks};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const PREFIX: &str = "/v1/crypto/policy/files/";

fn vectors() -> Value {
    let out = std::process::Command::new(std::env::var("GO").unwrap_or_else(|_| "go".into()))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../trust"))
        .args(["list", "-m", "-f", "{{.Dir}}", "github.com/thelemail/trust"])
        .output()
        .expect("go list");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dir = String::from_utf8(out.stdout).expect("utf-8");
    let path = std::path::Path::new(dir.trim()).join("interop/vectors/policy.json");
    serde_json::from_slice(&std::fs::read(path).expect("vectors")).expect("json")
}

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<Option<Kept>>>);

impl Keeper for Memory {
    fn load(&self) -> Result<Option<Kept>, String> {
        Ok(self.0.lock().expect("kept").clone())
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        *self.0.lock().expect("kept") = Some(kept.clone());
        Ok(())
    }
}

type Files = Arc<Mutex<Option<HashMap<String, Vec<u8>>>>>;

async fn serve(files: Files) -> Net {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let base = format!("http://{}/", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = vec![0; 8192];
            let read = socket.read(&mut request).await.unwrap_or_default();
            let line = String::from_utf8_lossy(&request[..read]).into_owned();
            let path = line.split(' ').nth(1).unwrap_or_default();
            let name = path.strip_prefix(PREFIX).expect("a policy path").to_owned();
            let (status, body) = match files.lock().expect("files").as_ref() {
                None => ("502 Bad Gateway", Vec::new()),
                Some(held) => match held.get(&name) {
                    Some(body) => ("200 OK", body.clone()),
                    None => ("404 Not Found", Vec::new()),
                },
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(&body).await;
            let _ = socket.shutdown().await;
        }
    });
    Net::new(ApiConfig {
        api_base: base.parse().expect("base"),
        submission_base: base.parse().expect("base"),
        web_origin: "http://127.0.0.1".to_owned(),
        log_base: base.parse().expect("base"),
    })
    .expect("net")
}

struct Rig {
    vectors: Value,
    files: Files,
    net: Net,
}

impl Rig {
    async fn new() -> Self {
        let files = Files::default();
        Self {
            vectors: vectors(),
            net: serve(files.clone()).await,
            files,
        }
    }

    fn publish(&self, set: &str) {
        let files = self.vectors["files"][set].as_object().expect("files");
        *self.files.lock().expect("files") = Some(
            files
                .iter()
                .map(|(name, body)| {
                    let body = STANDARD.decode(body.as_str().expect("body")).expect("body");
                    (name.clone(), body)
                })
                .collect(),
        );
    }

    fn open(&self, file: &std::path::Path, anchor: &str, keeper: &Memory, now_unix: i64) -> Policy {
        let anchor = self.vectors["anchors"][anchor].clone();
        assert!(anchor.is_object());
        Policy::new(
            file.to_path_buf(),
            Some(anchor),
            Box::new(keeper.clone()),
            now_unix,
        )
    }
}

fn level(name: &str) -> Level {
    serde_json::from_value(name.into()).expect("level")
}

async fn shared_updates(rig: &Rig) {
    let cases = rig.vectors["updates"].as_array().expect("updates");
    assert!(cases.len() >= 30);
    for case in cases {
        let name = case["name"].as_str().expect("name");
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("policy.json");
        let keeper = Memory::default();
        for (i, step) in case["steps"].as_array().expect("steps").iter().enumerate() {
            let at = format!("{name}, step {i}");
            let now = step["nowUnix"].as_i64().expect("now");
            let anchor = step["anchor"].as_str().expect("anchor");
            let domain = rig.vectors["anchors"][anchor]["domain"]
                .as_str()
                .expect("domain");
            let expect = step["expect"].as_str().expect("expect");
            rig.publish(step["files"].as_str().expect("files"));
            if step["lost"].as_bool().unwrap_or_default() {
                std::fs::remove_file(&file).expect("lost state");
            }
            let policy = rig.open(&file, anchor, &keeper, now);
            if expect == "policy_trust_reset_required" {
                assert_eq!(policy.standing(), Standing::NeedsReset, "{at}");
                policy.refresh(&rig.net).await.expect("nothing to refresh");
                assert_eq!(policy.standing(), Standing::NeedsReset, "{at}");
                continue;
            }
            if step["reset"].as_bool().unwrap_or_default() {
                assert_eq!(policy.standing(), Standing::NeedsReset, "{at}");
                policy.accept_reset();
            }
            match policy.refresh(&rig.net).await {
                Ok(()) => assert_eq!(expect, "", "{at}"),
                Err(Trouble::Failed(err)) => {
                    assert!(
                        !expect.is_empty() && err.starts_with(expect),
                        "{at}: {err}, want {expect:?}"
                    );
                }
                Err(Trouble::Offline) => panic!("{at}: offline"),
            }
            if step["marks"].is_object() {
                let want: Marks = serde_json::from_value(step["marks"].clone()).expect("marks");
                let kept = keeper.load().expect("kept");
                assert!(kept.as_ref().is_none_or(|k| k.domain == *domain), "{at}");
                assert_eq!(kept.map(|k| k.marks).unwrap_or_default(), want, "{at}");
            }
            for later in step["levels"].as_array().into_iter().flatten() {
                let now = later["nowUnix"].as_i64().expect("now");
                let policy = rig.open(&file, anchor, &keeper, now);
                assert_eq!(
                    policy.standing(),
                    Standing::At(level(later["level"].as_str().expect("level"))),
                    "{at} at {now}"
                );
            }
        }
    }
}

async fn offline_is_not_a_missing_file(rig: &Rig) {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("policy.json");
    let keeper = Memory::default();
    let step = &rig.vectors["updates"][0]["steps"][0];
    let (anchor, now) = (
        step["anchor"].as_str().expect("anchor"),
        step["nowUnix"].as_i64().expect("now"),
    );
    let policy = rig.open(&file, anchor, &keeper, now);
    *rig.files.lock().expect("files") = None;
    assert_eq!(policy.refresh(&rig.net).await, Err(Trouble::Offline));
    assert_eq!(policy.standing(), Standing::At(Level::Missing));
    assert!(!policy.standing().sends_allowed());

    rig.publish(step["files"].as_str().expect("files"));
    policy.refresh(&rig.net).await.expect("online again");
    assert!(policy.standing().key_changes_allowed());

    *rig.files.lock().expect("files") = None;
    let days = |n: i64| now + n * 24 * 60 * 60;
    let policy = rig.open(&file, anchor, &keeper, days(2));
    assert_eq!(policy.refresh(&rig.net).await, Err(Trouble::Offline));
    assert_eq!(policy.standing(), Standing::At(Level::KeysPaused));
    assert!(policy.standing().sends_allowed());
    let policy = rig.open(&file, anchor, &keeper, days(8));
    assert_eq!(policy.standing(), Standing::At(Level::SendsPaused));

    std::fs::write(&file, b"{\"domain\":").expect("damage");
    let policy = rig.open(&file, anchor, &keeper, now);
    assert_eq!(policy.standing(), Standing::At(Level::Missing));
    rig.publish(step["files"].as_str().expect("files"));
    policy.refresh(&rig.net).await.expect("refetched");
    assert_eq!(policy.standing(), Standing::At(Level::Current));
}

#[tokio::test]
async fn the_shared_policy_vectors_hold() {
    let rig = Rig::new().await;
    shared_updates(&rig).await;
    offline_is_not_a_missing_file(&rig).await;
}
