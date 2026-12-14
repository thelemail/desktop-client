use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use thelemail_search::compile::{Folder, Grouping, Label, QueryContext, Sort};
use thelemail_search::engine::{Engine, QueryOptions};
use thelemail_search::query::{QuerySnapshot, parse_query};
use thelemail_search::types::{
    Collection, CollectionType, Part, Participant, SearchDocument, coverage, dimension, field,
    flag, kind, role,
};
use thelemail_search::{functions, schema, writer};

fn sources() -> usize {
    std::env::var("SEARCH_PERF_SOURCES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000)
}
const WORDS: &[&str] = &[
    "alpha",
    "beta",
    "gamma",
    "delta",
    "invoice",
    "receipt",
    "hotel",
    "flight",
    "budget",
    "forecast",
    "renewal",
    "contract",
    "review",
    "meeting",
    "agenda",
    "minutes",
    "café",
    "résumé",
    "zürich",
    "plumber",
    "estimate",
    "bathroom",
    "project",
    "launch",
    "design",
    "travel",
    "family",
    "dinner",
    "school",
    "garden",
    "insurance",
    "mortgage",
    "tax",
    "payroll",
    "server",
    "deploy",
    "release",
    "ticket",
    "support",
    "customer",
    "order",
    "shipping",
    "refund",
    "photo",
];
const VOCABULARY: usize = 50_000;
const PEOPLE: &[(&str, &str)] = &[
    ("Ada Calloway", "ada@calloway.test"),
    ("Bram Calloway", "bram@calloway.test"),
    ("Cleo Marsh", "cleo.marsh@calloway.test"),
    ("Newsletter", "news@example.test"),
    ("Dorian Ashby", "dorian@ashby.test"),
];

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn pick<'a, T>(&mut self, list: &'a [T]) -> &'a T {
        &list[(self.next() % list.len() as u64) as usize]
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn rare(&mut self) -> String {
        const SYLLABLES: &[&str] = &[
            "ka", "lo", "mi", "ren", "tu", "sa", "vor", "el", "dan", "pi", "qu", "nes",
        ];
        let mut n = (VOCABULARY as f64).powf(self.unit()) as usize;
        let mut word = String::new();
        loop {
            word.push_str(SYLLABLES[n % SYLLABLES.len()]);
            n /= SYLLABLES.len();
            if n == 0 {
                break;
            }
        }
        word
    }

    fn sentence(&mut self, words: usize, common: usize) -> String {
        let mut out: Vec<String> = (0..words).map(|_| self.rare()).collect();
        for _ in 0..common {
            let at = (self.next() % words as u64) as usize;
            out[at] = (*self.pick(WORDS)).to_owned();
        }
        out.join(" ")
    }
}

fn corpus(conn: &Connection) {
    let mut r = Random(0x9e37_79b9_7f4a_7c15);
    conn.execute_batch("BEGIN").unwrap();
    for i in 0..sources() {
        let (name, address) = *r.pick(PEOPLE);
        let (to_name, to_address) = *r.pick(PEOPLE);
        let starred = r.next().is_multiple_of(10);
        let labelled = r.next().is_multiple_of(8);
        let doc = SearchDocument {
            kind: kind::MESSAGE,
            source_id: format!("m{i:06}"),
            content_revision: 2,
            metadata_revision: 1,
            thread_id: Some(format!("t{}", i / 3)),
            message_id: Some(format!("<{i}@mail.calloway.test>")),
            list_id: None,
            date: 1_700_000_000_000 + i as i64 * 60_000,
            size: 1_000 + (r.next() % 2_000_000) as i64,
            flags: flag::INBOX | if starred { flag::STARRED } else { 0 },
            known_flags: flag::ALL,
            collections: if labelled {
                vec![Collection {
                    id: "l-travel".into(),
                    kind: CollectionType::Label,
                }]
            } else {
                Vec::new()
            },
            subject: Some(r.sentence(6, 1)),
            participants: vec![
                Participant {
                    role: role::FROM,
                    name: name.into(),
                    address: address.into(),
                },
                Participant {
                    role: role::TO,
                    name: to_name.into(),
                    address: to_address.into(),
                },
            ],
            attachments: Vec::new(),
            parts: vec![Part {
                field: field::BODY,
                text: r.sentence(80, 4),
                attachment_id: None,
                locator: None,
                place: None,
            }],
            coverage: BTreeMap::from([
                (dimension::METADATA, coverage::COMPLETE),
                (dimension::BODY, coverage::COMPLETE),
            ]),
            size_version: Some(1),
            warnings: 0,
        };
        writer::put(conn, &doc).unwrap();
    }
    conn.execute_batch("COMMIT").unwrap();
}

#[test]
#[ignore = "seeds 100k messages; run with --release --ignored"]
fn preview_stays_under_fifty_milliseconds_on_a_large_mirror() {
    let dir = std::env::temp_dir().join(format!("thelemail-search-perf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("perf.db");
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    conn.pragma_update(None, "temp_store", "MEMORY").unwrap();
    functions::register(&conn).unwrap();
    schema::prepare(&conn).unwrap();
    let seeded = Instant::now();
    corpus(&conn);
    eprintln!("seeded {} in {:?}", sources(), seeded.elapsed());

    let ctx = QueryContext {
        identities: vec!["ada@calloway.test".into()],
        folders: vec![Folder {
            id: "f-projects".into(),
            path: "Projects".into(),
        }],
        labels: vec![Label {
            id: "l-travel".into(),
            name: "Travel".into(),
        }],
        attachment_text: false,
        exact_folders: false,
    };
    let snapshot = QuerySnapshot {
        now: 1_800_000_000_000,
        time_zone: "UTC".into(),
    };
    let queries = [
        "zürich",
        "pl",
        "plumb*",
        "invoice hotel",
        "from:ada@calloway.test budget",
        "\"plumber estimate\"",
        "budget OR forecast",
        "meeting -agenda",
        "label:travel refund",
        "is:starred",
        "from:cleo",
        "subject:launch",
    ];
    let mut engine = Engine::new();
    let mut worst = Duration::ZERO;
    for input in queries {
        let mut times = Vec::new();
        for _ in 0..5 {
            let started = Instant::now();
            let query = parse_query(input, &snapshot).unwrap();
            let summary = engine
                .run(
                    &conn,
                    &query,
                    &ctx,
                    QueryOptions::new(Sort::Relevance, Grouping::Thread),
                )
                .unwrap();
            let rows = engine.page(&conn, summary.id, 0).unwrap();
            let _ = rows.into_iter().take(6).count();
            engine.close(&conn, summary.id);
            times.push(started.elapsed());
        }
        times.sort();
        let median = times[times.len() / 2];
        eprintln!(
            "{input:32} median {median:?} max {:?}",
            times[times.len() - 1]
        );
        worst = worst.max(median);
    }
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        worst < Duration::from_millis(50),
        "slowest median preview took {worst:?}"
    );
}
