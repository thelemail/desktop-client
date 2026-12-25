use rusqlite::{Connection, Transaction};

use crate::db::StoreError;

pub struct Migration {
    pub version: i32,
    pub name: &'static str,
    pub up: fn(&Transaction) -> rusqlite::Result<()>,
}

pub static MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial",
        up: m0001_initial,
    },
    Migration {
        version: 2,
        name: "delivered_to",
        up: m0002_delivered_to,
    },
    Migration {
        version: 3,
        name: "signature_facts",
        up: m0003_signature_facts,
    },
    Migration {
        version: 4,
        name: "custom_folders",
        up: m0004_custom_folders,
    },
    Migration {
        version: 5,
        name: "returns_to_archive",
        up: m0005_returns_to_archive,
    },
    Migration {
        version: 6,
        name: "attested_sender",
        up: m0006_attested_sender,
    },
    Migration {
        version: 7,
        name: "reply_to",
        up: m0007_reply_to,
    },
    Migration {
        version: 8,
        name: "avatars",
        up: m0008_avatars,
    },
    Migration {
        version: 9,
        name: "directory_seen",
        up: m0009_directory_seen,
    },
    Migration {
        version: 10,
        name: "tlog_state",
        up: m0010_tlog_state,
    },
    Migration {
        version: 11,
        name: "message_trust",
        up: m0011_message_trust,
    },
    Migration {
        version: 12,
        name: "mail_collections",
        up: m0012_mail_collections,
    },
    Migration {
        version: 13,
        name: "attachment_pointers",
        up: m0013_attachment_pointers,
    },
    Migration {
        version: 14,
        name: "directory_scoped_pins",
        up: m0014_directory_scoped_pins,
    },
    Migration {
        version: 15,
        name: "pending_drafts",
        up: m0015_pending_drafts,
    },
    Migration {
        version: 16,
        name: "search_index",
        up: m0016_search_index,
    },
    Migration {
        version: 17,
        name: "import_files",
        up: m0017_import_files,
    },
    Migration {
        version: 18,
        name: "search_moves_out",
        up: m0018_search_moves_out,
    },
    Migration {
        version: 19,
        name: "body_failures",
        up: m0019_body_failures,
    },
    Migration {
        version: 20,
        name: "account_head_mark",
        up: m0020_account_head_mark,
    },
];

pub fn migrate(conn: &Connection) -> Result<(), StoreError> {
    let from: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let supported = MIGRATIONS.last().map_or(0, |m| m.version);

    if from > supported {
        return Err(StoreError::FromNewerVersion {
            found: from,
            supported,
        });
    }

    for migration in MIGRATIONS.iter().filter(|m| m.version > from) {
        let tx = conn.unchecked_transaction()?;
        (migration.up)(&tx)?;
        tx.pragma_update(None, "user_version", migration.version)?;
        tx.commit()?;
    }
    Ok(())
}

fn m0002_delivered_to(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch("ALTER TABLE messages ADD COLUMN delivered_to TEXT NOT NULL DEFAULT '';")
}

fn m0004_custom_folders(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE messages ADD COLUMN folder_id TEXT;
         CREATE INDEX ix_msg_folder_time ON messages(folder_id, stored_at DESC, id DESC) \
           WHERE folder_id IS NOT NULL AND deleted = 0;",
    )
}

fn m0005_returns_to_archive(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE messages ADD COLUMN returns_to_archive INTEGER NOT NULL DEFAULT 0;",
    )
}

fn m0006_attested_sender(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE messages ADD COLUMN attested_sender_address TEXT;
         UPDATE sync_state SET cursor = NULL;",
    )
}

fn m0007_reply_to(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE messages ADD COLUMN reply_to_json TEXT NOT NULL DEFAULT '[]';
         UPDATE sync_state SET cursor = NULL;",
    )
}

fn m0009_directory_seen(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE directory_seen (
           address         TEXT PRIMARY KEY,
           version         INTEGER NOT NULL,
           key_fingerprint TEXT NOT NULL,
           account_id      TEXT,
           first_seen_at   INTEGER NOT NULL,
           last_seen_at    INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE directory_own_seen (
           address         TEXT PRIMARY KEY,
           version         INTEGER NOT NULL,
           key_fingerprint TEXT NOT NULL,
           account_id      TEXT,
           first_seen_at   INTEGER NOT NULL,
           last_seen_at    INTEGER NOT NULL
         ) WITHOUT ROWID;",
    )
}

