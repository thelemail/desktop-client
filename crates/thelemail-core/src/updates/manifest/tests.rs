use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

use super::*;

#[derive(Clone)]
enum Reply {
    Body(u16, Vec<u8>),
    Streamed(Vec<u8>),
    Redirect(String),
}

type Routes = Arc<Mutex<HashMap<String, Reply>>>;

struct Server {
    base: String,
    port: u16,
    routes: Routes,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let routes: Routes = Arc::default();
        let served = routes.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request_line = String::new();
                let _ = reader.read_line(&mut request_line);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let path = request_line.split(' ').nth(1).unwrap_or("/").to_owned();
                let reply = served
                    .lock()
                    .expect("routes")
                    .get(&path)
                    .cloned()
                    .unwrap_or(Reply::Body(404, b"not found".to_vec()));
                let _ = match reply {
                    Reply::Body(status, body) => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        stream.write_all(&body)
                    }
                    Reply::Streamed(body) => {
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                        stream.write_all(&body)
                    }
                    Reply::Redirect(location) => write!(
                        stream,
                        "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    ),
                };
            }
        });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            port,
            routes,
        }
    }

    fn route(&self, path: &str, reply: Reply) {
        self.routes
            .lock()
            .expect("routes")
            .insert(path.to_owned(), reply);
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn endpoint(&self, key: &Key) -> Endpoint {
        Endpoint::local(
            Url::parse(&self.url("/latest.json")).expect("url"),
            &["127.0.0.1"],
            &key.pubkey,
        )
    }
}

struct Key {
    pubkey: String,
    secret: minisign::SecretKey,
}

fn new_key() -> Key {
    let pair = minisign::KeyPair::generate_unencrypted_keypair().expect("keypair");
    Key {
        pubkey: STANDARD.encode(pair.pk.to_box().expect("pk box").into_string()),
        secret: pair.sk,
    }
}

fn sign(key: &Key, bytes: &[u8], comment: &str) -> String {
    minisign::sign(None, &key.secret, bytes, Some(comment), None)
        .expect("sign")
        .into_string()
}

fn artefact_signature(key: &Key, bytes: &[u8]) -> String {
    STANDARD.encode(sign(key, bytes, "timestamp:1795000000\tfile:artefact"))
}

struct Release {
    body: Vec<u8>,
    minisig: String,
}

fn release(server: &Server, key: &Key, version: &str, date: &str, artefact: &[u8]) -> Release {
    let entry = serde_json::json!({
        "signature": artefact_signature(key, artefact),
        "url": server.url("/artefact.tar.gz"),
        "sha256": hex::encode(Sha256::digest(artefact)),
        "size": artefact.len()
    });
    let body = serde_json::to_vec(&serde_json::json!({
        "version": version,
        "notes": "<b>Thelemail</b> [link](https://example.com)",
        "pub_date": date,
        "channel": "stable",
        "platforms": {
            "darwin-aarch64": entry,
            "darwin-x86_64": entry,
            "windows-x86_64": entry
        }
    }))
    .expect("json");
    let minisig = sign(key, &body, &release::trusted_comment(version, date));
    Release { body, minisig }
}

fn publish(server: &Server, release: &Release) {
    server.route("/latest.json", Reply::Body(200, release.body.clone()));
    server.route(
        "/latest.json.minisig",
        Reply::Body(200, release.minisig.clone().into_bytes()),
    );
}

#[derive(Default)]
struct Memory {
    accepted: Mutex<Option<Accepted>>,
    broken: bool,
}

impl Memory {
    fn holding(version: &str, pub_date: &str) -> Self {
        Self {
            accepted: Mutex::new(Some(Accepted {
                version: version.to_owned(),
                pub_date: pub_date.to_owned(),
            })),
            broken: false,
        }
    }

    fn current(&self) -> Option<Accepted> {
        self.accepted.lock().expect("memory").clone()
    }
}

impl AcceptedStore for Memory {
    fn load(&self) -> Result<Option<Accepted>, String> {
        if self.broken {
            return Err("keychain locked".to_owned());
        }
        Ok(self.current())
    }

    fn save(&self, accepted: &Accepted) -> Result<(), String> {
        *self.accepted.lock().expect("memory") = Some(accepted.clone());
        Ok(())
    }
}

const ARTEFACT: &[u8] = b"universal tarball bytes";
const DATE: &str = "2026-12-01T10:00:00Z";

