CREATE TABLE IF NOT EXISTS plugin_schema (
  singleton           INTEGER PRIMARY KEY CHECK (singleton = 1),
  plugin_name         TEXT NOT NULL UNIQUE,
  schema_version      INTEGER NOT NULL CHECK (schema_version > 0),
  index_version       INTEGER NOT NULL CHECK (index_version >= 0),
  migration_state     TEXT NOT NULL CHECK (migration_state IN ('prepared', 'batch-in-progress', 'verified')),
  verification_digest TEXT,
  prepared_at         TEXT NOT NULL DEFAULT (datetime('now')),
  verified_at         TEXT,
  updated_at          TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS plugin_migrations (
  migration           TEXT PRIMARY KEY,
  destination_table   TEXT NOT NULL,
  migration_state     TEXT NOT NULL CHECK (migration_state IN
                        ('prepared', 'batch-in-progress', 'verified', 'verified-empty')),
  verification_digest TEXT,
  prepared_at         TEXT NOT NULL DEFAULT (datetime('now')),
  verified_at         TEXT,
  updated_at          TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS migration_batches (
  migration           TEXT NOT NULL DEFAULT '',
  batch_id            TEXT NOT NULL,
  destination_table   TEXT NOT NULL DEFAULT '',
  source_database     TEXT NOT NULL,
  source_table        TEXT NOT NULL,
  row_count           INTEGER NOT NULL CHECK (row_count >= 0),
  canonical_digest    TEXT NOT NULL,
  high_water_mark     TEXT NOT NULL,
  committed_at        TEXT NOT NULL DEFAULT (datetime('now')),
  PRIMARY KEY (migration, batch_id)
);

CREATE TABLE IF NOT EXISTS custody_memberships (
  migration           TEXT NOT NULL DEFAULT '',
  source_database     TEXT NOT NULL,
  source_table        TEXT NOT NULL,
  source_key          TEXT NOT NULL,
  destination_table   TEXT NOT NULL,
  destination_key     TEXT NOT NULL,
  canonical_digest    TEXT NOT NULL,
  batch_id            TEXT NOT NULL,
  PRIMARY KEY (migration, source_database, source_table, source_key),
  FOREIGN KEY (migration, batch_id) REFERENCES migration_batches(migration, batch_id)
    DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX IF NOT EXISTS migration_batches_migration
  ON migration_batches(migration);
CREATE INDEX IF NOT EXISTS custody_memberships_destination
  ON custody_memberships(destination_table, destination_key);
CREATE INDEX IF NOT EXISTS custody_memberships_batch
  ON custody_memberships(migration, batch_id);
CREATE INDEX IF NOT EXISTS custody_memberships_migration_destination
  ON custody_memberships(migration, destination_key);
