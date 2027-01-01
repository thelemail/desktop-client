use rusqlite::Connection;

pub const SCHEMA: &str = "
CREATE TABLE search_sources (
    id INTEGER PRIMARY KEY,
    kind INTEGER NOT NULL,
    source_id TEXT NOT NULL,
    content_rev INTEGER NOT NULL,
    metadata_rev INTEGER NOT NULL,
    thread_id TEXT,
    message_id TEXT,
    list_id TEXT,
    date INTEGER NOT NULL,
    size INTEGER NOT NULL,
    flags INTEGER NOT NULL,
    known_flags INTEGER NOT NULL,
    size_version INTEGER NOT NULL DEFAULT 0,
    warnings INTEGER NOT NULL DEFAULT 0,
    UNIQUE (kind, source_id)
);
CREATE INDEX search_sources_date ON search_sources (date DESC, kind, source_id);
CREATE INDEX search_sources_thread ON search_sources (thread_id) WHERE thread_id IS NOT NULL;
CREATE INDEX search_sources_message_id ON search_sources (message_id) WHERE message_id IS NOT NULL;
CREATE INDEX search_sources_list ON search_sources (list_id) WHERE list_id IS NOT NULL;

CREATE TABLE search_participants (
    source INTEGER NOT NULL REFERENCES search_sources (id) ON DELETE CASCADE,
    role INTEGER NOT NULL,
    name TEXT NOT NULL,
    address TEXT NOT NULL,
    domain TEXT NOT NULL
);
CREATE INDEX search_participants_source ON search_participants (source, role, address);
CREATE INDEX search_participants_address ON search_participants (address, role);
CREATE INDEX search_participants_domain ON search_participants (domain, role);

CREATE TABLE search_collections (
    source INTEGER NOT NULL REFERENCES search_sources (id) ON DELETE CASCADE,
    collection_id TEXT NOT NULL,
    type INTEGER NOT NULL,
    PRIMARY KEY (source, collection_id)
) WITHOUT ROWID;
CREATE INDEX search_collections_member ON search_collections (collection_id, source);

CREATE TABLE search_attachments (
    source INTEGER NOT NULL REFERENCES search_sources (id) ON DELETE CASCADE,
    attachment_id TEXT NOT NULL,
    filename TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    inline INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (source, attachment_id)
) WITHOUT ROWID;

CREATE TABLE search_coverage (
    source INTEGER NOT NULL REFERENCES search_sources (id) ON DELETE CASCADE,
    dimension INTEGER NOT NULL,
    state INTEGER NOT NULL,
    PRIMARY KEY (source, dimension)
) WITHOUT ROWID;
CREATE INDEX search_coverage_state ON search_coverage (dimension, state);
CREATE TABLE search_attachment_queue (
    source_id TEXT NOT NULL,
    attachment_id TEXT NOT NULL,
    content_rev INTEGER NOT NULL,
    filename TEXT NOT NULL,
    mime TEXT NOT NULL,
    state INTEGER NOT NULL DEFAULT 0,
    epoch INTEGER NOT NULL DEFAULT 0,
    reason TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0,
    next_at INTEGER NOT NULL DEFAULT 0,
    lease_until INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (source_id, attachment_id)
) WITHOUT ROWID;
CREATE INDEX search_attachment_queue_due ON search_attachment_queue (state, next_at);

CREATE TABLE search_parts (
    id INTEGER PRIMARY KEY,
    source INTEGER NOT NULL REFERENCES search_sources (id) ON DELETE CASCADE,
    field INTEGER NOT NULL,
    attachment_id TEXT,
    locator INTEGER,
    place TEXT,
    text TEXT NOT NULL
);
CREATE INDEX search_parts_source ON search_parts (source);

CREATE TABLE search_literals (
    id INTEGER PRIMARY KEY,
    source INTEGER NOT NULL REFERENCES search_sources (id) ON DELETE CASCADE,
    part INTEGER,
    field INTEGER NOT NULL
);
CREATE INDEX search_literals_source ON search_literals (source);
CREATE INDEX search_literals_part ON search_literals (part) WHERE part IS NOT NULL;