#[tokio::test]
async fn a_signed_manifest_is_accepted_and_recorded() {
    let server = Server::start();
    let key = new_key();
    publish(&server, &release(&server, &key, "0.25.0", DATE, ARTEFACT));
    let endpoint = server.endpoint(&key);
    let store = Memory::default();
    let verified = endpoint
        .fetch(&endpoint.client().expect("client"), &store)
        .await
        .expect("accepted");
    assert_eq!(verified.manifest.version, "0.25.0");
    assert_eq!(
        verified.manifest.notes.as_deref(),
        Some("<b>Thelemail</b> [link](https://example.com)"),
        "notes stay the literal text the release carried"
    );
    assert_eq!(
        store.current(),
        Some(Accepted {
            version: "0.25.0".to_owned(),
            pub_date: DATE.to_owned()
        })
    );
}

#[tokio::test]
async fn a_manifest_without_a_signature_file_is_refused_as_unsigned() {
    let server = Server::start();
    let key = new_key();
    let release = release(&server, &key, "0.25.0", DATE, ARTEFACT);
    server.route("/latest.json", Reply::Body(200, release.body));
    let endpoint = server.endpoint(&key);
    let store = Memory::default();
    let refused = endpoint
        .fetch(&endpoint.client().expect("client"), &store)
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::Integrity("unsigned"));
    assert!(refused.reached_host());
    assert_eq!(store.current(), None);
}

#[tokio::test]
async fn a_manifest_signed_by_another_key_is_refused() {
    let server = Server::start();
    let key = new_key();
    let other = new_key();
    publish(&server, &release(&server, &other, "0.25.0", DATE, ARTEFACT));
    let endpoint = server.endpoint(&key);
    let refused = endpoint
        .fetch(&endpoint.client().expect("client"), &Memory::default())
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::Integrity("signature"));
}

#[tokio::test]
async fn a_comment_that_disagrees_with_the_body_is_refused() {
    let server = Server::start();
    let key = new_key();
    let mut release = release(&server, &key, "0.25.0", DATE, ARTEFACT);
    release.minisig = sign(
        &key,
        &release.body,
        &release::trusted_comment("0.26.0", DATE),
    );
    publish(&server, &release);
    let endpoint = server.endpoint(&key);
    let refused = endpoint
        .fetch(&endpoint.client().expect("client"), &Memory::default())
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::Integrity("comment"));
}

#[tokio::test]
async fn a_replayed_older_manifest_is_refused() {
    let server = Server::start();
    let key = new_key();
    publish(&server, &release(&server, &key, "0.25.0", DATE, ARTEFACT));
    let endpoint = server.endpoint(&key);
    let client = endpoint.client().expect("client");

    let newer = Memory::holding("0.25.1", "2026-12-08T10:00:00Z");
    assert_eq!(
        endpoint.fetch(&client, &newer).await.unwrap_err(),
        Refusal::Integrity("stale")
    );
    assert_eq!(newer.current().expect("kept").version, "0.25.1");

    let higher_version = Memory::holding("0.26.0", "2026-11-01T10:00:00Z");
    assert_eq!(
        endpoint.fetch(&client, &higher_version).await.unwrap_err(),
        Refusal::Integrity("stale")
    );

    let same = Memory::holding("0.25.0", DATE);
    assert!(endpoint.fetch(&client, &same).await.is_ok());

    let older = Memory::holding("0.24.0", "2026-11-20T10:00:00Z");
    assert!(endpoint.fetch(&client, &older).await.is_ok());
    assert_eq!(older.current().expect("advanced").version, "0.25.0");
}

#[tokio::test]
async fn an_unreadable_record_blocks_the_check_instead_of_skipping_replay_protection() {
    let server = Server::start();
    let key = new_key();
    publish(&server, &release(&server, &key, "0.25.0", DATE, ARTEFACT));
    let endpoint = server.endpoint(&key);
    let broken = Memory {
        broken: true,
        ..Memory::default()
    };
    let refused = endpoint
        .fetch(&endpoint.client().expect("client"), &broken)
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::Local(_)));
}

#[tokio::test]
async fn an_oversized_manifest_is_cut_off() {
    let server = Server::start();
    let key = new_key();
    let endpoint = server.endpoint(&key);
    let client = endpoint.client().expect("client");
    let huge = vec![b' '; MANIFEST_LIMIT + 1];

    server.route("/latest.json", Reply::Body(200, huge.clone()));
    assert_eq!(
        endpoint
            .fetch(&client, &Memory::default())
            .await
            .unwrap_err(),
        Refusal::Integrity("too_large")
    );

    server.route("/latest.json", Reply::Streamed(huge));
    assert_eq!(
        endpoint
            .fetch(&client, &Memory::default())
            .await
            .unwrap_err(),
        Refusal::Integrity("too_large"),
        "a body with no length must still stop at the cap"
    );
}

