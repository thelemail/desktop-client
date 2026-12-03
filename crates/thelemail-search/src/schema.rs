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

pub fn install(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)
}

pub fn clear(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "INSERT INTO search_parts_fts (search_parts_fts) VALUES ('delete-all');
         INSERT INTO search_literals_fts (search_literals_fts) VALUES ('delete-all');
         DELETE FROM search_sources;",
    )
}
