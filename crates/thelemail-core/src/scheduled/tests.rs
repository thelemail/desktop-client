use std::time::Duration;

use super::*;
use crate::api::scheduled::{ScheduledKind, ScheduledList, ScheduledStatus};
use crate::stub::{ACCOUNT, Stub, json};

const LIST: &str = r#"{"items":[
 {"id":"b","kind":"external","status":"pending","scheduledAt":"2026-12-02T09:00:00+01:00","createdAt":"2026-11-30T10:00:00Z","sentMessageId":"s1","encryptedPreview":"AAAA","previewKeyFingerprint":"FP"},
 {"id":"a","kind":"internal","status":"failed","scheduledAt":"2026-12-02T07:30:00Z","createdAt":"2026-11-30T10:00:00Z"},
 {"id":"c","kind":"internal","status":"held_for_review","scheduledAt":"soon","createdAt":"2026-11-30T10:00:00Z"}
]}"#;

async fn core_with(stub: &Stub) -> Arc<Core> {
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    core.auth()
        .adopt(ACCOUNT, "held", Duration::from_secs(900), None);
    core
}

fn open_mirror(core: &Core) {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    core.mirror()
        .adopt_connection(ACCOUNT, conn)
        .expect("adopt");
}

#[test]
fn scheduled_sends_parse_every_documented_field() {
    let list: ScheduledList = serde_json::from_str(LIST).expect("list");
    let first = &list.items[0];
    assert_eq!(first.kind, ScheduledKind::External);
    assert_eq!(first.status, ScheduledStatus::Pending);
    assert_eq!(first.sent_message_id.as_deref(), Some("s1"));
    assert_eq!(first.encrypted_preview.as_deref(), Some("AAAA"));
    assert_eq!(list.items[1].status, ScheduledStatus::Failed);
    assert_eq!(
        list.items[2].status,
        ScheduledStatus::Other("held_for_review".into())
    );
}

#[test]
fn scheduled_sends_order_by_instant_with_unreadable_times_last() {
    let list: ScheduledList = serde_json::from_str(LIST).expect("list");
    let ids: Vec<_> = soonest_first(list.items)
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, ["a", "b", "c"]);
}

#[tokio::test]
async fn the_count_comes_from_the_snapshot_until_the_list_loads() {
    let stub = Stub::start(|_, _| json("200 OK", LIST)).await;
    let core = core_with(&stub).await;
    open_mirror(&core);
    assert_eq!(core.scheduled().count(ACCOUNT), None);
    restore(&core, ACCOUNT, &[CountRow::new(SCOPE, 7, 0)]);
    assert_eq!(core.scheduled().count(ACCOUNT), Some(7));
    load(&core, ACCOUNT).await;
    assert_eq!(core.scheduled().count(ACCOUNT), Some(3));
    let saved = crate::counts::snapshot(&core, ACCOUNT);
    assert_eq!(saved, vec![CountRow::new(SCOPE, 3, 0)]);
}
