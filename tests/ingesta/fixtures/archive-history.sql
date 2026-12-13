PRAGMA foreign_keys=OFF;
INSERT INTO sessions(session_id, source_agent, title, started_at, metadata)
			VALUES ('sess-1', 'claude', 'diet fixture', '2026-08-01T10:00:00Z', '{}');
INSERT INTO exchanges(session_id, exchange_number, human_text, agent_text)
			VALUES ('sess-1', 1, 'diet prompt', 'diet answer');
INSERT INTO thinking_blocks(session_id, exchange_number, position_in_session, word_count, full_text)
			VALUES ('sess-1', 1, 1, 2, 'diet thought');
INSERT INTO tool_uses(session_id, exchange_number, tool_name)
			VALUES ('sess-1', 1, 'Read');
DROP VIEW IF EXISTS exchange_version_memberships;
DROP VIEW IF EXISTS thinking_block_version_memberships;
DROP TABLE IF EXISTS exchange_versions_fts;
DROP TABLE IF EXISTS thinking_block_versions_fts;
DROP TABLE IF EXISTS exchange_versions;
DROP TABLE IF EXISTS thinking_block_versions;
CREATE TABLE exchange_versions (
			id INTEGER PRIMARY KEY AUTOINCREMENT,
			version_digest TEXT NOT NULL UNIQUE,
			session_id TEXT NOT NULL,
			exchange_number INTEGER,
			is_after_compaction INTEGER,
			human_text TEXT,
			agent_text TEXT,
			human_timestamp TEXT,
			agent_timestamp TEXT,
			response_latency_ms INTEGER,
			model TEXT, provider TEXT,
			tokens_in INTEGER, tokens_out INTEGER, tokens_reasoning INTEGER, cost_usd REAL,
			observed_at TEXT);
CREATE TABLE thinking_block_versions (
			id INTEGER PRIMARY KEY AUTOINCREMENT,
			version_digest TEXT NOT NULL UNIQUE,
			session_id TEXT NOT NULL,
			exchange_number INTEGER,
			position_in_session REAL,
			depth TEXT,
			caution_ratio REAL,
			word_count INTEGER,
			is_after_compaction INTEGER,
			full_text TEXT,
			observed_at TEXT);
INSERT INTO session_versions (version_digest, session_id, observed_at)
			VALUES ('eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', 'sess-1', '2001-02-03T04:05:06Z');
INSERT INTO exchange_versions
			(version_digest, session_id, exchange_number, human_text, agent_text, observed_at)
			VALUES ('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'sess-1', 1, 'diet prompt', 'diet answer',
			        '2001-02-03T04:05:06Z');
INSERT INTO tool_use_versions
			(version_digest, session_id, exchange_number, tool_name, observed_at)
			VALUES ('ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff', 'sess-1', 1, 'Read',
			        '2001-02-03T04:05:06Z');
INSERT INTO thinking_block_versions
			(version_digest, session_id, exchange_number, word_count, full_text, observed_at)
			VALUES ('bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 'sess-1', 1, 2, 'diet thought',
			        '2001-02-03T04:05:06Z');
CREATE VIRTUAL TABLE exchange_versions_fts USING fts5(
			human_text, agent_text, content='exchange_versions', content_rowid='id');
INSERT INTO exchange_versions_fts(exchange_versions_fts) VALUES ('rebuild');
INSERT INTO custody_memberships
			(migration, source_database, source_table, source_key, destination_table,
			 destination_key, canonical_digest, batch_id)
			VALUES ('corpus-archive-exchanges', 'core', 'exchanges', 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc',
			        'exchange_versions', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
			        'dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd', 'batch-1');
INSERT INTO corpus_source_rows
			(source_database, source_table, source_key, destination_table, version_digest,
			 source_row_id, session_id, exchange_number, occurrence_ordinal)
			VALUES ('core', 'exchanges', 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc', 'exchange_versions',
			        'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1, 'sess-1', 1, 0);