CREATE VIRTUAL TABLE search_parts_fts USING fts5 (
    body,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE VIRTUAL TABLE search_literals_fts USING fts5 (
    body,
    content = '', contentless_delete = 1,
    tokenize = 'trigram case_sensitive 0 remove_diacritics 1'
);

CREATE TABLE search_history (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    query TEXT NOT NULL
);
";

pub const SHARE: &str = "
CREATE TABLE search_artifacts (
    source_id TEXT PRIMARY KEY,
    content_rev INTEGER NOT NULL,
    component_epoch INTEGER NOT NULL,
    extraction_rev INTEGER NOT NULL DEFAULT 0,
    seq INTEGER NOT NULL DEFAULT 0,
    length INTEGER NOT NULL DEFAULT 0,
    state INTEGER NOT NULL,
    reason TEXT,
    upload_at INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE INDEX search_artifacts_state ON search_artifacts (state, upload_at);

CREATE TABLE search_held_claims (
    kind INTEGER NOT NULL,
    source_id TEXT NOT NULL,
    content_rev INTEGER NOT NULL,
    claim_id TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (kind, source_id)
) WITHOUT ROWID;
CREATE INDEX search_held_claims_claim ON search_held_claims (claim_id);
";

pub const SEMANTIC: &str = "
ALTER TABLE search_coverage ADD COLUMN failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_coverage ADD COLUMN reason TEXT;

CREATE TABLE search_passages (
    epoch INTEGER NOT NULL,
    source INTEGER NOT NULL,
    ordinal INTEGER NOT NULL,
    field INTEGER NOT NULL,
    attachment_id TEXT,
    place TEXT,
    vector BLOB NOT NULL,
    PRIMARY KEY (epoch, source, ordinal)
) WITHOUT ROWID;
CREATE INDEX search_passages_source ON search_passages (source);

CREATE TABLE search_passage_refs (
    epoch INTEGER NOT NULL,
    source INTEGER NOT NULL,
    ordinal INTEGER NOT NULL,
    part INTEGER NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    PRIMARY KEY (epoch, source, ordinal, part, start)
) WITHOUT ROWID;
CREATE INDEX search_passage_refs_source ON search_passage_refs (source);

CREATE TABLE search_vector_uploads (
    source INTEGER PRIMARY KEY,
    epoch INTEGER NOT NULL,
    state INTEGER NOT NULL,
    rev INTEGER NOT NULL DEFAULT 0,
    upload_at INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX search_vector_uploads_due ON search_vector_uploads (upload_at) WHERE state = 1;

CREATE TABLE search_vector_index (
    source_id TEXT NOT NULL,
    content_rev INTEGER NOT NULL,
    component_epoch INTEGER NOT NULL,
    extraction_rev INTEGER NOT NULL,
    seq INTEGER NOT NULL,
    state INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (source_id, component_epoch)
) WITHOUT ROWID;
CREATE INDEX search_vector_index_listed ON search_vector_index (source_id, content_rev) WHERE state = 0;

CREATE TABLE search_vector_log (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    source INTEGER NOT NULL
);
";

const OCR: &str = "
ALTER TABLE search_attachment_queue ADD COLUMN ocr_state INTEGER;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_epoch INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_pack TEXT;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_confidence INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_low INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_from INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_to INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_langs TEXT;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_next_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_lease_until INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_pages INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_slice INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE search_attachment_queue ADD COLUMN ocr_local INTEGER NOT NULL DEFAULT 0;
CREATE INDEX search_attachment_queue_ocr_due ON search_attachment_queue (ocr_state, ocr_next_at);
";

const MISSED: &str = "
UPDATE search_attachment_queue
   SET state = 0, next_at = 0, attempts = 0, failures = 0, reason = NULL
 WHERE state = 5 AND reason = 'gone';
";

pub const SCHEMA_VERSION: i64 = 6;
const SHARED_SINCE: i64 = 3;
const SEMANTIC_SINCE: i64 = 4;
const OCR_SINCE: i64 = 5;

pub fn home(conn: &Connection) -> rusqlite::Result<&'static str> {
    let attached: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_database_list WHERE name = 'search')",
        [],
        |r| r.get(0),
    )?;
    Ok(if attached { "search" } else { "main" })
}

pub fn forget_views(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("DROP TABLE IF EXISTS temp.tl_vocab")
}

pub fn install(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prepared {
    Fresh,
    Current,
    Incompatible,
}

pub fn prepare(conn: &Connection) -> rusqlite::Result<Prepared> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 0 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(SHARE)?;
        tx.execute_batch(SEMANTIC)?;
        tx.execute_batch(OCR)?;
        tx.execute_batch("CREATE TABLE search_meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL) WITHOUT ROWID;")?;
        tx.execute(
            "INSERT INTO search_meta (key, value) VALUES ('analyzer_version', ?1)",
            [crate::analysis::ANALYZER_VERSION],
        )?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        return Ok(Prepared::Fresh);
    }
    let analyzer: Option<i64> = conn
        .query_row(
            "SELECT value FROM search_meta WHERE key = 'analyzer_version'",
            [],
            |r| r.get(0),
        )
        .ok();
    if analyzer != Some(crate::analysis::ANALYZER_VERSION) || version > SCHEMA_VERSION {
        return Ok(Prepared::Incompatible);
    }
    if version == SCHEMA_VERSION {
        return Ok(Prepared::Current);
    }
    if version < SHARED_SINCE - 1 {
        return Ok(Prepared::Incompatible);
    }
    let tx = conn.unchecked_transaction()?;
    if version < SHARED_SINCE {
        tx.execute_batch(SHARE)?;
    }
    if version < SEMANTIC_SINCE {
        tx.execute_batch(SEMANTIC)?;
    }
    if version < OCR_SINCE {
        tx.execute_batch(OCR)?;
    }
    tx.execute_batch(MISSED)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(Prepared::Current)
}

pub fn clear(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "INSERT INTO search_parts_fts (search_parts_fts) VALUES ('delete-all');
         INSERT INTO search_literals_fts (search_literals_fts) VALUES ('delete-all');
         DELETE FROM search_sources;
         DELETE FROM search_attachment_queue;
         DELETE FROM search_passage_refs;
         DELETE FROM search_passages;
         DELETE FROM search_vector_uploads;
         DELETE FROM search_vector_index;
         DELETE FROM search_vector_log;
         DELETE FROM search_meta WHERE key IN ('semantic_epoch', 'semantic_model', 'semantic_live', 'semantic_live_model');
         UPDATE search_artifacts SET state = 0 WHERE state IN (1, 4);",
    )
}
