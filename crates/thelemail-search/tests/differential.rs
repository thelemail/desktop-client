use rusqlite::Connection;
use serde_json::Value;
use thelemail_search::compile::{Folder, Grouping, Label, QueryContext, Sort};
use thelemail_search::engine::{Engine, QueryOptions, Strategy};
use thelemail_search::query::{QuerySnapshot, parse_query};
use thelemail_search::types::SearchDocument;
use thelemail_search::{functions, schema, writer};

fn database(docs: &[SearchDocument]) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    functions::register(&conn).unwrap();
    schema::install(&conn).unwrap();
    for doc in docs {
        writer::put(&conn, doc).unwrap();
    }
    conn
}

fn context(value: &Value, attachment_text: bool) -> QueryContext {
    QueryContext {
        identities: value["identities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect(),
        folders: value["folders"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| Folder {
                id: f["id"].as_str().unwrap().to_owned(),
                path: f["path"].as_str().unwrap().to_owned(),
            })
            .collect(),
        labels: value["labels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| Label {
                id: l["id"].as_str().unwrap().to_owned(),
                name: l["name"].as_str().unwrap().to_owned(),
            })
            .collect(),
        attachment_text,
        exact_folders: false,
    }
}

fn close(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= 1e-9 * a.abs().max(b.abs())
}

#[test]
fn engine_matches_the_web_reference() {
    let fixtures: Value =
        serde_json::from_str(include_str!("../../../fixtures/search/differential.json")).unwrap();
    let snapshot = QuerySnapshot {
        now: fixtures["snapshot"]["now"].as_i64().unwrap(),
        time_zone: fixtures["snapshot"]["timeZone"]
            .as_str()
            .unwrap()
            .to_owned(),
    };
    let corpora: Vec<Vec<SearchDocument>> =
        serde_json::from_value(fixtures["corpora"].clone()).unwrap();
    let databases: Vec<Connection> = corpora.iter().map(|docs| database(docs)).collect();
    let mut engines: Vec<Engine> = databases.iter().map(|_| Engine::new()).collect();
    let cases = fixtures["cases"].as_array().unwrap();
    let mut failures = Vec::new();
    let mut non_empty = 0;
    for case in cases {
        let which = case["corpus"].as_u64().unwrap() as usize;
        let conn = &databases[which];
        let engine = &mut engines[which];
        let input = case["input"].as_str().unwrap();
        let query = parse_query(input, &snapshot).unwrap();
        let ctx = context(
            &fixtures["context"],
            case["attachmentText"].as_bool().unwrap(),
        );
        let options = QueryOptions {
            sort: match case["sort"].as_str().unwrap() {
                "relevance" => Sort::Relevance,
                "newest" => Sort::Newest,
                _ => Sort::Oldest,
            },
            group: if case["group"] == "thread" {
                Grouping::Thread
            } else {
                Grouping::Message
            },
            strategy: if case["strategy"] == "scan" {
                Strategy::Scan
            } else {
                Strategy::Candidates
            },
        };
        let label = format!("{input} {:?}", options);
        let summary = match engine.run(conn, &query, &ctx, options) {
            Ok(summary) => summary,
            Err(err) => {
                failures.push(format!("{label}: {err}"));
                continue;
            }
        };
        let mut got = Vec::new();
        for page in 0..summary.pages {
            got.extend(engine.groups(conn, summary.id, page).unwrap());
        }
        engine.close(conn, summary.id);
        let want = case["groups"].as_array().unwrap();
        if summary.matches != case["matches"].as_i64().unwrap()
            || summary.incomplete != case["incomplete"].as_i64().unwrap()
            || summary.excluded != case["excluded"].as_i64().unwrap()
            || got.len() != want.len()
        {
            failures.push(format!(
                "{label}: matches {} vs {}, incomplete {} vs {}, excluded {} vs {}, groups {} vs {}",
                summary.matches,
                case["matches"],
                summary.incomplete,
                case["incomplete"],
                summary.excluded,
                case["excluded"],
                got.len(),
                want.len()
            ));
            continue;
        }
        if !want.is_empty() {
            non_empty += 1;
        }
        for (g, w) in got.iter().zip(want) {
            let sources = g
                .sources
                .iter()
                .map(|s| format!("{}:{}", s.kind, s.source_id))
                .collect::<Vec<_>>()
                .join(" ");
            let same = g.key == w[0].as_str().unwrap()
                && g.matches == w[1].as_i64().unwrap()
                && i64::from(g.exact) == w[2].as_i64().unwrap()
                && close(g.score, w[3].as_f64().unwrap())
                && sources == w[4].as_str().unwrap();
            if !same {
                failures.push(format!(
                    "{label}: group {} {} {} {} [{sources}] vs {w}",
                    g.key, g.matches, g.exact, g.score
                ));
                break;
            }
        }
    }
    assert!(
        non_empty > cases.len() / 3,
        "only {non_empty} non-empty cases"
    );
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        cases.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
