mod support;

fn search(
    conn: &rusqlite::Connection,
    text: &str,
) -> Result<Vec<thelemail_search::engine::ResultRow>, String> {
    use thelemail_search::compile::{Grouping, QueryContext, Sort};
    use thelemail_search::engine::{Engine, QueryOptions};
    let snapshot = thelemail_search::query::QuerySnapshot {
        now: 0,
        time_zone: "UTC".into(),
    };
    let query =
        thelemail_search::query::parse_query(text, &snapshot).map_err(|e| format!("{e:?}"))?;
    let mut engine = Engine::new();
    let summary = engine
        .run(
            conn,
            &query,
            &QueryContext::default(),
            QueryOptions::new(Sort::Relevance, Grouping::Message),
        )
        .map_err(|e| e.to_string())?;
    let rows = engine
        .page(conn, summary.id, 0)
        .map_err(|e| format!("{e:?}"))?;
    engine.close(conn, summary.id);
    Ok(rows)
}

#[test]
#[ignore = "requires a local backend and the dev test account"]
fn backfills_a_real_mailbox_and_searches_it_offline() {
    use thelemail_keystore::*;

    let ks = Keystore::new();
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let support::Session {
        account_id,
        access_token,
        net,
    } = support::sign_in(&ks, &rt);

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("offline.db");
    let key = thelemail_store::generate_db_key();
    let conn = thelemail_store::open_account_db(&db_path, &key, &account_id).expect("open mirror");
    let url = format!(
        "{}v1/messages?mailbox=inbox&sort=oldest&limit=100",
        net.config().api_base
    );
    let mut headers = std::collections::HashMap::new();
    headers.insert("Authorization".to_owned(), format!("Bearer {access_token}"));
    headers.insert("X-Account-Id".to_owned(), account_id.clone());

    let resp = rt
        .block_on(net.request(thelemail_api::ApiRequest {
            url,
            method: "GET".to_owned(),
            headers,
            body: None,
        }))
        .expect("list messages");
    assert_eq!(resp.status, 200, "listing the mailbox must succeed");

    let page: thelemail_core::api::messages::MessageListResponse =
        serde_json::from_slice(&resp.body.expect("body")).expect("parse page");
    assert!(
        !page.items.is_empty(),
        "the test mailbox has no messages to mirror"
    );

    thelemail_core::mirror::apply_page(
        &conn,
        &ks,
        &account_id,
        "inbox",
        &page.items,
        &page.next_cursor,
        i64::MAX,
    )
    .expect("apply page");

    let stored: i64 = conn
        .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
        .expect("count");
    assert_eq!(
        stored as usize,
        page.items.len(),
        "every row must be mirrored"
    );

    let decrypted: i64 = conn
        .query_row(
            "SELECT count(*) FROM messages WHERE preview_state = 'ok' AND subject <> ''",
            [],
            |r| r.get(0),
        )
        .expect("count decrypted");
    assert!(
        decrypted > 0,
        "no preview decrypted: the mirror stored rows it could not read"
    );

    let subject: String = conn
        .query_row(
            "SELECT subject FROM messages WHERE preview_state = 'ok' AND subject <> '' LIMIT 1",
            [],
            |r| r.get(0),
        )
        .expect("a subject");
    let term = subject
        .split_whitespace()
        .find(|w| w.chars().all(|c| c.is_alphanumeric()) && w.len() > 3)
        .expect("a searchable word in the subject")
        .to_lowercase();

    let hits = search(&conn, &term).expect("search");
    assert!(
        !hits.is_empty(),
        "searching {term:?} found nothing, but it came from a mirrored subject"
    );

    let (events, _) = tokio::sync::broadcast::channel(4);
    let auth = thelemail_core::api::Auth::new(events);
    auth.adopt(
        &account_id,
        &access_token,
        std::time::Duration::from_secs(900),
        None,
    );
    let mirror = thelemail_core::mirror::Mirror::default();
    mirror
        .adopt_connection(&account_id, conn)
        .expect("adopt connection");

    let fetched = rt
        .block_on(thelemail_core::mirror::prefetch_bodies(
            thelemail_core::api::Api::new(&net, &auth),
            &ks,
            &mirror,
            &account_id,
            None,
            |_, _| {},
        ))
        .expect("prefetch bodies");
    assert!(fetched > 0, "no bodies were prefetched");

    let indexed_rows: Vec<(String, String, String)> = mirror
        .with_conn(&account_id, |conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT m.id, group_concat(p.text, ' '), m.subject || ' ' || m.snippet \
                     FROM search_parts p JOIN search_sources s ON s.id = p.source \
                     JOIN messages m ON m.id = s.source_id \
                     JOIN search_coverage c ON c.source = s.id AND c.dimension = 2 AND c.state = 2 \
                     WHERE p.field = 3 GROUP BY m.id",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(|e| e.to_string())?);
            }
            Ok(out)
        })
        .expect("read index");

    assert!(
        !indexed_rows.is_empty(),
        "prefetch stored no searchable body text"
    );
    println!(
        "prefetched {fetched} bodies, {} indexed",
        indexed_rows.len()
    );

    let probe = indexed_rows.iter().find_map(|(id, body, preview)| {
        let preview = preview.to_lowercase();
        body.split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .find(|w| {
                w.len() > 5
                    && w.chars().all(|c| c.is_ascii_alphabetic())
                    && !preview.contains(w.as_str())
            })
            .map(|word| (id.clone(), word))
    });

    let (message_id, word) = probe.expect(
        "no mirrored message has a body word outside its own subject and snippet: \
         the body-search assertion would be vacuous",
    );
    println!("  probing {word:?}, expected in message {message_id}");

    let hits = mirror
        .with_conn(&account_id, |conn| search(conn, &word))
        .expect("search body");
    let hit = hits
        .iter()
        .find(|h| h.group.best.source_id == message_id)
        .unwrap_or_else(|| {
            panic!("searching {word:?} did not return {message_id}, but that word appears only in its body")
        });
    assert!(
        hit.excerpt.as_ref().is_some_and(|e| !e.spans.is_empty()),
        "the excerpt must come from the body and highlight the word"
    );

    let conn = mirror
        .take_connection(&account_id)
        .expect("reclaim connection");
    drop(conn);
    let raw = std::fs::read(&db_path).expect("read db");
    assert!(!raw.starts_with(b"SQLite format 3"), "mirror is plaintext");
    assert!(
        !String::from_utf8_lossy(&raw).contains(&subject),
        "the subject is readable in the mirror file"
    );
}
