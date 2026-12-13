	CREATE TABLE IF NOT EXISTS dedup_runs (
		run_id TEXT PRIMARY KEY, manifest_sha256 TEXT NOT NULL, started_at TEXT NOT NULL, committed_at TEXT
	);
	CREATE TABLE IF NOT EXISTS session_id_remaps (
		old_id TEXT PRIMARY KEY, canonical_id TEXT NOT NULL REFERENCES sessions(session_id),
		dedup_run_id TEXT NOT NULL REFERENCES dedup_runs(run_id), payload_sha256 TEXT NOT NULL,
		mapped_at TEXT NOT NULL DEFAULT (datetime('now'))
	);
	INSERT OR IGNORE INTO dedup_runs VALUES (
		'desktop-rewind/' || $digest, $digest, datetime('now'), datetime('now')
	);
	UPDATE session_id_remaps SET canonical_id = $child WHERE canonical_id = $parent;
	INSERT INTO session_id_remaps (old_id, canonical_id, dedup_run_id, payload_sha256)
	VALUES ($parent, $child, 'desktop-rewind/' || $digest, $payload)
	ON CONFLICT(old_id) DO UPDATE SET canonical_id = excluded.canonical_id;

	UPDATE sessions AS c SET metadata = json_patch(c.metadata, json_object(
		'desktop_rewind_parents', json_patch(
			COALESCE((SELECT json_extract(metadata, '$.desktop_rewind_parents')
				FROM sessions WHERE session_id = $parent AND json_valid(metadata)), '{}'),
			json_object(CASE WHEN substr($parent, 1, length(c.machine) + 1) = c.machine || '/'
				THEN substr($parent, length(c.machine) + 2) ELSE $parent END, json('true'))),
		'desktop_rewind_tail', COALESCE(json_extract(c.metadata, '$.desktop_rewind_tail'),
			(SELECT MIN(new_number) FROM rewind_turns WHERE keep_id IS NULL))))
	WHERE c.session_id = $child;

	DELETE FROM tool_uses AS p WHERE p.session_id = $parent AND EXISTS (
		SELECT 1 FROM tool_uses c
		WHERE c.session_id = $child
			AND c.exchange_number IS (SELECT MIN(new_number) FROM rewind_turns WHERE old_number = p.exchange_number)
			AND c.tool_name IS p.tool_name AND c.tool_params_summary IS p.tool_params_summary
			AND c.had_error IS p.had_error AND c.error_message IS p.error_message AND c.initiative_type IS p.initiative_type
	);
	UPDATE tool_uses AS p SET session_id = $child,
		exchange_number = (SELECT MIN(new_number) FROM rewind_turns WHERE old_number = p.exchange_number)
	WHERE session_id = $parent;
	DELETE FROM thinking_blocks WHERE session_id = $parent;
	DELETE FROM exchanges WHERE id IN (SELECT old_id FROM rewind_turns WHERE keep_id IS NOT NULL);
	UPDATE exchanges AS p SET session_id = $child,
		exchange_number = (SELECT new_number FROM rewind_turns WHERE old_id = p.id)
	WHERE session_id = $parent;
	UPDATE memories SET source_session = $child WHERE source_session = $parent;
	DELETE FROM sessions WHERE session_id = $parent;
	DROP TABLE rewind_turns;
