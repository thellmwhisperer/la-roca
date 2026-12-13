CREATE TEMP TABLE thinking_collapse_map AS
SELECT removed.id AS old_id,
  COALESCE(MIN(CASE WHEN kept.exchange_number IS removed.exchange_number THEN kept.id END), MIN(kept.id)) AS new_id
FROM thinking_blocks removed JOIN session_collapse_map sessions ON sessions.old_id = removed.session_id
LEFT JOIN thinking_blocks kept ON kept.session_id = sessions.new_id AND kept.full_text IS removed.full_text
WHERE removed.id IN (SELECT canonical_id FROM thinking_block_id_remaps)
GROUP BY removed.id;
