use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use thelemail_api::{ApiConfig, Net};
use thelemail_core::policy::{Keeper, Kept, Policy, Standing};
use thelemail_trust::policy::{Level, status};

struct Nothing;

impl Keeper for Nothing {
    fn load(&self) -> Result<Option<Kept>, String> {
        Ok(None)
    }

    fn save(&self, _: &Kept) -> Result<(), String> {
        Ok(())
    }
}

fn read(name: &str) -> String {
    let path = std::env::var(name).unwrap_or_else(|_| panic!("{name} names a file"));
    std::fs::read_to_string(path).expect(name)
}

#[tokio::test]
#[ignore = "requires a local backend that serves a signed policy"]
async fn a_served_policy_is_followed_to_the_newest_version() {
    let base = std::env::var("THELEMAIL_POLICY_API").expect("THELEMAIL_POLICY_API");
    let mut anchor: Value = serde_json::from_str(&read("THELEMAIL_POLICY_ANCHOR")).expect("anchor");
    anchor["root"] = STANDARD.encode(anchor["root"].to_string()).into();
    anchor["directoryKey"] = read("THELEMAIL_POLICY_DIRECTORY_KEY").into();
    let mut log: Value =
        serde_json::from_str(thelemail_core::directory::roots::tlog_policy()).expect("log");
    log.as_object_mut().expect("log").remove("mode");
    anchor["log"] = json!(log);

    let net = Net::new(ApiConfig {
        api_base: base.parse().expect("base"),
        submission_base: base.parse().expect("base"),
        web_origin: "http://127.0.0.1".to_owned(),
        log_base: base.parse().expect("base"),
    })
    .expect("net");
    let dir = tempfile::tempdir().expect("dir");
    let policy = Policy::new(
        dir.path().join("policy.json"),
        Some(anchor),
        Box::new(Nothing),
        0,
    );
    assert_eq!(policy.standing(), Standing::At(Level::Missing));
    policy.refresh(&net).await.expect("refresh");
    assert_eq!(policy.standing(), Standing::At(Level::Current));
    let followed = status().expect("status");
    println!(
        "{:?}, {} directory keys",
        followed.marks,
        followed.directory_keys.map_or(0, |k| k.len())
    );
}
