use super::*;

const ADA: &str = "0a0a0a0a-0a0a-4a0a-8a0a-0a0a0a0a0a0a";
const BEA: &str = "0b0b0b0b-0b0b-4b0b-8b0b-0b0b0b0b0b0b";
const CY: &str = "0c0c0c0c-0c0c-4c0c-8c0c-0c0c0c0c0c0c";

fn dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("accounts-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn record(id: &str, slot: u8, last_active_at: i64) -> AccountRecord {
    AccountRecord {
        account_id: id.to_owned(),
        slot,
        email: format!("{slot}@thelemail.test"),
        added_at: 1,
        last_active_at,
        verdict: None,
    }
}

#[test]
fn new_accounts_take_the_lowest_free_slot() {
    let accounts = Accounts::load(dir().join("accounts.json"));
    accounts.upsert(record(ADA, 1, 1));
    assert_eq!(accounts.add(BEA, "bea@thelemail.test").unwrap().slot, 0);
    assert_eq!(accounts.add(CY, "cy@thelemail.test").unwrap().slot, 2);
    assert_eq!(accounts.add(BEA, "bea@thelemail.test").unwrap().slot, 0);
}

#[test]
fn the_registry_survives_a_restart() {
    let path = dir().join("accounts.json");
    let accounts = Accounts::load(path.clone());
    accounts.upsert(record(BEA, 4, 10));
    accounts.upsert(record(ADA, 2, 20));
    accounts.set_verdict(
        ADA,
        crate::guard::Verdict {
            deletion_pending: false,
            stage: crate::guard::Stage::Active,
            entitled: Some(true),
            recovery_enabled: None,
            mail_only: false,
        },
    );
    let again = Accounts::load(path);
    let slots: Vec<u8> = again.list().iter().map(|r| r.slot).collect();
    assert_eq!(slots, vec![2, 4]);
    assert!(again.by_id(ADA).unwrap().verdict.is_some());
    assert_eq!(again.by_slot(4).unwrap().account_id, BEA);
}

#[test]
fn the_most_recently_active_comes_first() {
    let accounts = Accounts::load(dir().join("accounts.json"));
    accounts.upsert(record(ADA, 0, 10));
    accounts.upsert(record(BEA, 1, 30));
    accounts.upsert(record(CY, 2, 20));
    let order: Vec<String> = accounts
        .recent()
        .into_iter()
        .map(|r| r.account_id)
        .collect();
    assert_eq!(order, vec![BEA, CY, ADA]);
    accounts.activate(ADA);
    assert_eq!(accounts.last_active().unwrap().account_id, ADA);
    assert_eq!(accounts.active().as_deref(), Some(ADA));
}

#[test]
fn removing_the_active_account_clears_it() {
    let accounts = Accounts::load(dir().join("accounts.json"));
    accounts.upsert(record(ADA, 0, 1));
    accounts.activate(ADA);
    accounts.remove(ADA);
    assert!(accounts.is_empty());
    assert_eq!(accounts.active(), None);
}

#[test]
fn a_damaged_file_keeps_only_valid_unique_records() {
    let path = dir().join("accounts.json");
    let file = serde_json::json!({ "accounts": [
        record(ADA, 0, 1),
        record(BEA, 0, 2),
        record(ADA, 3, 3),
        record("not-an-id", 5, 4),
        record(CY, 200, 5),
    ]});
    std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
    let accounts = Accounts::load(path);
    let kept: Vec<(String, u8)> = accounts
        .list()
        .into_iter()
        .map(|r| (r.account_id, r.slot))
        .collect();
    assert_eq!(kept, vec![(ADA.to_owned(), 0)]);
}

#[test]
fn unreadable_files_start_empty() {
    let path = dir().join("accounts.json");
    std::fs::write(&path, b"{").unwrap();
    assert!(Accounts::load(path).is_empty());
}

#[test]
fn slots_run_out_at_the_web_limit() {
    let accounts = Accounts::load(dir().join("accounts.json"));
    for slot in 0..=MAX_SLOT {
        accounts.upsert(record(
            &format!("{:08x}-0000-4000-8000-000000000000", slot),
            slot,
            1,
        ));
    }
    assert_eq!(accounts.allocate_slot(), None);
}
