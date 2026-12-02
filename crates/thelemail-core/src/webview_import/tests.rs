use serde_json::json;
use thelemail_store::generate_db_key;

use super::*;

const ME: &str = "11111111-2222-3333-4444-555555555555";
const OTHER: &str = "66666666-7777-8888-9999-aaaaaaaaaaaa";
const FP_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FP_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn root_b64(byte: u8) -> String {
    base64::engine::general_purpose::STANDARD.encode([byte; 32])
}

fn dump(value: Value) -> Dump {
    serde_json::from_value(value).unwrap()
}

fn record(address: &str, version: u64, fp: &str, first: i64, last: i64) -> SeenRecord {
    SeenRecord {
        address: address.to_owned(),
        version,
        key_fingerprint: fp.to_owned(),
        account_id: None,
        first_seen_at: first,
        last_seen_at: last,
        pq_key_fingerprint: None,
        identity: None,
    }
}

fn account_db(dir: &Path, account_id: &str) -> Connection {
    let path = account_db_path(dir, account_id).unwrap();
    open_account_db(&path, &generate_db_key(), account_id).unwrap()
}

#[test]
fn rows_split_into_contact_pins_own_baselines_and_log_states() {
    let plan = plan(&dump(json!({
        "seen": [
            {"address": "Clara@Calloway.Test", "version": 3, "keyFingerprint": FP_A.to_uppercase(),
             "accountId": OTHER, "firstSeenAt": 10, "lastSeenAt": 20,
             "mailIdentity": {"kind": "official"}},
            {"address": format!("own:{ME}:me@thelemail.test"), "version": 1, "keyFingerprint": FP_B,
             "accountId": ME, "firstSeenAt": 5, "lastSeenAt": 6}
        ],
        "tlog": [
            {"origin": "keylog.thelemail.test/log", "treeSize": 42, "rootHashB64": root_b64(7), "updatedAt": 99}
        ]
    })));
    assert_eq!(
        plan.contacts,
        vec![SeenRecord {
            account_id: Some(OTHER.to_owned()),
            ..record("clara@calloway.test", 3, FP_A, 10, 20)
        }]
    );
    assert_eq!(
        plan.own,
        vec![(
            ME.to_owned(),
            SeenRecord {
                account_id: Some(ME.to_owned()),
                ..record("me@thelemail.test", 1, FP_B, 5, 6)
            }
        )]
    );
    assert_eq!(
        plan.logs,
        vec![LogState {
            origin: "keylog.thelemail.test/log".to_owned(),
            tree_size: 42,
            root_hash: vec![7; 32],
            updated_at: 99,
        }]
    );
    assert_eq!(plan.skipped, 0);
    assert_eq!(plan.prefs, None);
}

#[test]
fn malformed_rows_are_skipped_and_the_rest_still_import() {
    let good = json!({"address": "a@calloway.test", "version": 1, "keyFingerprint": FP_A,
                      "firstSeenAt": 1, "lastSeenAt": 2});
    let plan = plan(&dump(json!({
        "seen": [
            good,
            {"address": "no-at-sign", "version": 1, "keyFingerprint": FP_A, "firstSeenAt": 1, "lastSeenAt": 2},
            {"address": "b@calloway.test", "version": 1, "keyFingerprint": "zz", "firstSeenAt": 1, "lastSeenAt": 2},
            {"address": "c@calloway.test", "version": -1, "keyFingerprint": FP_A, "firstSeenAt": 1, "lastSeenAt": 2},
            {"address": "d@calloway.test", "version": 1.5, "keyFingerprint": FP_A, "firstSeenAt": 1, "lastSeenAt": 2},
            {"address": "own:../../etc:e@calloway.test", "version": 1, "keyFingerprint": FP_A, "firstSeenAt": 1, "lastSeenAt": 2},
            {"address": format!("own:{ME}"), "version": 1, "keyFingerprint": FP_A, "firstSeenAt": 1, "lastSeenAt": 2},
            {"address": "f@calloway.test", "keyFingerprint": FP_A},
            "not an object",
            {"address": "g@calloway.test", "version": u64::MAX, "keyFingerprint": FP_A, "firstSeenAt": 1, "lastSeenAt": 2}
        ],
        "tlog": [
            {"origin": "log", "treeSize": 1, "rootHashB64": "not base64!", "updatedAt": 1},
            {"origin": "log", "treeSize": 1, "rootHashB64": base64::engine::general_purpose::STANDARD.encode([1u8; 16]), "updatedAt": 1},
            {"origin": "", "treeSize": 1, "rootHashB64": root_b64(1), "updatedAt": 1}
        ]
    })));
    assert_eq!(plan.contacts.len(), 1);
    assert!(plan.own.is_empty());
    assert!(plan.logs.is_empty());
    assert_eq!(plan.skipped, 12);
}

