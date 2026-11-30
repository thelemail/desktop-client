mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use thelemail_core::Core;
use thelemail_core::trust::{TrustTier, message};

type Row = (String, String, Option<String>, Option<String>, bool);

#[test]
#[ignore = "requires a local backend and the dev test account"]
fn a_real_mailbox_gets_a_tier_for_every_received_message() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let core = Core::new(support::config()).expect("core");
    let support::Session {
        account_id,
        access_token,
        ..
    } = support::sign_in(core.keystore(), &rt);
    core.auth()
        .adopt(&account_id, &access_token, Duration::from_secs(900), None);

    let dir = tempfile::tempdir().expect("tempdir");
    let key = thelemail_store::generate_db_key();
    let conn = thelemail_store::open_account_db(&dir.path().join("offline.db"), &key, &account_id)
        .expect("open mirror");
    core.mirror()
        .adopt_connection(&account_id, conn)
        .expect("adopt connection");

    rt.block_on(thelemail_core::mirror::backfill(
        core.clone(),
        account_id.clone(),
    ));

    let rows: Vec<Row> = core
        .mirror()
        .with_conn(&account_id, |conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT m.id, m.source, m.signature_verdict, m.trust_tier, \
                     b.rowid IS NOT NULL FROM messages m LEFT JOIN bodies b ON b.rowid = m.rowid \
                     WHERE m.deleted = 0 AND m.direction <> 'sent'",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
        })
        .expect("rows");
    assert!(!rows.is_empty(), "the test mailbox has no received mail");

    let mut seen: BTreeMap<(String, Option<String>, Option<String>), usize> = BTreeMap::new();
    for (_, source, verdict, tier, _) in &rows {
        *seen
            .entry((source.clone(), verdict.clone(), tier.clone()))
            .or_default() += 1;
    }
    for ((source, verdict, tier), count) in &seen {
        eprintln!("{count:>4}  {source:<18} verdict={verdict:?} tier={tier:?}");
    }

    for (id, _, _, tier, _) in rows.iter().filter(|r| r.4) {
        let derived = rt
            .block_on(message(&core, &account_id, id))
            .expect("derive")
            .expect("message");
        if derived.settled {
            assert_eq!(
                tier.as_deref().and_then(TrustTier::parse),
                Some(derived.trust.tier),
                "{id}: the listed tier differs from the reader"
            );
        }
    }
}