fn m0014_directory_scoped_pins(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE directory_seen ADD COLUMN pq_key_fingerprint TEXT;
         ALTER TABLE directory_seen ADD COLUMN identity_epoch INTEGER;
         ALTER TABLE directory_seen ADD COLUMN identity_revision INTEGER;
         ALTER TABLE directory_own_seen ADD COLUMN pq_key_fingerprint TEXT;
         ALTER TABLE directory_own_seen ADD COLUMN identity_epoch INTEGER;
         ALTER TABLE directory_own_seen ADD COLUMN identity_revision INTEGER;",
    )
}

fn m0015_pending_drafts(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE pending_drafts (
           draft_id   TEXT PRIMARY KEY,
           doc        TEXT NOT NULL,
           files      TEXT,
           changed    INTEGER NOT NULL,
           revision   INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         ) WITHOUT ROWID;",
    )
}

fn m0017_import_files(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE import_files (
           id           TEXT PRIMARY KEY,
           name         TEXT NOT NULL,
           size         INTEGER NOT NULL,
           content_hash TEXT NOT NULL,
           bytes        BLOB,
           status       TEXT NOT NULL,
           error        TEXT,
           message_id   TEXT,
           added_at     INTEGER NOT NULL,
           updated_at   INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE INDEX import_files_added ON import_files (added_at, id);",
    )
}

fn m0016_search_index(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "DROP TRIGGER IF EXISTS trg_search_docs_ai;
         DROP TRIGGER IF EXISTS trg_search_docs_ad;
         DROP TRIGGER IF EXISTS trg_search_docs_au;
         DROP TABLE IF EXISTS message_fts;
         DROP TABLE IF EXISTS search_docs;",
    )?;
    thelemail_search::schema::install(tx)?;
    tx.execute_batch(
        "CREATE TRIGGER trg_messages_search_ad AFTER DELETE ON messages BEGIN
           DELETE FROM search_parts_fts WHERE rowid IN (
             SELECT p.id FROM search_parts p JOIN search_sources s ON s.id = p.source
             WHERE s.kind = 1 AND s.source_id = old.id);
           DELETE FROM search_literals_fts WHERE rowid IN (
             SELECT l.id FROM search_literals l JOIN search_sources s ON s.id = l.source
             WHERE s.kind = 1 AND s.source_id = old.id);
           DELETE FROM search_sources WHERE kind = 1 AND source_id = old.id;
         END;
         CREATE TRIGGER trg_messages_search_tombstone AFTER UPDATE OF deleted ON messages
         WHEN new.deleted = 1 AND old.deleted = 0 BEGIN
           DELETE FROM search_parts_fts WHERE rowid IN (
             SELECT p.id FROM search_parts p JOIN search_sources s ON s.id = p.source
             WHERE s.kind = 1 AND s.source_id = old.id);
           DELETE FROM search_literals_fts WHERE rowid IN (
             SELECT l.id FROM search_literals l JOIN search_sources s ON s.id = l.source
             WHERE s.kind = 1 AND s.source_id = old.id);
           DELETE FROM search_sources WHERE kind = 1 AND source_id = old.id;
         END;
         ALTER TABLE messages ADD COLUMN participants_json TEXT NOT NULL DEFAULT '[]';
         DELETE FROM bodies;
         UPDATE sync_state SET cursor = NULL;",
    )
}

fn m0020_account_head_mark(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE account_head_mark (
           account_id     TEXT PRIMARY KEY,
           state_revision INTEGER NOT NULL,
           mark           TEXT NOT NULL
         ) WITHOUT ROWID;",
    )
}

fn m0019_body_failures(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE body_failures (
           rowid    INTEGER PRIMARY KEY,
           failures INTEGER NOT NULL DEFAULT 0,
           reason   TEXT NOT NULL DEFAULT ''
         );",
    )
}

fn m0018_search_moves_out(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "DROP TRIGGER IF EXISTS trg_messages_search_ad;
         DROP TRIGGER IF EXISTS trg_messages_search_tombstone;
         DROP TABLE IF EXISTS search_parts_fts;
         DROP TABLE IF EXISTS search_literals_fts;
         DROP TABLE IF EXISTS search_history;
         DROP TABLE IF EXISTS search_literals;
         DROP TABLE IF EXISTS search_parts;
         DROP TABLE IF EXISTS search_coverage;
         DROP TABLE IF EXISTS search_attachments;
         DROP TABLE IF EXISTS search_collections;
         DROP TABLE IF EXISTS search_participants;
         DROP TABLE IF EXISTS search_sources;
         DROP TABLE IF EXISTS search_attachment_queue;
         CREATE TABLE search_dirty (id TEXT PRIMARY KEY);",
    )
}

fn m0010_tlog_state(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE tlog_state (
           origin     TEXT PRIMARY KEY,
           tree_size  INTEGER NOT NULL,
           root_hash  BLOB NOT NULL,
           updated_at INTEGER NOT NULL
         ) WITHOUT ROWID;",
    )
}

