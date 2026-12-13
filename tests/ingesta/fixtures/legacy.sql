CREATE TABLE sessions (
		session_id TEXT PRIMARY KEY, source_agent TEXT, project TEXT,
		started_at TEXT, ended_at TEXT, duration_minutes INTEGER, title TEXT, metadata TEXT);
CREATE TABLE exchanges (
		id INTEGER PRIMARY KEY, session_id TEXT, exchange_number INTEGER,
		is_after_compaction INTEGER, human_text TEXT, agent_text TEXT,
		human_timestamp TEXT, agent_timestamp TEXT, response_latency_ms INTEGER);
CREATE TABLE tool_uses (
		id INTEGER PRIMARY KEY, session_id TEXT, exchange_number INTEGER,
		tool_name TEXT, tool_params_summary TEXT, had_error INTEGER,
		error_message TEXT, initiative_type TEXT);
CREATE TABLE thinking_blocks (
		id INTEGER PRIMARY KEY, session_id TEXT, exchange_number INTEGER,
		position_in_session REAL, depth TEXT, caution_ratio REAL, word_count INTEGER,
		is_after_compaction INTEGER, full_text TEXT);
CREATE TABLE memories (
		id INTEGER PRIMARY KEY, layer TEXT, content TEXT, metadata TEXT, origin TEXT,
		source_agent TEXT, source_session TEXT, source_sequence INTEGER, project TEXT,
		status TEXT, supersedes INTEGER, created_at TEXT);
CREATE TABLE garden_channels (id TEXT PRIMARY KEY, name TEXT);
CREATE TABLE proposals (id INTEGER PRIMARY KEY, kind TEXT, summary TEXT);
CREATE TABLE layer_stats (layer TEXT PRIMARY KEY, count INTEGER);
INSERT INTO sessions VALUES ('legacy-fixture-session', 'claude-code', 'demo',
		'2026-08-01 12:00:00', '2026-08-01 12:01:00', 1, 'legacy fixture',
		'{"source_note":"session kept","legacy-store":{"source_note":"nested kept"}}');
INSERT INTO sessions VALUES ('legacy-overlap-session', 'codex', 'demo',
		'2026-08-01 13:00:00', '2026-08-01 13:01:00', 1, 'overlap fixture', '{}');
INSERT INTO sessions(rowid, session_id, source_agent, project, started_at, title)
		VALUES (101, NULL, 'codex', 'demo', '2026-08-01 14:00:00', 'empty session one');
INSERT INTO sessions(rowid, session_id, source_agent, project, started_at, title)
		VALUES (102, NULL, 'codex', 'demo', '2026-08-01 15:00:00', 'empty session two');
INSERT INTO exchanges VALUES (1, 'legacy-fixture-session', 1, 0, 'count the legacy rows', 'two sessions',
		'2026-08-01T12:00:00Z', '2026-08-01T12:00:04Z', 4000);
INSERT INTO exchanges VALUES (2, 'legacy-overlap-session', 1, 0, 'already here', 'keep this',
		'2026-08-01T13:00:00Z', '2026-08-01T13:00:02Z', 2000);
INSERT INTO exchanges VALUES (3, 'missing-session', 1, 0, 'orphan', 'orphan',
		'2026-08-01T16:00:00Z', '2026-08-01T16:00:01Z', 1000);
INSERT INTO thinking_blocks VALUES (1, 'legacy-fixture-session', 1, 1.0, 'think', 0.1, 2, 0, 'measure first');
INSERT INTO thinking_blocks VALUES (2, 'legacy-overlap-session', 1, 1.0, 'think', 0.2, 2, 0, 'do not enrich');
INSERT INTO thinking_blocks VALUES (3, 'missing-session', 1, 1.0, 'think', 0.2, 1, 0, 'orphan');
INSERT INTO thinking_blocks VALUES (4, 'legacy-fixture-session', 2, 2.0, 'think', 0.3, 2, 0, 'unmatched duplicate');
INSERT INTO thinking_blocks VALUES (5, 'legacy-fixture-session', 2, 2.0, 'think', 0.3, 2, 0, 'unmatched duplicate');
INSERT INTO thinking_blocks VALUES (6, 'legacy-fixture-session', 3, 1.0, 'think', 0.4, 2, 0, 'unmatched third');
INSERT INTO tool_uses VALUES (1, 'legacy-fixture-session', 1, 'exec', 'select 1', 0, NULL, 'reactive');
INSERT INTO tool_uses VALUES (2, 'legacy-overlap-session', 1, 'exec', 'select 2', 0, NULL, 'reactive');
INSERT INTO tool_uses VALUES (3, 'legacy-fixture-session', 99, 'exec', 'select 99', 0, NULL, 'reactive');
INSERT INTO tool_uses VALUES (4, 'missing-session', 1, 'exec', 'orphan', 0, NULL, 'reactive');
INSERT INTO memories VALUES (1, 'handoff', 'synthetic legacy handoff for the next agent', '{"source_note":"memory kept","file_path":"source path"}', 'agent', 'claude-code', 'legacy-fixture-session', 1, 'demo',
		'pending', NULL, '2026-08-01 12:00:00');
INSERT INTO memories VALUES (2, 'feedback', 'synthetic legacy feedback about the ingest route', '{}', 'agent', 'claude-code', 'legacy-fixture-session', 2, 'demo',
		'active', NULL, '2026-08-01 12:00:00');
INSERT INTO memories VALUES (3, 'discovery', 'synthetic legacy discovery', '{}', 'agent',
		'claude-code', 'legacy-fixture-session', 3, 'demo', 'active', 1, '2026-08-01 12:00:00');
INSERT INTO memories VALUES (4, 'handover', 'synthetic legacy handover', '{}', 'agent',
		'claude-code', 'legacy-fixture-session', 4, 'demo', NULL, NULL, NULL);
INSERT INTO memories VALUES (5, 'protocol', 'synthetic legacy protocol', '{}', 'agent',
		'claude-code', 'legacy-fixture-session', 5, 'demo', '', NULL, '');
INSERT INTO memories VALUES (6, 'question', '', '{}', 'agent', 'codex', NULL, 6, 'demo',
		'active', NULL, '2026-08-01 16:00:00');
INSERT INTO garden_channels VALUES ('garden-1', 'synthetic');
INSERT INTO proposals VALUES (1, 'note', 'leave this out');
INSERT INTO layer_stats VALUES ('handoff', 1);