#[tokio::test]
async fn a_redirect_off_the_release_hosts_is_refused() {
    let server = Server::start();
    let key = new_key();
    let release = release(&server, &key, "0.25.0", DATE, ARTEFACT);
    server.route("/real.json", Reply::Body(200, release.body.clone()));
    server.route(
        "/latest.json.minisig",
        Reply::Body(200, release.minisig.clone().into_bytes()),
    );
    let endpoint = server.endpoint(&key);
    let client = endpoint.client().expect("client");

    server.route("/latest.json", Reply::Redirect(server.url("/real.json")));
    assert!(
        endpoint.fetch(&client, &Memory::default()).await.is_ok(),
        "a redirect that stays on an allowed host is followed"
    );

    server.route(
        "/latest.json",
        Reply::Redirect(format!("http://localhost:{}/real.json", server.port)),
    );
    assert_eq!(
        endpoint
            .fetch(&client, &Memory::default())
            .await
            .unwrap_err(),
        Refusal::Integrity("off_host")
    );
}

#[test]
fn the_release_endpoint_only_trusts_https_on_the_github_hosts() {
    let endpoint = Endpoint::release();
    let allowed = |u: &str| endpoint.allows(&Url::parse(u).expect("url"));
    assert!(allowed(MANIFEST_URL));
    assert!(allowed(
        "https://release-assets.githubusercontent.com/github-production-release-asset/1/2"
    ));
    assert!(allowed("https://objects.githubusercontent.com/x"));
    assert!(!allowed(
        "http://github.com/thelemail/desktop-client/releases/latest/download/latest.json"
    ));
    assert!(!allowed("https://github.com.evil.test/latest.json"));
    assert!(!allowed("https://evil.test/latest.json"));
    assert!(!allowed("https://user@evil.test/github.com"));
    assert_eq!(
        endpoint.signature_url().as_str(),
        "https://github.com/thelemail/desktop-client/releases/latest/download/latest.json.minisig"
    );
}

#[tokio::test]
async fn the_release_client_refuses_plain_http() {
    let server = Server::start();
    let endpoint = Endpoint::release();
    let client = endpoint.client().expect("client");
    let refused = endpoint
        .get(
            &client,
            Url::parse(&server.url("/latest.json")).expect("url"),
            10,
            None,
            &mut |_| {},
        )
        .await
        .unwrap_err();
    assert_eq!(refused, Refusal::Integrity("off_host"));
}

#[tokio::test]
async fn a_download_is_held_to_the_manifest_size_digest_and_signature() {
    let server = Server::start();
    let key = new_key();
    let release = release(&server, &key, "0.25.0", DATE, ARTEFACT);
    publish(&server, &release);
    let endpoint = server.endpoint(&key);
    let client = endpoint.client().expect("client");
    let verified = endpoint
        .fetch(&client, &Memory::default())
        .await
        .expect("accepted");
    let platform = verified.manifest.platforms["darwin-aarch64"].clone();

    server.route("/artefact.tar.gz", Reply::Body(200, ARTEFACT.to_vec()));
    let mut seen = Vec::new();
    assert_eq!(
        endpoint
            .download(&client, &platform, &mut |p| seen.push(p))
            .await
            .expect("verified"),
        ARTEFACT
    );
    let total = ARTEFACT.len() as u64;
    assert_eq!(
        seen.last_chunk::<2>(),
        Some(&[
            Progress::Downloading {
                received: total,
                total
            },
            Progress::Verifying
        ])
    );

    let mut longer = ARTEFACT.to_vec();
    longer.push(b'!');
    server.route("/artefact.tar.gz", Reply::Body(200, longer.clone()));
    assert_eq!(
        endpoint
            .download(&client, &platform, &mut |_| {})
            .await
            .unwrap_err(),
        Refusal::Integrity("too_large")
    );
    server.route("/artefact.tar.gz", Reply::Streamed(longer));
    assert_eq!(
        endpoint
            .download(&client, &platform, &mut |_| {})
            .await
            .unwrap_err(),
        Refusal::Integrity("too_large")
    );

    let mut swapped = ARTEFACT.to_vec();
    swapped[0] ^= 1;
    server.route("/artefact.tar.gz", Reply::Body(200, swapped));
    assert_eq!(
        endpoint
            .download(&client, &platform, &mut |_| {})
            .await
            .unwrap_err(),
        Refusal::Integrity("digest")
    );

    let unsigned = Platform {
        signature: artefact_signature(&new_key(), ARTEFACT),
        ..platform
    };
    server.route("/artefact.tar.gz", Reply::Body(200, ARTEFACT.to_vec()));
    assert_eq!(
        endpoint
            .download(&client, &unsigned, &mut |_| {})
            .await
            .unwrap_err(),
        Refusal::Integrity("signature")
    );
}

