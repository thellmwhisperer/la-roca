CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE chunks(
			id INTEGER PRIMARY KEY,
			source_kind TEXT NOT NULL,
			source_id TEXT NOT NULL,
			text_column TEXT NOT NULL DEFAULT '',
			chunk_index INTEGER NOT NULL,
			fingerprint TEXT NOT NULL,
			source_fingerprint TEXT NOT NULL DEFAULT '',
			locator TEXT NOT NULL,
			updated_at TEXT NOT NULL DEFAULT (datetime('now')),
			UNIQUE(source_kind, source_id, text_column, chunk_index)
		);
CREATE TABLE sources(
			source_kind TEXT NOT NULL,
			source_id TEXT NOT NULL,
			raw_source_id TEXT NOT NULL,
			source_fingerprint TEXT NOT NULL,
			chunk_count INTEGER NOT NULL,
			updated_at TEXT NOT NULL DEFAULT (datetime('now')),
			PRIMARY KEY(source_kind, source_id)
		);
CREATE INDEX sources_content
			ON sources(source_kind, raw_source_id, source_fingerprint);
CREATE TABLE "embeddings_info" (key text primary key, value any);
CREATE TABLE "embeddings_chunks"(chunk_id INTEGER PRIMARY KEY AUTOINCREMENT,size INTEGER NOT NULL,validity BLOB NOT NULL,rowids BLOB NOT NULL);
CREATE TABLE "embeddings_rowids"(rowid INTEGER PRIMARY KEY AUTOINCREMENT,id,chunk_id INTEGER,chunk_offset INTEGER);
CREATE TABLE "embeddings_vector_chunks00"(rowid PRIMARY KEY,vectors BLOB NOT NULL);
CREATE TABLE "ann_embeddings_info" (key text primary key, value any);
CREATE TABLE "ann_embeddings_chunks"(chunk_id INTEGER PRIMARY KEY AUTOINCREMENT,size INTEGER NOT NULL,validity BLOB NOT NULL,rowids BLOB NOT NULL);
CREATE TABLE "ann_embeddings_rowids"(rowid INTEGER PRIMARY KEY AUTOINCREMENT,id,chunk_id INTEGER,chunk_offset INTEGER);
CREATE TABLE "ann_embeddings_vector_chunks00"(rowid PRIMARY KEY,vectors BLOB NOT NULL);