fn m0011_message_trust(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE messages ADD COLUMN auth_spf TEXT;
         ALTER TABLE messages ADD COLUMN auth_dkim TEXT;
         ALTER TABLE messages ADD COLUMN auth_dmarc TEXT;
         ALTER TABLE messages ADD COLUMN signature_verdict TEXT;
         ALTER TABLE messages ADD COLUMN signature_key_fp TEXT;
         ALTER TABLE messages ADD COLUMN signature_signed_at INTEGER;
         ALTER TABLE messages ADD COLUMN signature_retired_at INTEGER;
         ALTER TABLE messages ADD COLUMN trust_tier TEXT;
         ALTER TABLE messages ADD COLUMN trust_at INTEGER;
         CREATE INDEX ix_messages_sender_address ON messages(sender_address);
         UPDATE sync_state SET cursor = NULL;",
    )
}

fn m0012_mail_collections(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE mail_collections (
           id          TEXT PRIMARY KEY,
           kind        TEXT NOT NULL,
           parent_id   TEXT,
           position    REAL NOT NULL,
           rev         INTEGER NOT NULL,
           sealed_meta TEXT NOT NULL,
           updated_at  TEXT NOT NULL
         ) WITHOUT ROWID;",
    )
}

fn m0013_attachment_pointers(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "DELETE FROM attachment_blobs;
         DELETE FROM attachments;
         ALTER TABLE attachments ADD COLUMN pointer_path TEXT NOT NULL DEFAULT '';
         ALTER TABLE attachments ADD COLUMN pointer_size INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE attachments ADD COLUMN pointer_sha256 TEXT;
         ALTER TABLE attachments ADD COLUMN key_fingerprint TEXT;
         ALTER TABLE attachments ADD COLUMN header_loaded INTEGER NOT NULL DEFAULT 0;",
    )
}

fn m0008_avatars(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE messages ADD COLUMN bimi_domain TEXT NOT NULL DEFAULT '';
         CREATE TABLE avatar_cache (
           kind        TEXT NOT NULL,
           key         TEXT NOT NULL,
           source      TEXT NOT NULL DEFAULT '',
           format      TEXT NOT NULL DEFAULT '',
           bytes       BLOB,
           checked_at  INTEGER NOT NULL,
           last_access INTEGER NOT NULL,
           PRIMARY KEY (kind, key)
         );
         CREATE INDEX ix_avatar_cache_lru ON avatar_cache(last_access);",
    )
}

fn m0003_signature_facts(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE messages ADD COLUMN encrypted INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE messages ADD COLUMN signer_key_fingerprint TEXT;
         ALTER TABLE messages ADD COLUMN signer_delegation_id TEXT;",
    )
}

