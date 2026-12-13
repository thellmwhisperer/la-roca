    WITH sources AS MATERIALIZED (
      SELECT key AS id, substr(key, 1, length(key) - 1) AS stem,
        json_extract(value, '$.Agent') AS agent, json_extract(value, '$.Start') AS started_at,
        json_extract(value, '$.Title') AS title, json_extract(value, '$.Machine') AS machine
      FROM json_each(?)
    ), siblings AS (
      SELECT old.session_id AS orphan, sources.id AS source, old.source_agent,
        count(*) OVER (PARTITION BY old.session_id) AS possible_sources
      FROM sources CROSS JOIN sessions old
      WHERE sources.stem <> '' AND sources.started_at <> ''
        AND old.session_id > sources.stem AND old.session_id <= sources.stem || char(1114111)
        AND length(old.session_id) = length(sources.id)
        AND (old.source_agent = sources.agent OR
             (old.source_agent IN ('claude', 'claude-code') AND sources.agent IN ('claude', 'claude-code')))
        AND old.started_at = sources.started_at
        AND (sources.agent = 'hermes' OR sources.title = '' OR COALESCE(old.title, '') = '' OR old.title = sources.title)
        AND EXISTS (SELECT 1 FROM sessions kept WHERE kept.session_id = sources.id)
        AND NOT EXISTS (SELECT 1 FROM sources live WHERE live.id = old.session_id)
        AND NOT (old.source_agent = 'pi' AND CASE WHEN json_valid(old.metadata) THEN
          old.session_id IN ('pi:' || COALESCE(json_extract(old.metadata, '$.native_session_id'), ''),
            sources.machine || '/pi:' || COALESCE(json_extract(old.metadata, '$.native_session_id'), ''))
          ELSE 0 END)
    )
    SELECT siblings.orphan, siblings.source, old.human_text, CASE WHEN siblings.source_agent = 'hermes'
    AND old.agent_text IN ('[tool use]', '[thinking only]') THEN ''
    ELSE COALESCE(old.agent_text, '') END AS agent_text
    FROM siblings LEFT JOIN exchanges old ON old.session_id = siblings.orphan
    WHERE siblings.possible_sources = 1
      AND NOT EXISTS (
        SELECT 1 FROM exchanges old WHERE old.session_id = siblings.orphan
        AND (NOT EXISTS (
          SELECT 1 FROM exchanges kept WHERE kept.session_id = siblings.source
          AND (COALESCE(old.human_text, '') = '' OR instr(CAST(kept.human_text AS BLOB), CAST(old.human_text AS BLOB)) > 0)
        ) OR (CASE WHEN siblings.source_agent = 'hermes'
    AND old.agent_text IN ('[tool use]', '[thinking only]') THEN ''
    ELSE COALESCE(old.agent_text, '') END <> '' AND NOT EXISTS (
          SELECT 1 FROM exchanges kept WHERE kept.session_id = siblings.source
          AND instr(CAST(kept.agent_text AS BLOB), CAST(old.agent_text AS BLOB)) > 0
        )))
      )
      AND NOT EXISTS (
        SELECT exchange_number, tool_name, tool_params_summary, had_error, error_message, initiative_type
        FROM tool_uses WHERE session_id = siblings.orphan
        EXCEPT
        SELECT exchange_number, tool_name, tool_params_summary, had_error, error_message, initiative_type
        FROM tool_uses WHERE session_id = siblings.source
      )
      AND NOT EXISTS (
        SELECT exchange_number, full_text, position_in_session, depth, caution_ratio, word_count, is_after_compaction
        FROM thinking_blocks WHERE session_id = siblings.orphan
        EXCEPT
        SELECT exchange_number, full_text, position_in_session, depth, caution_ratio, word_count, is_after_compaction
        FROM thinking_blocks WHERE session_id = siblings.source
      )