#[test]
fn unreadable_stores_and_an_empty_dump_plan_nothing() {
    let plan = plan(&dump(json!({
        "seen": null,
        "tlog": null,
        "prefs": null,
        "errors": ["thelemail-tlog: NotFoundError"]
    })));
    assert_eq!(plan, Plan::default());
    assert_eq!(super::plan(&dump(json!({}))), Plan::default());
}

#[test]
fn preferences_map_onto_native_settings() {
    let mapped = |prefs: Value| plan(&dump(json!({ "prefs": prefs }))).prefs.unwrap();
    assert_eq!(
        mapped(json!({"theme": "dark", "locale": "de", "listWidth": "412",
                      "composeExpanded": "1", "replyPane": "0"})),
        Prefs {
            theme: Some(Theme::Dark),
            locale: Some(Locale::De),
            mail_list_width: Some(412),
            compose_expanded: true,
            reply_pane: false,
        }
    );
    assert_eq!(
        mapped(json!({})),
        Prefs {
            reply_pane: true,
            ..Prefs::default()
        }
    );
    assert_eq!(mapped(json!({"theme": "auto"})).theme, Some(Theme::System));
    assert_eq!(mapped(json!({"theme": "light"})).theme, Some(Theme::Light));
    assert_eq!(mapped(json!({"theme": "sepia"})).theme, None);
    assert_eq!(mapped(json!({"locale": "pt-BR"})).locale, None);
    assert_eq!(mapped(json!({"listWidth": "299"})).mail_list_width, None);
    assert_eq!(mapped(json!({"listWidth": "wide"})).mail_list_width, None);
    assert!(!mapped(json!({"composeExpanded": "true"})).compose_expanded);
    assert!(mapped(json!({"replyPane": "1"})).reply_pane);
}

#[test]
fn applying_preferences_leaves_unset_choices_alone() {
    let mut settings = AppSettings {
        theme: Theme::Dark,
        locale: Some("fr".to_owned()),
        mail_list_width: Some(500),
        ..AppSettings::default()
    };
    apply_prefs(
        &mut settings,
        &Prefs {
            compose_expanded: true,
            reply_pane: false,
            ..Prefs::default()
        },
    );
    assert_eq!(settings.theme, Theme::Dark);
    assert_eq!(settings.locale.as_deref(), Some("fr"));
    assert_eq!(settings.mail_list_width, Some(500));
    assert!(settings.compose_expanded);
    assert!(!settings.reply_pane);
}