#[tokio::test]
async fn an_unreachable_host_is_a_network_failure_not_a_refusal() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let key = new_key();
    let endpoint = Endpoint::local(
        Url::parse(&format!("http://127.0.0.1:{port}/latest.json")).expect("url"),
        &["127.0.0.1"],
        &key.pubkey,
    );
    let refused = endpoint
        .fetch(&endpoint.client().expect("client"), &Memory::default())
        .await
        .unwrap_err();
    assert!(matches!(refused, Refusal::Network(_)));
    assert!(!refused.reached_host());
}

#[cfg(debug_assertions)]
#[test]
fn a_debug_override_points_only_at_its_own_host() {
    let key = new_key();
    unsafe {
        std::env::set_var(
            "THELEMAIL_UPDATE_ENDPOINT",
            "http://127.0.0.1:9/latest.json",
        );
        std::env::remove_var("THELEMAIL_UPDATE_PUBKEY");
    }
    assert_eq!(Endpoint::current(), Endpoint::release());
    unsafe {
        std::env::set_var("THELEMAIL_UPDATE_PUBKEY", &key.pubkey);
    }
    let local = Endpoint::current();
    unsafe {
        std::env::remove_var("THELEMAIL_UPDATE_ENDPOINT");
        std::env::remove_var("THELEMAIL_UPDATE_PUBKEY");
    }
    assert_eq!(local.pubkey, key.pubkey);
    assert!(local.allows(&Url::parse("http://127.0.0.1:9/a").expect("url")));
    assert!(!local.allows(&Url::parse("https://github.com/a").expect("url")));
}

#[test]
fn each_supported_target_maps_to_a_manifest_platform() {
    let key = platform_key();
    if cfg!(any(
        target_os = "macos",
        all(windows, target_arch = "x86_64")
    )) {
        assert!(key.is_some());
    }
    assert!(key.is_none_or(|k| ["darwin-aarch64", "darwin-x86_64", "windows-x86_64"].contains(&k)));
}

#[tokio::test]
async fn a_bit_flipped_artefact_signature_is_refused() {
    let server = Server::start();
    let key = new_key();
    let release = release(&server, &key, "0.25.0", DATE, ARTEFACT);
    publish(&server, &release);
    server.route("/artefact.tar.gz", Reply::Body(200, ARTEFACT.to_vec()));
    let endpoint = server.endpoint(&key);
    let client = endpoint.client().expect("client");
    let verified = endpoint
        .fetch(&client, &Memory::default())
        .await
        .expect("accepted");
    let platform = verified.manifest.platforms["darwin-aarch64"].clone();

    let text = String::from_utf8(STANDARD.decode(&platform.signature).expect("b64")).expect("utf8");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut raw = STANDARD.decode(&lines[1]).expect("sig b64");
    let last = raw.len() - 1;
    raw[last] ^= 1;
    lines[1] = STANDARD.encode(raw);
    let tampered = Platform {
        signature: STANDARD.encode(lines.join("\n") + "\n"),
        ..platform
    };
    assert_eq!(
        endpoint
            .download(&client, &tampered, &mut |_| {})
            .await
            .unwrap_err(),
        Refusal::Integrity("signature")
    );
}

#[tokio::test]
async fn a_check_offers_a_signed_newer_release_and_nothing_else() {
    let server = Server::start();
    let key = new_key();
    let endpoint = server.endpoint(&key);
    let client = endpoint.client().expect("client");
    let dir = tempfile::tempdir().expect("tempdir");
    let updates = crate::updates::Updates::new(dir.path());
    let store = Memory::default();

    let current = env!("CARGO_PKG_VERSION");
    let newer = semver::Version::parse(current).expect("version");
    let newer = format!("{}.{}.{}", newer.major, newer.minor + 1, 0);
    publish(&server, &release(&server, &key, &newer, DATE, ARTEFACT));
    assert_eq!(updates.check(&endpoint, &client, &store).await, None);
    if platform_key().is_some() {
        assert_eq!(
            updates.status().available.map(|a| a.version),
            Some(newer.clone())
        );
    }

    let fresh = crate::updates::Updates::new(&dir.path().join("fresh"));
    publish(&server, &release(&server, &key, current, DATE, ARTEFACT));
    assert_eq!(
        fresh.check(&endpoint, &client, &Memory::default()).await,
        None
    );
    assert!(
        fresh.status().available.is_none(),
        "the running version is never offered"
    );

    let other = new_key();
    publish(
        &server,
        &release(&server, &other, &newer, "2026-12-03T10:00:00Z", ARTEFACT),
    );
    assert_eq!(
        updates.check(&endpoint, &client, &store).await,
        Some(crate::updates::Notice::Refused("signature"))
    );
    let untouched = crate::updates::Updates::new(&dir.path().join("untouched"));
    untouched
        .check(&endpoint, &client, &Memory::default())
        .await;
    assert!(
        untouched.status().available.is_none(),
        "a forged manifest offers nothing"
    );
    assert!(untouched.status().last_check.is_some());
}
