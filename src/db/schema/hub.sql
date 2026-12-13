CREATE TEMP VIEW memories AS SELECT id AS rowid, id, layer, content, metadata, origin,
			source_agent, source_model, source_surface, source_session, source_sequence,
			project, status, supersedes, created_at
		 FROM plugin_roca_ops.memory_compatibility WHERE source_database = 'core';
CREATE TEMP VIEW sessions AS SELECT rowid AS rowid, session_id, source_agent, project, started_at,
			ended_at, duration_minutes, title, metadata, source_surface
		 FROM plugin_roca_corpus.sessions;
CREATE TEMP VIEW exchanges AS SELECT id AS rowid, id, session_id,
			exchange_number, is_after_compaction, human_text, agent_text, human_timestamp,
			agent_timestamp, response_latency_ms, model, provider, tokens_in, tokens_out,
			tokens_reasoning, cost_usd
		 FROM plugin_roca_corpus.exchanges;
CREATE TEMP VIEW tool_uses AS SELECT id, session_id,
			exchange_number, tool_name, tool_params_summary, had_error, error_message,
			initiative_type
		 FROM plugin_roca_corpus.tool_uses;
CREATE TEMP VIEW thinking_blocks AS SELECT id AS rowid, id, session_id,
			exchange_number, position_in_session, depth, caution_ratio, word_count,
			is_after_compaction, full_text
		 FROM plugin_roca_corpus.thinking_blocks;
CREATE TEMP VIEW ingest_file_state AS SELECT path, source_kind, source_agent,
			project, fingerprint, last_synced_at, last_error, metadata
		 FROM plugin_roca_corpus.ingest_file_state;
CREATE TEMP TABLE layers (
			name TEXT PRIMARY KEY, description TEXT NOT NULL, schema_file TEXT NOT NULL,
			access_mode TEXT, ingest_allowed INTEGER, is_coordination INTEGER,
			search_excluded INTEGER, alias_of TEXT, added_by TEXT, deprecated INTEGER,
			lifecycle TEXT, capabilities TEXT, since_version TEXT);
INSERT INTO layers
			(name, description, schema_file, access_mode, ingest_allowed, is_coordination,
			 search_excluded, alias_of, added_by, deprecated, lifecycle, capabilities,
			 since_version)
		 SELECT name, description, schema_file, access_mode, ingest_allowed, is_coordination,
			 search_excluded, alias_of, added_by, deprecated, lifecycle, capabilities,
			 since_version FROM plugin_roca_ops.layers;
PRAGMA query_only=ON;