#[test]
fn merging_pins_never_lowers_a_version_or_overrides_a_conflicting_pin() {
    let incoming = record("a@calloway.test", 3, FP_A, 100, 200);
    assert_eq!(merge_seen(None, &incoming), Merge::Write(incoming.clone()));
    assert_eq!(
        merge_seen(Some(record("a@calloway.test", 2, FP_B, 50, 300)), &incoming),
        Merge::Write(record("a@calloway.test", 3, FP_A, 50, 300))
    );
    assert_eq!(
        merge_seen(
            Some(record("a@calloway.test", 4, FP_B, 150, 300)),
            &incoming
        ),
        Merge::Write(record("a@calloway.test", 4, FP_B, 100, 300))
    );
    assert_eq!(
        merge_seen(Some(record("a@calloway.test", 4, FP_B, 50, 300)), &incoming),
        Merge::Keep
    );
    assert_eq!(
        merge_seen(Some(record("a@calloway.test", 3, FP_B, 50, 300)), &incoming),
        Merge::Conflict
    );
    assert_eq!(
        merge_seen(
            Some(record("a@calloway.test", 3, &FP_A.to_uppercase(), 100, 300)),
            &incoming
        ),
        Merge::Keep
    );
}

#[test]
fn merging_log_state_only_moves_forward() {
    let state = |size: u64, byte: u8| LogState {
        origin: "log".to_owned(),
        tree_size: size,
        root_hash: vec![byte; 32],
        updated_at: 1,
    };
    assert_eq!(merge_log(None, &state(5, 1)), Merge::Write(state(5, 1)));
    assert_eq!(
        merge_log(Some(state(4, 9)), &state(5, 1)),
        Merge::Write(state(5, 1))
    );
    assert_eq!(merge_log(Some(state(6, 9)), &state(5, 1)), Merge::Keep);
    assert_eq!(merge_log(Some(state(5, 1)), &state(5, 1)), Merge::Keep);
    assert_eq!(merge_log(Some(state(5, 9)), &state(5, 1)), Merge::Conflict);
}

#[test]
fn contact_pins_and_log_state_reach_every_account_and_baselines_only_their_owner() {
    let dir = tempfile::tempdir().unwrap();
    let plan = plan(&dump(json!({
        "seen": [
            {"address": "clara@calloway.test", "version": 2, "keyFingerprint": FP_A,
             "firstSeenAt": 10, "lastSeenAt": 20},
            {"address": format!("own:{ME}:me@thelemail.test"), "version": 1, "keyFingerprint": FP_B,
             "accountId": ME, "firstSeenAt": 5, "lastSeenAt": 6}
        ],
        "tlog": [
            {"origin": "log", "treeSize": 42, "rootHashB64": root_b64(7), "updatedAt": 99}
        ]
    })));
    for account in [ME, OTHER] {
        let conn = account_db(dir.path(), account);
        let written = write_account(&conn, account, &plan).unwrap();
        let own = seen(&conn, Pins::Own, "me@thelemail.test").unwrap();
        assert_eq!(
            seen(&conn, Pins::Contacts, "clara@calloway.test")
                .unwrap()
                .map(|r| r.version),
            Some(2)
        );
        assert_eq!(state(&conn, "log").unwrap().map(|s| s.tree_size), Some(42));
        if account == ME {
            assert_eq!(own.map(|r| r.key_fingerprint), Some(FP_B.to_owned()));
            assert_eq!(
                written,
                Written {
                    pins: 2,
                    logs: 1,
                    kept: 0
                }
            );
        } else {
            assert_eq!(own, None);
            assert_eq!(
                written,
                Written {
                    pins: 1,
                    logs: 1,
                    kept: 0
                }
            );
        }
    }
}

