    UPDATE memories SET source_session = plan.value
    FROM json_each(?1) plan WHERE source_session = plan.key;
    -- An older exchange may pair a prompt and answer that now occupy two rows.
    -- Prefer the answer in that case, or the prompt for an unanswered exchange.
    UPDATE exchange_id_remaps SET canonical_id = (
      SELECT kept.id FROM exchanges old
      JOIN json_each(?1) plan ON plan.key = old.session_id
      JOIN sessions siblings ON siblings.session_id = old.session_id
      JOIN exchanges kept ON kept.session_id = plan.value
      WHERE old.id = exchange_id_remaps.canonical_id
        AND (CASE WHEN siblings.source_agent = 'hermes'
    AND old.agent_text IN ('[tool use]', '[thinking only]') THEN ''
    ELSE COALESCE(old.agent_text, '') END = '' OR instr(CAST(kept.agent_text AS BLOB), CAST(old.agent_text AS BLOB)) > 0)
        AND (CASE WHEN siblings.source_agent = 'hermes'
    AND old.agent_text IN ('[tool use]', '[thinking only]') THEN ''
    ELSE COALESCE(old.agent_text, '') END <> '' OR COALESCE(old.human_text, '') = ''
          OR instr(CAST(kept.human_text AS BLOB), CAST(old.human_text AS BLOB)) > 0)
      ORDER BY (kept.human_text IS old.human_text AND kept.agent_text IS old.agent_text) DESC,
        (COALESCE(old.human_text, '') = '' OR instr(CAST(kept.human_text AS BLOB), CAST(old.human_text AS BLOB)) > 0) DESC,
        (kept.exchange_number IS old.exchange_number) DESC, kept.id LIMIT 1)
    WHERE canonical_id IN (SELECT id FROM exchanges WHERE session_id IN (SELECT key FROM json_each(?1)));
    UPDATE thinking_block_id_remaps SET canonical_id = (
      SELECT MIN(kept.id) FROM thinking_blocks old
      JOIN json_each(?1) plan ON plan.key = old.session_id
      JOIN thinking_blocks kept ON kept.session_id = plan.value
        AND kept.exchange_number IS old.exchange_number AND kept.full_text IS old.full_text
      WHERE old.id = thinking_block_id_remaps.canonical_id)
    WHERE canonical_id IN (SELECT id FROM thinking_blocks WHERE session_id IN (SELECT key FROM json_each(?1)));
    DELETE FROM tool_uses WHERE session_id IN (SELECT key FROM json_each(?1));
    DELETE FROM thinking_blocks WHERE session_id IN (SELECT key FROM json_each(?1));
    DELETE FROM exchanges WHERE session_id IN (SELECT key FROM json_each(?1));
    DELETE FROM sessions WHERE session_id IN (SELECT key FROM json_each(?1))