fn m0001_initial(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        r#"
CREATE TABLE schema_meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE messages (
  rowid                  INTEGER PRIMARY KEY,
  id                     TEXT NOT NULL UNIQUE,
  direction              TEXT NOT NULL,
  source                 TEXT NOT NULL DEFAULT '',
  mailbox_state          TEXT NOT NULL,
  starred                INTEGER NOT NULL DEFAULT 0,
  read                   INTEGER NOT NULL DEFAULT 0,
  snoozed_until          TEXT,
  stored_at              TEXT NOT NULL,
  updated_at             TEXT,
  body_size_bytes        INTEGER NOT NULL DEFAULT 0,
  attachment_count       INTEGER NOT NULL DEFAULT 0,
  thread_root_id         TEXT,
  thread_count           INTEGER,
  external_message_id    TEXT,
  in_reply_to            TEXT,
  references_json        TEXT NOT NULL DEFAULT '[]',
  labels_json            TEXT NOT NULL DEFAULT '[]',
  signature_status       TEXT,
  subject                TEXT NOT NULL DEFAULT '',
  sender_display         TEXT NOT NULL DEFAULT '',
  sender_address         TEXT NOT NULL DEFAULT '',
  recipients_json        TEXT NOT NULL DEFAULT '[]',
  snippet                TEXT NOT NULL DEFAULT '',
  display_date           TEXT NOT NULL DEFAULT '',
  preview_state          TEXT NOT NULL DEFAULT 'pending',
  dirty                  INTEGER NOT NULL DEFAULT 0,
  deleted                INTEGER NOT NULL DEFAULT 0,
  synced_at              TEXT NOT NULL
);

CREATE INDEX ix_msg_mailbox_time ON messages(mailbox_state, stored_at DESC, id DESC) WHERE deleted = 0;
CREATE INDEX ix_msg_thread ON messages(COALESCE(thread_root_id, id), stored_at) WHERE deleted = 0;
CREATE INDEX ix_msg_starred ON messages(stored_at DESC) WHERE starred = 1 AND deleted = 0;
CREATE INDEX ix_msg_unread ON messages(mailbox_state, stored_at DESC) WHERE read = 0 AND deleted = 0;
CREATE INDEX ix_msg_dirty ON messages(rowid) WHERE dirty = 1;

CREATE TABLE search_docs (
  rowid      INTEGER PRIMARY KEY REFERENCES messages(rowid) ON DELETE CASCADE,
  subject    TEXT NOT NULL DEFAULT '',
  sender     TEXT NOT NULL DEFAULT '',
  recipients TEXT NOT NULL DEFAULT '',
  snippet    TEXT NOT NULL DEFAULT '',
  body       TEXT NOT NULL DEFAULT ''
);

CREATE VIRTUAL TABLE message_fts USING fts5(
  subject, sender, recipients, snippet, body,
  content       = 'search_docs',
  content_rowid = 'rowid',
  tokenize      = 'unicode61 remove_diacritics 2',
  prefix        = '2 3'
);

CREATE TRIGGER trg_search_docs_ai AFTER INSERT ON search_docs BEGIN
  INSERT INTO message_fts(rowid, subject, sender, recipients, snippet, body)
  VALUES (new.rowid, new.subject, new.sender, new.recipients, new.snippet, new.body);
END;

CREATE TRIGGER trg_search_docs_ad AFTER DELETE ON search_docs BEGIN
  INSERT INTO message_fts(message_fts, rowid, subject, sender, recipients, snippet, body)
  VALUES ('delete', old.rowid, old.subject, old.sender, old.recipients, old.snippet, old.body);
END;

CREATE TRIGGER trg_search_docs_au AFTER UPDATE ON search_docs BEGIN
  INSERT INTO message_fts(message_fts, rowid, subject, sender, recipients, snippet, body)
  VALUES ('delete', old.rowid, old.subject, old.sender, old.recipients, old.snippet, old.body);
  INSERT INTO message_fts(rowid, subject, sender, recipients, snippet, body)
  VALUES (new.rowid, new.subject, new.sender, new.recipients, new.snippet, new.body);
END;

CREATE TABLE bodies (
  rowid       INTEGER PRIMARY KEY REFERENCES messages(rowid) ON DELETE CASCADE,
  mime        BLOB,
  html        TEXT,
  plain_text  TEXT,
  size_bytes  INTEGER NOT NULL DEFAULT 0,
  last_access TEXT NOT NULL
);
CREATE INDEX ix_bodies_lru ON bodies(last_access);

CREATE TABLE attachments (
  id             TEXT PRIMARY KEY,
  message_rowid  INTEGER NOT NULL REFERENCES messages(rowid) ON DELETE CASCADE,
  ordinal        INTEGER NOT NULL DEFAULT 0,
  filename       TEXT NOT NULL DEFAULT '',
  content_type   TEXT NOT NULL DEFAULT '',
  disposition    TEXT NOT NULL DEFAULT 'attachment',
  content_id     TEXT,
  plaintext_size INTEGER NOT NULL DEFAULT 0,
  is_inline      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX ix_att_msg ON attachments(message_rowid, ordinal);

CREATE TABLE attachment_blobs (
  id          TEXT PRIMARY KEY REFERENCES attachments(id) ON DELETE CASCADE,
  bytes       BLOB NOT NULL,
  size_bytes  INTEGER NOT NULL,
  last_access TEXT NOT NULL
);
CREATE INDEX ix_attblob_lru ON attachment_blobs(last_access);

CREATE TABLE sync_state (
  scope            TEXT PRIMARY KEY,
  cursor           TEXT,
  delta_token      TEXT,
  backfill_done    INTEGER NOT NULL DEFAULT 0,
  oldest_stored_at TEXT,
  date_floor       TEXT,
  last_full_sweep  TEXT
);

CREATE TABLE outbox (
  id              INTEGER PRIMARY KEY AUTOINCREMENT,
  message_id      TEXT NOT NULL,
  op              TEXT NOT NULL,
  payload_json    TEXT NOT NULL DEFAULT '{}',
  idempotency_key TEXT NOT NULL UNIQUE,
  attempts        INTEGER NOT NULL DEFAULT 0,
  next_attempt_at TEXT NOT NULL,
  last_error      TEXT,
  created_at      TEXT NOT NULL
);
CREATE INDEX ix_outbox_due ON outbox(next_attempt_at);

CREATE TABLE mailbox_counts (
  scope      TEXT PRIMARY KEY,
  total      INTEGER NOT NULL DEFAULT 0,
  unread     INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL
);
"#,
    )
}