#[test]
fn writing_twice_changes_nothing_and_keeps_newer_native_state() {
    let dir = tempfile::tempdir().unwrap();
    let conn = account_db(dir.path(), ME);
    upsert_seen(
        &conn,
        Pins::Contacts,
        &record("newer@calloway.test", 9, FP_B, 1, 1),
    )
    .unwrap();
    put_state(
        &conn,
        &LogState {
            origin: "log".to_owned(),
            tree_size: 100,
            root_hash: vec![3; 32],
            updated_at: 1,
        },
    )
    .unwrap();
    let plan = plan(&dump(json!({
        "seen": [
            {"address": "clara@calloway.test", "version": 2, "keyFingerprint": FP_A, "firstSeenAt": 10, "lastSeenAt": 20},
            {"address": "newer@calloway.test", "version": 3, "keyFingerprint": FP_A, "firstSeenAt": 10, "lastSeenAt": 20}
        ],
        "tlog": [
            {"origin": "log", "treeSize": 42, "rootHashB64": root_b64(7), "updatedAt": 99}
        ]
    })));
    assert_eq!(
        write_account(&conn, ME, &plan).unwrap(),
        Written {
            pins: 1,
            logs: 0,
            kept: 0
        }
    );
    assert_eq!(write_account(&conn, ME, &plan).unwrap(), Written::default());
    let newer = seen(&conn, Pins::Contacts, "newer@calloway.test")
        .unwrap()
        .unwrap();
    assert_eq!((newer.version, newer.key_fingerprint.as_str()), (9, FP_B));
    assert_eq!(state(&conn, "log").unwrap().unwrap().tree_size, 100);
}

#[test]
fn the_marker_moves_through_its_stages_and_survives_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("com.thelemail.desktop");
    assert_eq!(stage_in(&root), Stage::Pending);
    mark_in(&root, Stage::Imported).unwrap();
    assert_eq!(stage_in(&root), Stage::Imported);
    mark_in(&root, Stage::Cleared).unwrap();
    assert_eq!(stage_in(&root), Stage::Cleared);
    std::fs::write(marker_path(&root), "garbage").unwrap();
    assert_eq!(stage_in(&root), Stage::Pending);
    mark_in(&root, Stage::Pending).unwrap();
    mark_in(&root, Stage::Pending).unwrap();
    assert!(!marker_path(&root).exists());
}

#[test]
fn web_slot_records_keep_their_slots_and_order() {
    let plan = plan(&dump(json!({
        "accounts": [
            {"accountId": ME, "slot": 2, "email": "me@thelemail.test", "addedAt": 1,
             "lastActiveAt": 30, "sessionOrigin": "host", "sessionId": "s"},
            {"accountId": OTHER, "slot": 0, "email": "other@thelemail.test", "addedAt": 2,
             "lastActiveAt": 10},
            {"accountId": OTHER, "slot": 5, "email": "dup@thelemail.test", "addedAt": 3,
             "lastActiveAt": 1},
            {"accountId": "not-an-id", "slot": 1, "addedAt": 1, "lastActiveAt": 1},
            {"accountId": "77777777-7777-4777-8777-777777777777", "slot": 100,
             "addedAt": 1, "lastActiveAt": 1}
        ]
    })));
    assert_eq!(plan.skipped, 3);
    let slots: Vec<(&str, u8, i64)> = plan
        .slots
        .iter()
        .map(|r| (r.account_id.as_str(), r.slot, r.last_active_at))
        .collect();
    assert_eq!(slots, vec![(ME, 2, 30), (OTHER, 0, 10)]);
}

#[test]
fn imported_slots_never_displace_native_records() {
    let dir = std::env::temp_dir().join(format!("slots-{}", uuid::Uuid::new_v4()));
    let accounts = Accounts::load(dir.join("accounts.json"));
    accounts.upsert(AccountRecord {
        account_id: OTHER.to_owned(),
        slot: 0,
        email: "native@thelemail.test".to_owned(),
        added_at: 9,
        last_active_at: 9,
        verdict: None,
    });
    let plan = plan(&dump(json!({
        "accounts": [
            {"accountId": OTHER, "slot": 3, "email": "web@thelemail.test", "addedAt": 1, "lastActiveAt": 1},
            {"accountId": ME, "slot": 0, "email": "me@thelemail.test", "addedAt": 1, "lastActiveAt": 50}
        ]
    })));
    assert_eq!(adopt_slots(&accounts, &plan.slots), 1);
    assert_eq!(accounts.by_id(OTHER).unwrap().slot, 0);
    assert_eq!(accounts.by_id(ME).unwrap().slot, 1);
    assert_eq!(accounts.by_id(ME).unwrap().last_active_at, 50);
}
