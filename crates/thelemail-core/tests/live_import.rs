mod support;

use std::sync::Arc;
use std::time::Duration;

use thelemail_core::import::{self, FileStatus};
use thelemail_core::{Core, mirror};

const BATCH: usize = 20;

fn eml(run: &str, n: usize) -> Vec<u8> {
    let day = n % 27 + 1;
    let attachment = if n == 0 {
        "--mix\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"ledger.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQ=\r\n"
    } else {
        ""
    };
    format!(
        "From: \"Ada Calloway\" <ada@calloway.test>\r\n\
To: bea@thelemail.test\r\n\
Subject: Import {run} #{n}\r\n\
Date: Mon, {day:02} Mar 2025 10:15:00 +0000\r\n\
Message-ID: <import-{run}-{n}@calloway.test>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=mix\r\n\
\r\n\
--mix\r\n\
Content-Type: multipart/related; boundary=rel\r\n\
\r\n\
--rel\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>Message {n} <img src=\"cid:logo@calloway.test\"></p>\r\n\
--rel\r\n\
Content-Type: image/png\r\n\
Content-ID: <logo@calloway.test>\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgo=\r\n\
--rel--\r\n\
{attachment}--mix--\r\n"
    )
    .into_bytes()
}

fn rows(core: &Core, account: &str, run: &str) -> Vec<(String, String, i64)> {
    core.mirror()
        .with_conn(account, |conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT subject, display_date, attachment_count FROM messages \
                     WHERE subject LIKE ?1 ORDER BY subject",
                )
                .map_err(|e| e.to_string())?;
            stmt.query_map([format!("Import {run} #%")], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
        })
        .expect("mirror rows")
}

#[test]
#[ignore = "requires a local backend, the dev account and a devroot build with the local directory key"]
fn a_batch_of_eml_files_lands_in_the_mailbox_at_its_own_dates() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let core = Core::new(support::config()).expect("core");
    let session = support::sign_in(core.keystore(), &rt);
    let account = session.account_id.clone();
    core.auth().adopt(
        &account,
        &session.access_token,
        Duration::from_secs(900),
        None,
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let key = thelemail_store::generate_db_key();
    let conn = thelemail_store::open_account_db(&dir.path().join("offline.db"), &key, &account)
        .expect("open mirror");
    core.mirror()
        .adopt_connection(&account, conn)
        .expect("adopt mirror");
    let core: Arc<Core> = core;
    let _guard = rt.enter();

    let run = uuid::Uuid::new_v4().simple().to_string()[..8].to_owned();
    let files: Vec<(String, Vec<u8>)> = (0..BATCH)
        .map(|n| (format!("{n}.eml"), eml(&run, n)))
        .collect();
    let first = files[0].clone();
    assert_eq!(import::add_files(&core, &account, files).unwrap(), BATCH);

    let mut progress = import::watch(&core, &account);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let watched = seen.clone();
    rt.spawn(async move {
        while progress.changed().await.is_ok() {
            let finished = progress.borrow().finished();
            watched.lock().unwrap().push(finished);
        }
    });
    rt.block_on(import::run(&core, &account));

    let done = import::watch(&core, &account).borrow().clone();
    let failures: Vec<_> = done
        .items
        .iter()
        .filter(|i| i.status != FileStatus::Imported)
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
    assert!(!done.locked);
    let steps = seen.lock().unwrap().clone();
    assert!(steps.windows(2).all(|w| w[0] <= w[1]));
    assert!(steps.iter().any(|&f| f > 0 && f < BATCH), "{steps:?}");

    import::clear_finished(&core, &account);
    assert_eq!(import::add_files(&core, &account, vec![first]).unwrap(), 1);
    rt.block_on(import::run(&core, &account));
    let again = import::watch(&core, &account).borrow().clone();
    assert_eq!(again.items[0].status, FileStatus::Duplicate);

    let mut found = Vec::new();
    for _ in 0..30 {
        rt.block_on(mirror::backfill(core.clone(), account.clone()));
        found = rows(&core, &account, &run);
        if found.len() == BATCH {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    assert_eq!(found.len(), BATCH);
    for (subject, date, attachments) in &found {
        let n: usize = subject.rsplit('#').next().unwrap().parse().unwrap();
        assert!(
            date.starts_with(&format!("2025-03-{:02}T10:15:00", n % 27 + 1)),
            "{subject}: {date}"
        );
        assert_eq!(*attachments, i64::from(n == 0), "{subject}");
    }
}
