CREATE TABLE IF NOT EXISTS dedup_runs (
		 run_id TEXT PRIMARY KEY, manifest_sha256 TEXT NOT NULL, started_at TEXT NOT NULL,
		 committed_at TEXT);
CREATE TABLE IF NOT EXISTS memory_id_remaps (
		 old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES memories(id),
		 dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL,
		 old_created_at TEXT NOT NULL, mapped_at TEXT NOT NULL DEFAULT (datetime('now')));
CREATE TABLE IF NOT EXISTS session_id_remaps (
		 old_id TEXT PRIMARY KEY, canonical_id TEXT NOT NULL REFERENCES sessions(session_id),
		 dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL,
		 mapped_at TEXT NOT NULL DEFAULT (datetime('now')));
CREATE TABLE IF NOT EXISTS exchange_id_remaps (
		 old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES exchanges(id),
		 dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL,
		 mapped_at TEXT NOT NULL DEFAULT (datetime('now')));
CREATE TABLE IF NOT EXISTS thinking_block_id_remaps (
		 old_id INTEGER PRIMARY KEY, canonical_id INTEGER NOT NULL REFERENCES thinking_blocks(id),
		 dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL,
		 mapped_at TEXT NOT NULL DEFAULT (datetime('now')));
